#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
fn out(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().into()
}
fn id(r: &Repo, rev: &str) -> String {
    out(r, &["rev-parse", rev])
}
fn commit(r: &Repo, path: &str, value: &str) {
    r.stage(path, value);
    r.run(&["commit", "-m", value]);
}
fn sequence(conflict: bool) -> Repo {
    let r = Repo::new();
    r.base();
    commit(&r, "one", "first");
    commit(&r, "file", "second");
    commit(&r, "three", "third");
    r.run(&["switch", "topic"]);
    if conflict {
        commit(&r, "file", "ours");
    }
    r
}
#[test]
fn ranges_replay_oldest_first_and_revert_newest_first() {
    let r = sequence(false);
    let start = id(&r, "HEAD");
    r.run(&["cherry-pick", "topic..main"]);
    assert_eq!(id(&r, "HEAD~3"), start);
    assert_eq!(out(&r, &["show", "HEAD^^:one"]), "first");
    r.run(&["revert", &format!("{start}..HEAD")]);
    assert_eq!(id(&r, "HEAD~6"), start);
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join("one").exists());
}
#[test]
fn explicit_order_and_no_commit() {
    let r = sequence(false);
    let start = id(&r, "HEAD");
    r.run(&["cherry-pick", "-n", "main", "main^^"]);
    assert_eq!(id(&r, "HEAD"), start);
    assert_eq!(r.read("file"), b"base");
    r.run(&["commit", "-m", "combined"]);
    let combined = id(&r, "HEAD");
    r.run(&["revert", "--no-commit", "main^^", "main"]);
    assert_eq!(id(&r, "HEAD"), combined);
    r.run(&["commit", "-m", "inverse"]);
    assert!(!r.root.join("one").exists());
    assert!(!r.root.join("three").exists());
}
#[test]
fn invalid_tail_is_refused_before_first_write() {
    let r = sequence(false);
    let start = id(&r, "HEAD");
    r.refuse(
        &["cherry-pick", "main", "missing"],
        "Revision 'missing' not found",
    );
    assert_eq!(id(&r, "HEAD"), start);
    assert!(!r.root.join("three").exists());
}
#[test]
fn pick_continue_skip_and_abort_from_middle() {
    for action in ["--continue", "--skip", "--abort"] {
        let r = sequence(true);
        let start = id(&r, "HEAD");
        r.refuse(&["cherry-pick", "main~3..main"], "Merge conflict");
        assert_eq!(r.read("one"), b"first");
        assert!(!r.root.join("three").exists());
        if action == "--continue" {
            r.stage("file", "resolved");
        }
        r.run(&["cherry-pick", action]);
        if action == "--abort" {
            assert_eq!(id(&r, "HEAD"), start);
            assert!(!r.root.join("one").exists());
        } else {
            assert_eq!(r.read("three"), b"third");
            assert_eq!(
                id(
                    &r,
                    if action == "--skip" {
                        "HEAD~2"
                    } else {
                        "HEAD~3"
                    }
                ),
                start
            );
        }
        assert_eq!(
            r.read("file"),
            if action == "--continue" {
                "resolved"
            } else {
                "ours"
            }
            .as_bytes()
        );
        assert!(!r.root.join(".rusty/REPLAY_STATE").exists());
    }
}
#[test]
fn no_commit_survives_pause() {
    let r = sequence(true);
    let start = id(&r, "HEAD");
    r.refuse(&["cherry-pick", "-n", "main~3..main"], "Merge conflict");
    r.stage("file", "resolution");
    r.run(&["cherry-pick", "--continue"]);
    assert_eq!(id(&r, "HEAD"), start);
    r.run(&["commit", "-m", "one commit"]);
    assert_eq!(out(&r, &["show", "HEAD:one"]), "first");
    assert_eq!(out(&r, &["show", "HEAD:three"]), "third");
}
fn graph() -> Repo {
    let r = Repo::new();
    r.base();
    r.run(&["branch", "side"]);
    commit(&r, "up", "upstream");
    r.run(&["switch", "side"]);
    commit(&r, "right", "side");
    r.run(&["switch", "topic"]);
    commit(&r, "left", "topic");
    r.run(&["merge", "side"]);
    r.run(&["commit", "-m", "join"]);
    r
}
#[test]
fn mainline_selects_which_parent_survives() {
    for (n, keep, remove) in [("1", "left", "right"), ("2", "right", "left")] {
        let r = graph();
        let tip = id(&r, "HEAD");
        r.refuse(&["revert", "HEAD"], "mainline");
        r.refuse(&["revert", "-m", "3", "HEAD"], "parent");
        assert_eq!(id(&r, "HEAD"), tip);
        r.run(&["revert", "-m", n, "HEAD"]);
        assert!(r.root.join(keep).exists());
        assert!(!r.root.join(remove).exists());
    }
}
#[test]
fn rebase_preserves_both_sides_and_merge_resolution() {
    let r = graph();
    r.stage("manual", "resolution");
    r.run(&["commit", "--amend", "-m", "join"]);
    commit(&r, "after", "after");
    let before = id(&r, "HEAD");
    r.run(&["rebase", "--rebase-merges", "--dry-run", "main"]);
    assert_eq!(before, id(&r, "HEAD"));
    r.run(&["rebase", "--rebase-merges", "main"]);
    for rev in ["HEAD^^^", "HEAD^^2^"] {
        assert_eq!(id(&r, rev), id(&r, "main"));
    }
    assert_eq!(out(&r, &["show", "HEAD^^2:right"]), "side");
    assert!(!r.command(&["show", "HEAD^^2:left"]).status.success());
    assert_eq!(r.read("manual"), b"resolution");
    assert_eq!(r.read("up"), b"upstream");
    r.run(&["fsck", "--strict"]);
}
#[test]
fn autostash_restores_both_layers_after_fast_forward_and_replay() {
    for ff in [true, false] {
        let r = sequence(false);
        if !ff {
            commit(&r, "local", "local");
        }
        r.stage("keep", "index");
        r.put("keep", "work");
        r.put("draft", "untracked");
        r.run(&["rebase", "--autostash", "main"]);
        assert_eq!(r.read("keep"), b"work");
        assert_eq!(r.read("draft"), b"untracked");
        assert_eq!(r.read("three"), b"third");
        r.run(&["commit", "-m", "local index"]);
        assert_eq!(out(&r, &["show", "HEAD:keep"]), "index");
        assert!(!out(&r, &["stash", "list"]).contains("autostash"));
    }
}
#[test]
fn autostash_restored_on_abort_or_continue() {
    for action in ["--abort", "--continue"] {
        let r = sequence(true);
        r.stage("keep", "index");
        r.put("keep", "work");
        r.refuse(&["rebase", "--autostash", "main"], "paused");
        assert_eq!(r.read("keep"), b"base");
        if action == "--continue" {
            r.stage("file", "resolved");
        }
        r.run(&["rebase", action]);
        assert_eq!(r.read("keep"), b"work");
        r.run(&["restore", "keep"]);
        assert_eq!(r.read("keep"), b"index");
    }
}
#[test]
fn conflicting_autostash_is_recoverable() {
    let r = sequence(false);
    r.put("file", "mine");
    r.refuse(&["rebase", "--autostash", "main"], "autostash");
    assert_eq!(id(&r, "HEAD"), id(&r, "main"));
    assert_eq!(r.read("file"), b"second");
    assert!(out(&r, &["stash", "list"]).contains("autostash"));
    r.run(&["switch", "-c", "recover", "main~3"]);
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"mine");
}

#[test]
fn rewritten_side_resolution_flows_into_merge() {
    for action in ["--continue", "--skip", "--abort"] {
        let r = Repo::new();
        r.base();
        r.run(&["branch", "side"]);
        commit(&r, "file", "upstream");
        r.run(&["switch", "side"]);
        commit(&r, "file", "side");
        r.run(&["switch", "topic"]);
        commit(&r, "left", "topic");
        r.run(&["merge", "side"]);
        r.run(&["commit", "-m", "join"]);
        let original = id(&r, "topic");
        r.refuse(&["rebase", "-r", "main"], "paused");
        r.run(&["fsck", "--strict"]);
        if action == "--continue" {
            r.stage("file", "resolved");
        }
        r.run(&["rebase", action]);
        let expected = match action {
            "--continue" => "resolved",
            "--skip" => "upstream",
            _ => "side",
        };
        assert_eq!(r.read("file"), expected.as_bytes());
        assert_eq!(r.read("left"), b"topic");
        if action == "--abort" {
            assert_eq!(id(&r, "topic"), original);
        } else {
            assert_eq!(out(&r, &["show", "HEAD^2:file"]), expected);
        }
    }
}

#[test]
fn revert_range_resumes_or_rolls_back_completed_prefix() {
    for action in ["--continue", "--abort"] {
        let r = sequence(false);
        r.run(&["switch", "main"]);
        commit(&r, "file", "later");
        let original = id(&r, "HEAD");
        r.refuse(&["revert", "topic..HEAD^"], "Merge conflict");
        assert!(!r.root.join("three").exists());
        if action == "--continue" {
            r.stage("file", "resolved");
        }
        r.run(&["revert", action]);
        if action == "--abort" {
            assert_eq!(id(&r, "HEAD"), original);
            assert_eq!(r.read("three"), b"third");
        } else {
            assert_eq!(id(&r, "HEAD~3"), original);
            assert!(!r.root.join("one").exists());
        }
    }
}

#[test]
fn ours_during_no_commit_is_the_accumulated_index() {
    let r = Repo::new();
    r.base();
    commit(&r, "file", "first");
    r.run(&["switch", "topic"]);
    commit(&r, "file", "second");
    r.run(&["switch", "-c", "destination", "topic^"]);
    r.refuse(&["cherry-pick", "-n", "main", "topic"], "Merge conflict");
    r.run(&["checkout", "--ours", "--", "file"]);
    assert_eq!(r.read("file"), b"first");
    r.run(&["cherry-pick", "--abort"]);
    assert_eq!(r.read("file"), b"base");
}

#[test]
fn autostash_merges_disjoint_lines_and_keeps_older_stash() {
    let r = Repo::new();
    commit(&r, "file", "a\nb\nc\n");
    r.run(&["branch", "topic"]);
    commit(&r, "file", "A\nb\nc\n");
    r.run(&["switch", "topic"]);
    r.put("file", "old");
    r.run(&["stash", "push", "-m", "previous"]);
    r.stage("file", "a\nb\nC\n");
    r.put("file", "a\nb\nWORK\n");
    let index = r.read(".rusty/index");
    let store = r.read(".rusty/stashes.json");
    r.run(&["rebase", "--autostash", "--dry-run", "main"]);
    assert_eq!(index, r.read(".rusty/index"));
    assert_eq!(store, r.read(".rusty/stashes.json"));
    r.run(&["rebase", "--autostash", "main"]);
    assert_eq!(r.read("file"), b"A\nb\nWORK\n");
    r.run(&["restore", "file"]);
    assert_eq!(r.read("file"), b"A\nb\nC\n");
    assert_eq!(store, r.read(".rusty/stashes.json"));
}

#[test]
fn autostash_handles_cached_removal_and_staged_addition() {
    let r = sequence(false);
    r.run(&["rm", "--cached", "keep"]);
    r.put("keep", "working only");
    r.stage("new", "staged");
    r.put("new", "working");
    r.run(&["rebase", "--autostash", "main"]);
    assert_eq!(r.read("keep"), b"working only");
    assert_eq!(r.read("new"), b"working");
    r.run(&["commit", "-m", "saved"]);
    assert!(!r.command(&["show", "HEAD:keep"]).status.success());
    assert_eq!(out(&r, &["show", "HEAD:new"]), "staged");
}

#[test]
fn new_merge_conflict_keeps_manual_files_and_rewritten_parents() {
    let r = Repo::new();
    commit(&r, "file", "a\nb\nc\n");
    r.run(&["branch", "side"]);
    r.run(&["branch", "topic"]);
    commit(&r, "file", "A\nb\nc\n");
    r.run(&["switch", "side"]);
    commit(&r, "file", "side\nb\nc\n");
    r.run(&["switch", "topic"]);
    commit(&r, "file", "a\nb\ntopic\n");
    r.run(&["merge", "side"]);
    r.stage("manual", "extra");
    r.run(&["commit", "-m", "merge"]);
    r.refuse(&["rebase", "-r", "main"], "paused");
    r.stage("file", "resolved\nb\nother\n");
    r.refuse(&["rebase", "--continue"], "paused");
    assert_eq!(r.read("manual"), b"extra");
    r.run(&["checkout", "--theirs", "--", "file"]);
    assert_eq!(r.read("file"), b"resolved\nb\nother\n");
    r.stage("file", "resolved\nb\nfinal\n");
    r.run(&["rebase", "--continue"]);
    assert_eq!(out(&r, &["show", "HEAD^2:file"]), "resolved\nb\nother");
    assert_eq!(out(&r, &["show", "HEAD:manual"]), "extra");
}

#[test]
fn revert_mainline_survives_a_conflict() {
    let r = graph();
    commit(&r, "left", "changed");
    r.refuse(&["revert", "-m", "2", "HEAD^"], "Merge conflict");
    r.run(&["checkout", "--theirs", "--", "left"]);
    assert!(!r.root.join("left").exists());
    r.run(&["add", "left"]);
    r.run(&["revert", "--continue"]);
    assert_eq!(r.read("right"), b"side");
}

#[test]
fn repeated_pauses_keep_the_original_abort_point() {
    let r = sequence(true);
    commit(&r, "three", "mine");
    let start = id(&r, "HEAD");
    r.refuse(&["cherry-pick", "main~3..main"], "Merge conflict");
    r.stage("file", "resolved");
    r.refuse(&["cherry-pick", "--continue"], "Merge conflict");
    r.stage("keep", "unrelated staged");
    r.put("keep", "unrelated work");
    r.run(&["cherry-pick", "--abort"]);
    assert_eq!(id(&r, "HEAD"), start);
    assert_eq!(r.read("file"), b"ours");
    assert_eq!(r.read("three"), b"mine");
    assert_eq!(r.read("keep"), b"unrelated work");
    r.run(&["restore", "keep"]);
    assert_eq!(r.read("keep"), b"unrelated staged");
}

#[test]
fn continuation_refuses_to_overwrite_a_draft_on_a_later_path() {
    let r = sequence(true);
    r.refuse(&["cherry-pick", "main~3..main"], "Merge conflict");
    r.stage("file", "resolved");
    r.put("three", "private");
    let head = id(&r, "HEAD");
    r.refuse(&["cherry-pick", "--continue"], "three");
    assert_eq!(r.read("three"), b"private");
    assert_eq!(id(&r, "HEAD"), head);
    std::fs::remove_file(r.root.join("three")).unwrap();
    r.run(&["cherry-pick", "--continue"]);
    assert_eq!(r.read("three"), b"third");
}
