#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;
use std::fs;

fn output(repo: &Repo, args: &[&str]) -> String {
    let out = repo.command(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

fn commit(repo: &Repo, path: &str, data: &str) {
    repo.stage(path, data);
    repo.run(&["commit", "-m", data]);
}

#[test]
fn annotated_tag_messages_follow_tag_lifetime() {
    let r = Repo::new();
    r.base();
    r.run(&["config", "user.name", "Release Manager"]);
    r.run(&["tag", "-a", "release/v1", "-m", "First release\nnotes"]);
    commit(&r, "file", "next");
    assert!(output(&r, &["show", "release/v1"]).contains("First release\nnotes"));
    assert!(output(&r, &["show", "release/v1"]).contains("Tagger:"));
    assert_eq!(output(&r, &["show", "release/v1:file"]), "base");
    assert!(output(&r, &["tag", "-n"]).contains("First release"));
    r.run(&["tag", "-m", "second", "v2"]);
    r.refuse(&["tag", "-m", "replace", "v2"], "already exists");
    r.run(&["tag", "-d", "v2"]);
    r.run(&["tag", "v2"]);
    assert!(!output(&r, &["show", "v2"]).contains("second"));
    r.run(&["fsck", "--strict"]);
}

#[test]
fn stash_keeps_index_restores_untracked_and_refuses_collision() {
    let r = Repo::new();
    r.base();
    r.stage("file", "staged");
    r.put("file", "working");
    r.put("dir/new", "private");
    r.put(".rustyignore", "ignored\n");
    r.put("ignored", "ignored");
    let index = r.read(".rusty/index");
    r.run(&["stash", "push", "-u", "--keep-index", "-m", "save"]);
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("file"), b"staged");
    assert!(!r.root.join("dir/new").exists());
    assert_eq!(r.read("ignored"), b"ignored");
    r.put("dir/new", "collision");
    r.refuse(&["stash", "pop"], "overwritten");
    assert_eq!(r.read("file"), b"staged");
    assert!(output(&r, &["stash", "list"]).contains("save"));
    fs::remove_file(r.root.join("dir/new")).unwrap();
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("dir/new"), b"private");
    assert_eq!(r.read("file"), b"working");
    assert_eq!(r.read(".rusty/index"), index);
    r.run(&["stash", "-u"]);
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"working");
}

#[test]
fn stash_untracked_keeps_ignore_rules_and_nested_repositories() {
    let r = Repo::new();
    r.base();
    r.put("dir/.rustyignore", "hidden\n");
    r.put("dir/hidden", "private");
    r.put("dir/save", "draft");
    r.put("nested/.git/HEAD", "ref: refs/heads/main");
    r.put("nested/draft", "independent");
    r.run(&["stash", "-u"]);
    assert!(r.root.join("dir/.rustyignore").is_file());
    assert!(r.root.join("nested/draft").is_file());
    r.run(&["stash", "-u"]);
    assert_eq!(r.read("dir/hidden"), b"private");
    assert_eq!(output(&r, &["stash", "list"]).lines().count(), 1);
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("dir/save"), b"draft");
}

#[test]
fn keep_index_handles_worktree_reverted_to_base_and_staged_deletions() {
    let r = Repo::new();
    r.base();
    r.stage("file", "staged");
    r.put("file", "base");
    r.run(&["rm", "keep"]);
    r.run(&["stash", "--keep-index"]);
    assert_eq!(r.read("file"), b"staged");
    assert!(!r.root.join("keep").exists());
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join("keep").exists());
}

fn conflict(action: &str) -> Repo {
    let r = Repo::new();
    r.base();
    r.stage("file", "incoming\n");
    commit(&r, "extra", "added");
    if action == "cherry-pick" {
        r.run(&["switch", "topic"]);
    }
    commit(&r, "file", "local\n");
    let target = if action == "revert" { "HEAD^" } else { "main" };
    r.refuse(&[action, target], "Merge conflict");
    r
}

#[test]
fn pick_and_revert_require_staged_resolution_and_commit_once() {
    for action in ["cherry-pick", "revert"] {
        let r = conflict(action);
        let head = output(&r, &["rev-parse", "HEAD"]);
        r.refuse(&[action, "--continue"], "Unresolved");
        assert!(output(&r, &["status"]).contains(action));
        r.refuse(&["commit", "-m", "premature"], "in progress");
        r.stage("file", "<<<<<<< ours\n=======\n>>>>>>> theirs\n");
        assert!(!r.command(&[action, "--continue"]).status.success());
        r.stage("file", "resolved");
        assert!(output(&r, &["status"]).contains(&format!("{action} --continue")));
        r.run(&[action, "--continue"]);
        assert_eq!(output(&r, &["rev-parse", "HEAD^"]), head);
        assert_eq!(output(&r, &["show", "HEAD:file"]), "resolved");
        assert_eq!(r.root.join("extra").exists(), action == "cherry-pick");
        assert!(!r.command(&[action, "--continue"]).status.success());
        r.run(&["fsck", "--strict"]);
    }
}

#[test]
fn abort_and_skip_preserve_unrelated_edits_and_restore_clean_hunks() {
    for (action, flag) in [
        ("cherry-pick", "--abort"),
        ("cherry-pick", "--skip"),
        ("revert", "--abort"),
    ] {
        let r = conflict(action);
        let head = output(&r, &["rev-parse", "HEAD"]);
        r.put("keep", "draft");
        assert!(!r.command(&["switch", "topic"]).status.success());
        r.run(&[action, flag]);
        assert_eq!(output(&r, &["rev-parse", "HEAD"]), head);
        assert_eq!(r.read("keep"), b"draft");
        assert_eq!(r.read("file"), b"local\n");
        assert_eq!(r.root.join("extra").exists(), action == "revert");
        assert!(!r.root.join(".rusty/MERGE_STATE").exists());
    }
}

#[test]
fn prune_respects_retention_index_stash_and_reflog() {
    let r = Repo::new();
    r.base();
    r.put("loose", "unused blob");
    let hash = output(&r, &["hash-object", "loose"])
        .trim_start_matches("Hash = ")
        .to_string();
    let loose = r.root.join(".rusty/objects/blobs").join(&hash);
    assert!(loose.is_file(), "{hash}");
    r.run(&["switch", "topic"]);
    commit(&r, "file", "historical");
    r.run(&["switch", "main"]);
    r.run(&["branch", "-D", "topic"]);
    r.put("file", "saved");
    r.run(&["stash"]);
    r.stage("new", "staged");
    r.run(&["gc"]);
    assert!(loose.exists());
    assert!(output(&r, &["prune", "-n", "--expire", "now"]).contains(&hash));
    assert!(loose.exists());
    r.run(&["prune", "--expire", "now"]);
    assert!(!loose.exists());
    assert_eq!(output(&r, &["show", "HEAD@{1}:file"]), "historical");
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"saved");
    r.run(&["fsck", "--strict"]);
}

#[test]
fn abort_refuses_to_erase_edits_to_provisional_files() {
    let r = conflict("cherry-pick");
    r.put("extra", "draft");
    r.refuse(&["cherry-pick", "--abort"], "local changes");
    assert_eq!(r.read("extra"), b"draft");
    assert!(r.root.join(".rusty/REPLAY_STATE").exists());
    r.put("extra", "added");
    r.run(&["cherry-pick", "--abort"]);
    assert!(!r.root.join("extra").exists());
}

#[test]
fn replay_does_not_publish_unrelated_staged_edits() {
    let r = conflict("cherry-pick");
    r.stage("keep", "other work");
    r.stage("file", "fixed");
    r.run(&["cherry-pick", "--continue"]);
    assert_eq!(output(&r, &["show", "HEAD:keep"]), "base");
    assert!(output(&r, &["diff", "--cached"]).contains("other work"));
    assert!(!output(&r, &["revert", "--help"]).contains("--skip"));
}

#[test]
fn maintenance_keeps_old_dependencies_of_recent_unreachable_trees() {
    use std::time::{Duration, SystemTime};
    let r = Repo::new();
    r.base();
    r.stage("unique", "uncommitted");
    let id = output(&r, &["hash-object", "unique"]);
    let blob = r
        .root
        .join(".rusty/objects/blobs")
        .join(id.trim_start_matches("Hash = "));
    r.run(&["write-tree"]);
    r.run(&["rm", "-f", "unique"]);
    fs::File::options()
        .write(true)
        .open(&blob)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(86400 * 30))
        .unwrap();
    r.run(&["gc", "--expire", "2.weeks.ago"]);
    assert!(blob.exists());
    r.run(&["fsck", "--strict"]);
    r.run(&["gc", "--expire", "now"]);
    assert!(!blob.exists());
    r.run(&["fsck", "--strict"]);
}

#[test]
fn missing_index_blocks_pruning() {
    let r = Repo::new();
    r.base();
    r.stage("draft", "staged");
    fs::remove_file(r.root.join(".rusty/index")).unwrap();
    r.refuse(&["prune", "--expire", "now"], "index");
}

#[test]
fn gc_refuses_corruption_before_deleting_anything() {
    let r = Repo::new();
    r.base();
    r.put("loose", "orphan");
    let hash = output(&r, &["hash-object", "loose"])
        .trim_start_matches("Hash = ")
        .to_string();
    r.put(".rusty/refs/tags/broken", "invalid");
    r.refuse(&["gc", "--expire", "now"], "integrity");
    assert!(r.root.join(".rusty/objects/blobs").join(hash).exists());
}

#[cfg(unix)]
fn interactive(r: &Repo, upstream: &str, edits: &str) -> std::process::Output {
    let editor = r.home.join("editor");
    fs::write(&editor, format!("sed -i '{edits}' \"$1\"\n")).unwrap();
    std::process::Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&r.root)
        .env("HOME", &r.home)
        .env("RUSTY_KG", "0")
        .env("RUSTY_SEQUENCE_EDITOR", format!("sh {}", editor.display()))
        .env("RUSTY_EDITOR", "sed -i s/second/edited/g")
        .args(["rebase", "-i", upstream])
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn interactive_rebase_edits_folds_and_drops() {
    let r = Repo::new();
    r.base();
    for name in ["first", "second", "third", "fourth", "fifth"] {
        commit(&r, name, name);
    }
    let result = interactive(
        &r,
        "topic",
        "2s/pick/reword/;3s/pick/squash/;4s/pick/fixup/;5s/pick/drop/",
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let log = output(&r, &["log", "topic..HEAD"]);
    assert_eq!(log.matches("commit ").count(), 2);
    assert!(log.contains("edited") && log.contains("third"));
    assert!(!log.contains("fourth"));
    assert_eq!(r.read("fourth"), b"fourth");
    assert!(!r.root.join("fifth").exists());
    r.run(&["fsck", "--strict"]);
}

#[cfg(unix)]
#[test]
fn interactive_rebase_reorders_and_can_drop_the_entire_range() {
    let r = Repo::new();
    r.base();
    commit(&r, "one", "one");
    commit(&r, "two", "two");
    assert!(interactive(&r, "topic", "1{h;d;};2G").status.success());
    assert!(output(&r, &["log", "-n1", "--oneline"]).ends_with(" one"));
    assert!(interactive(&r, "topic", "s/^pick/drop/").status.success());
    assert_eq!(
        output(&r, &["rev-parse", "HEAD"]),
        output(&r, &["rev-parse", "topic"])
    );
    assert!(!r.root.join("one").exists());
    assert_eq!(output(&r, &["branch", "--show-current"]), "main");
}

#[cfg(unix)]
#[test]
fn interactive_reword_survives_a_conflict_pause() {
    let r = Repo::new();
    r.base();
    commit(&r, "file", "main\n");
    r.run(&["switch", "topic"]);
    commit(&r, "file", "second\n");
    commit(&r, "extra", "after");
    assert!(
        !interactive(&r, "main", "1s/pick/reword/;2s/pick/fixup/")
            .status
            .success()
    );
    assert!(r.root.join(".rusty/REBASE_STATE").exists());
    r.stage("file", "resolved");
    r.run(&["rebase", "--continue"]);
    assert!(output(&r, &["log", "--oneline", "main..topic"]).ends_with(" edited"));
    assert_eq!(r.read("extra"), b"after");
}

#[cfg(unix)]
#[test]
fn invalid_interactive_plan_leaves_repository_attached() {
    let r = Repo::new();
    r.base();
    commit(&r, "file", "later");
    let before = r.read(".rusty/HEAD");
    for bad in ["1s/pick/squash/", "1p", "1d", "1s/pick/exec/"] {
        assert!(!interactive(&r, "topic", bad).status.success());
        assert_eq!(r.read(".rusty/HEAD"), before);
        assert_eq!(r.read("file"), b"later");
        assert!(!r.root.join(".rusty/REBASE_STATE").exists());
    }
}
