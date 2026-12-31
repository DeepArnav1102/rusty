use super::{Repo, Value, json, object, server};

fn out(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().into()
}
fn rev(r: &Repo, name: &str) -> String {
    out(r, &["rev-parse", name])
}
fn ad(name: &str, tip: &str) -> (u16, Value) {
    (200, json!({"branches":[{"branch":name,"commitHash":tip}]}))
}
fn setup(divergent: bool, conflict: bool) -> Repo {
    let r = Repo::new();
    r.base();
    r.stage("file", "incoming");
    r.run(&["commit", "-m", "incoming"]);
    r.run(&["switch", "topic"]);
    if divergent {
        r.stage(if conflict { "file" } else { "local" }, "mine");
        r.run(&["commit", "-m", "mine"]);
    }
    r.run(&["branch", "-u", "main"]);
    r
}
fn dirty(r: &Repo) {
    r.stage("keep", "staged");
    r.put("keep", "working");
    r.put("draft", "untracked");
}
fn restored(r: &Repo) {
    assert_eq!(r.read("draft"), b"untracked");
    assert_eq!(r.read("keep"), b"working");
    assert!(!out(r, &["stash", "list"]).contains("autostash"));
    r.run(&["restore", "keep"]);
    assert_eq!(r.read("keep"), b"staged");
}

#[test]
fn explicit_branch_preview_and_fast_forward_keep_existing_upstream() {
    let r = setup(false, false);
    let old = rev(&r, "HEAD");
    let next = rev(&r, "main");
    let refs = ad("team/release", &next);
    let (url, h) = server(vec![refs.clone(), refs]);
    r.remote(&url, &url);
    r.run(&["remote", "add", "other", &format!("{url}/other")]);
    dirty(&r);
    let before = r.read(".rusty/index");
    let preview = out(
        &r,
        &[
            "pull",
            "other",
            "team/release",
            "--ff-only",
            "--preview",
            "--autostash",
        ],
    );
    assert!(preview.contains("Would update file"), "{preview}");
    assert_eq!(rev(&r, "HEAD"), old);
    assert_eq!(r.read(".rusty/index"), before);
    assert!(
        !r.root
            .join(".rusty/refs/remotes/other/team/release")
            .exists()
    );
    assert!(!r.root.join(".rusty/stashes.json").exists());
    r.run(&["pull", "other", "team/release", "--ff-only", "--autostash"]);
    assert_eq!(rev(&r, "HEAD"), next);
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "main");
    assert_eq!(r.read("file"), b"incoming");
    restored(&r);
    assert!(
        h.join()
            .unwrap()
            .iter()
            .all(|req| req.starts_with("get /other/refs "))
    );
}

#[test]
fn uncached_preview_reads_only_commit_metadata_without_publishing() {
    let r = Repo::new();
    r.base();
    let old = rev(&r, "HEAD");
    let next = object(
        "commit",
        json!({"message":"new","tree":"a".repeat(64),"parents":[old]})
            .to_string()
            .as_bytes(),
    );
    let id = next["hash"].as_str().unwrap();
    let (url, h) = server(vec![ad("main", id), (200, json!({"objects":[next]}))]);
    r.remote(&url, &url);
    r.put(".rusty/refs/remotes/origin/main", &old);
    assert!(out(&r, &["pull", "origin", "--dry-run", "--ff-only"]).contains("Would fast-forward"));
    assert_eq!(rev(&r, "HEAD"), old);
    assert_eq!(rev(&r, "origin/main"), old);
    assert!(!r.root.join(".rusty/objects/commits").join(id).exists());
    let requests = h.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].starts_with("post /repo/objects/batch-get "));
}

#[test]
fn failed_fetch_never_integrates_cached_tip_or_stashes_edits() {
    let r = setup(false, false);
    let old = rev(&r, "HEAD");
    let next = rev(&r, "main");
    dirty(&r);
    let index = r.read(".rusty/index");
    let (url, h) = server(vec![
        (200, json!({"branches":[]})),
        ad("release", &"a".repeat(64)),
        (500, json!({})),
    ]);
    r.remote(&url, &url);
    r.put(".rusty/refs/remotes/origin/release", &next);
    for reason in ["not found", "500"] {
        r.refuse(
            &["pull", "origin", "release", "--rebase", "--autostash"],
            reason,
        );
        assert_eq!(rev(&r, "HEAD"), old);
        assert_eq!(rev(&r, "origin/release"), next);
        assert_eq!(r.read(".rusty/index"), index);
        assert_eq!(r.read("keep"), b"working");
        assert_eq!(r.read("file"), b"base");
        assert!(!r.root.join(".rusty/stashes.json").exists());
    }
    h.join().unwrap();
}

#[test]
fn divergent_ff_only_and_dirty_merge_refusals_leave_edits_intact() {
    let r = setup(true, false);
    let old = rev(&r, "HEAD");
    dirty(&r);
    r.refuse(&["pull"], "staged changes");
    r.refuse(&["pull", "--autostash", "--ff-only"], "Cannot fast-forward");
    assert_eq!(rev(&r, "HEAD"), old);
    assert!(!r.root.join(".rusty/MERGE_HEAD").exists());
    restored(&r);
}

#[test]
fn clean_divergent_merge_defers_edits_until_merge_commit() {
    let r = setup(true, false);
    let old = rev(&r, "HEAD");
    let next = rev(&r, "main");
    dirty(&r);
    r.run(&["pull", "--autostash", "--semantic-check", "off"]);
    assert_eq!(r.read("keep"), b"base");
    assert_eq!(r.read("file"), b"incoming");
    assert!(out(&r, &["stash", "list"]).contains("autostash"));
    r.run(&["commit", "-m", "merge"]);
    assert_eq!(rev(&r, "HEAD^1"), old);
    assert_eq!(rev(&r, "HEAD^2"), next);
    assert_eq!(out(&r, &["show", "HEAD:keep"]), "base");
    restored(&r);
    r.run(&["fsck", "--strict"]);
}

#[test]
fn conflicted_merge_restores_edits_after_abort_and_commit() {
    for abort in [true, false] {
        let r = setup(true, true);
        let old = rev(&r, "HEAD");
        dirty(&r);
        let preview = out(&r, &["pull", "--autostash", "--preview"]);
        assert!(preview.contains("CONFLICT: file"), "{preview}");
        assert_eq!(r.read("keep"), b"working");
        assert_eq!(r.read("file"), b"mine");
        assert!(!r.root.join(".rusty/MERGE_STATE").exists());
        r.refuse(&["pull", "--autostash"], "paused");
        assert_eq!(r.read("keep"), b"base");
        r.refuse(&["pull"], "Merge in progress");
        if abort {
            r.run(&["merge", "--abort"]);
            assert_eq!(rev(&r, "HEAD"), old);
            assert_eq!(r.read("file"), b"mine");
        } else {
            r.stage("file", "resolved");
            r.run(&["commit", "-m", "resolved"]);
            assert_eq!(r.read("file"), b"resolved");
        }
        restored(&r);
    }
}

#[test]
fn remote_rebase_previews_and_replays_under_the_pull_lock() {
    let r = setup(true, false);
    let old = rev(&r, "HEAD");
    let next = rev(&r, "main");
    let refs = ad("topic", &next);
    let (url, h) = server(vec![refs.clone(), refs]);
    r.remote(&url, &url);
    dirty(&r);
    let preview = out(&r, &["pull", "origin", "--rebase", "--autostash", "-n"]);
    assert!(
        preview.contains("replay") && preview.contains("mine"),
        "{preview}"
    );
    assert_eq!(rev(&r, "HEAD"), old);
    r.run(&["pull", "--rebase", "origin", "--autostash"]);
    assert_eq!(rev(&r, "HEAD^"), next);
    assert_eq!(r.read("file"), b"incoming");
    assert_eq!(r.read("local"), b"mine");
    restored(&r);
    h.join().unwrap();
}

#[test]
fn paused_pull_rebase_supports_abort_and_continue() {
    for abort in [true, false] {
        let r = setup(true, true);
        let old = rev(&r, "HEAD");
        dirty(&r);
        r.refuse(&["pull", "--rebase", "--autostash"], "paused");
        r.refuse(&["pull"], "Rebase in progress");
        if abort {
            r.run(&["rebase", "--abort"]);
            assert_eq!(rev(&r, "HEAD"), old);
        } else {
            r.stage("file", "resolved");
            r.run(&["rebase", "--continue"]);
            assert_eq!(rev(&r, "HEAD^"), rev(&r, "main"));
        }
        restored(&r);
    }
}

#[test]
fn conflicting_autostash_survives_fast_forward() {
    let r = setup(false, false);
    r.put("file", "dirty");
    r.refuse(&["pull", "--autostash"], "autostash");
    assert_eq!(rev(&r, "HEAD"), rev(&r, "main"));
    assert_eq!(r.read("file"), b"incoming");
    assert!(out(&r, &["stash", "list"]).contains("autostash"));
    r.run(&["switch", "-c", "recover", "HEAD^"]);
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"dirty");
}

#[test]
fn merge_flags_and_incompatible_modes_are_checked() {
    let r = setup(false, false);
    for flag in [
        "--ff-only",
        "--no-ff",
        "--squash",
        "--semantic-check=off",
        "--allow-missing-graph",
        "--strategy=ours",
    ] {
        r.refuse(&["pull", "--rebase", flag], "cannot be used");
    }
    r.refuse(&["pull", "--squash", "--autostash"], "cannot be used");
    r.run(&["pull", "--no-ff"]);
    assert!(r.root.join(".rusty/MERGE_HEAD").is_file());
    r.run(&["merge", "--abort"]);
    r.run(&["pull", "--squash"]);
    assert!(!r.root.join(".rusty/MERGE_HEAD").exists());
    assert_eq!(r.read("file"), b"incoming");
}

#[test]
fn detached_head_and_untracked_collisions_are_refused_before_integration() {
    let r = Repo::new();
    r.base();
    r.stage("incoming", "remote");
    r.run(&["commit", "-m", "incoming"]);
    r.run(&["switch", "topic"]);
    r.run(&["branch", "-u", "main"]);
    let old = rev(&r, "HEAD");
    r.put("incoming", "local");
    dirty(&r);
    for mode in ["--rebase", "--ff-only"] {
        r.refuse(&["pull", mode, "--autostash"], "untracked");
        assert_eq!(rev(&r, "HEAD"), old);
        assert_eq!(r.read("incoming"), b"local");
        assert_eq!(r.read("keep"), b"working");
        assert!(!r.root.join(".rusty/stashes.json").exists());
    }
    r.run(&["checkout", "--detach", "HEAD"]);
    r.refuse(&["pull", "origin", "main"], "detached");
}

#[test]
fn uncached_divergent_preview_refuses_ff_only_without_fetching_trees() {
    let r = setup(true, false);
    let old = rev(&r, "HEAD");
    let base = rev(&r, "HEAD^");
    let next = object(
        "commit",
        json!({"message":"other","tree":"b".repeat(64),"parents":[base]})
            .to_string()
            .as_bytes(),
    );
    let id = next["hash"].as_str().unwrap();
    let (url, h) = server(vec![ad("topic", id), (200, json!({"objects":[next]}))]);
    r.remote(&url, &url);
    r.refuse(
        &["pull", "origin", "--preview", "--ff-only"],
        "Cannot fast-forward",
    );
    assert_eq!(rev(&r, "HEAD"), old);
    assert!(!r.root.join(".rusty/refs/remotes/origin/topic").exists());
    assert!(!r.root.join(".rusty/objects/commits").join(id).exists());
    assert_eq!(h.join().unwrap().len(), 2);
}

#[cfg(feature = "knowledge-graph")]
#[test]
fn allow_missing_graph_is_forwarded_and_strict_failure_does_not_stash() {
    let r = setup(true, false);
    dirty(&r);
    let run = |extra: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_rusty"))
            .current_dir(&r.root)
            .env("HOME", &r.home)
            .env("USERPROFILE", &r.home)
            .env("RUSTY_KG", "1")
            .env_remove("RUSTY_KG_STORE_DIR")
            .args([
                "pull",
                "--semantic-check",
                "strict",
                "--autostash",
                "--preview",
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    let denied = run(&[]);
    assert!(!denied.status.success());
    let allowed = run(&["--allow-missing-graph"]);
    assert!(
        allowed.status.success(),
        "{}",
        String::from_utf8_lossy(&allowed.stderr)
    );
    assert_eq!(r.read("keep"), b"working");
    assert!(!r.root.join(".rusty/stashes.json").exists());
    assert!(!r.root.join(".rusty/MERGE_HEAD").exists());
}
