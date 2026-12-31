#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use std::fs;

fn out(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().into()
}
fn status(r: &Repo) -> serde_json::Value {
    serde_json::from_str(&out(r, &["status", "--json"])).unwrap()
}
fn divergent() -> Repo {
    let r = Repo::new();
    r.base();
    r.stage("file", "next");
    r.run(&["commit", "-m", "second"]);
    r
}
#[test]
fn tracking_follows_rename_and_unset_overrides_implicit_origin() {
    let r = divergent();
    r.put(
        ".rusty/refs/remotes/origin/release",
        r.read(".rusty/refs/heads/topic"),
    );
    r.put(
        ".rusty/refs/remotes/origin/trunk",
        r.read(".rusty/refs/heads/main"),
    );
    r.run(&["branch", "-u", "origin/release"]);
    assert_eq!(status(&r)["ahead"], 1);
    assert_eq!(
        out(&r, &["rev-parse", "@{u}"]),
        out(&r, &["rev-parse", "topic"])
    );
    r.run(&["branch", "-m", "trunk"]);
    assert_eq!(status(&r)["upstream"], "origin/release");
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "origin/release");
    r.refuse(&["branch", "-u", "origin/missing"], "upstream");
    assert_eq!(status(&r)["upstream"], "origin/release");
    r.run(&["branch", "--unset-upstream"]);
    assert!(status(&r)["upstream"].is_null());
    r.refuse(&["pull"], "upstream");
}
#[test]
fn local_tracking_survives_target_rename_and_pull_needs_no_network() {
    let r = divergent();
    r.run(&["branch", "--set-upstream-to=main", "topic"]);
    r.run(&["branch", "-m", "trunk"]);
    r.run(&["switch", "topic"]);
    assert_eq!(status(&r)["behind"], 1);
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "trunk");
    r.run(&["pull"]);
    assert_eq!(r.read("file"), b"next");
    r.run(&["branch", "-d", "trunk"]);
    assert!(status(&r)["upstream"].is_null());
}
#[test]
fn previous_branch_survives_commits_and_renames() {
    let r = divergent();
    r.refuse(&["switch", "-"], "previous");
    r.run(&["switch", "topic"]);
    r.stage("keep", "new");
    r.run(&["commit", "-m", "change"]);
    r.run(&["branch", "-m", "main", "trunk"]);
    r.run(&["switch", "-"]);
    assert_eq!(out(&r, &["branch", "--show-current"]), "trunk");
    r.run(&["checkout", "-"]);
    assert_eq!(r.read("keep"), b"new");
    r.run(&["switch", "--detach", "trunk"]);
    r.run(&["switch", "-"]);
    assert_eq!(out(&r, &["branch", "--show-current"]), "topic");
}
#[test]
fn orphan_starts_empty_and_keeps_untracked_files() {
    let r = Repo::new();
    r.base();
    r.put("draft", "mine");
    r.put("file", "dirty");
    r.refuse(&["switch", "--orphan", "fresh"], "local changes");
    r.run(&["restore", "file"]);
    r.run(&["switch", "--orphan", "fresh"]);
    assert_eq!(out(&r, &["branch", "--show-current"]), "fresh");
    assert!(!r.root.join("file").exists());
    assert_eq!(r.read("draft"), b"mine");
    r.stage("new", "root");
    r.run(&["commit", "-m", "root"]);
    assert!(!r.command(&["rev-parse", "HEAD^"]).status.success());
    r.run(&["switch", "-"]);
    assert_eq!(r.read("file"), b"base");
    r.run(&["fsck", "--strict"]);
}
#[test]
fn unrelated_staged_and_working_edits_cross_branches_independently() {
    let r = divergent();
    r.stage("keep", "index");
    r.put("keep", "work");
    r.stage("added", "staged");
    r.put("added", "newer");
    r.run(&["switch", "topic"]);
    assert_eq!(r.read("file"), b"base");
    assert_eq!(r.read("keep"), b"work");
    r.run(&["checkout", "-b", "third", "main"]);
    assert_eq!(r.read("file"), b"next");
    r.run(&["commit", "-m", "kept"]);
    assert_eq!(out(&r, &["show", "HEAD:keep"]), "index");
    assert_eq!(out(&r, &["show", "HEAD:added"]), "staged");
    assert_eq!(r.read("added"), b"newer");
}
#[test]
fn changed_destination_refuses_staged_and_unstaged_overwrites() {
    let r = divergent();
    r.stage("file", "index");
    r.put("file", "work");
    let index = r.read(".rusty/index");
    r.refuse(&["switch", "topic"], "staged changes");
    assert_eq!(r.read(".rusty/index"), index);
    r.run(&["restore", "--staged", "file"]);
    r.refuse(&["checkout", "topic"], "local changes");
    assert_eq!(r.read("file"), b"work");
    assert_eq!(out(&r, &["branch", "--show-current"]), "main");
}
fn shape() -> Repo {
    let r = Repo::new();
    r.base();
    fs::remove_file(r.root.join("file")).unwrap();
    r.put("file/sub/child", "nested");
    r.run(&["add", "file"]);
    r.run(&["commit", "-m", "directory"]);
    r
}
#[test]
fn file_directory_switches_round_trip() {
    let r = shape();
    for _ in 0..2 {
        r.run(&["switch", "topic"]);
        assert_eq!(r.read("file"), b"base");
        r.run(&["checkout", "main"]);
        assert_eq!(r.read("file/sub/child"), b"nested");
    }
    r.run(&["fsck", "--strict"]);
}
#[test]
fn directory_replacement_refuses_untracked_descendants() {
    let r = shape();
    r.put("file/sub/draft", "mine");
    r.refuse(&["switch", "topic"], "untracked");
    assert_eq!(r.read("file/sub/draft"), b"mine");
    assert_eq!(r.read("file/sub/child"), b"nested");
    assert!(!r.root.join(".rusty/transactions/active.json").exists());
}
#[test]
fn checkout_conflict_sides_preserve_index_and_require_staging() {
    for op in ["merge", "rebase"] {
        let r = divergent();
        r.run(&["switch", "topic"]);
        r.stage("file", "topic");
        r.run(&["commit", "-m", "topic"]);
        r.refuse(&[op, "main"], "paused");
        let index = r.read(".rusty/index");
        r.run(&["checkout", "--ours", "--", "file"]);
        assert_eq!(
            r.read("file"),
            if op == "merge" { "topic" } else { "next" }.as_bytes()
        );
        r.run(&["checkout", "--theirs", "--", "file"]);
        assert_eq!(
            r.read("file"),
            if op == "merge" { "next" } else { "topic" }.as_bytes()
        );
        assert_eq!(r.read(".rusty/index"), index);
        assert_eq!(status(&r)["operation"]["conflicts"][0]["path"], "file");
    }
}

#[test]
fn unchanged_committed_path_must_still_have_a_valid_destination_blob() {
    let r = divergent();
    r.stage("unique", "unrelated content");
    r.run(&["commit", "-m", "shared"]);
    r.run(&["branch", "parallel"]);
    r.stage("file", "next version");
    r.run(&["commit", "-m", "new version"]);
    let index: serde_json::Value = serde_json::from_slice(&r.read(".rusty/index")).unwrap();
    let hash = index["entries"]["unique"]["blob_hash"].as_str().unwrap();
    r.put(&format!(".rusty/objects/blobs/{hash}"), "broken");
    r.refuse(&["switch", "parallel"], "corrupt object");
    assert_eq!(r.read("file"), b"next version");
    assert_eq!(out(&r, &["branch", "--show-current"]), "main");
}

#[test]
fn metadata_only_tracking_preserves_staged_deletion_and_unstaged_content() {
    let r = Repo::new();
    r.base();
    r.put(
        ".rusty/refs/remotes/origin/remote",
        r.read(".rusty/refs/heads/main"),
    );
    r.run(&["rm", "--cached", "file"]);
    r.stage("keep", "staged");
    r.put("keep", "draft");
    let index = r.read(".rusty/index");
    r.run(&["checkout", "remote"]);
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("keep"), b"draft");
    assert_eq!(r.read("file"), b"base");
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "origin/remote");
}

#[test]
fn failed_navigation_does_not_change_previous_or_publish_partial_metadata() {
    let r = divergent();
    r.run(&["switch", "topic"]);
    r.run(&["switch", "-"]);
    let before = r.read(".rusty/navigation.json");
    r.put("file", "local");
    r.refuse(&["switch", "-c", "failed", "topic"], "local changes");
    assert_eq!(r.read(".rusty/navigation.json"), before);
    assert!(!r.root.join(".rusty/refs/heads/failed").exists());
    r.run(&["restore", "file"]);
    r.run(&["switch", "-"]);
    assert_eq!(out(&r, &["branch", "--show-current"]), "topic");
}

#[test]
fn orphan_refuses_staged_changes_and_invalid_names() {
    let r = Repo::new();
    r.base();
    r.stage("added", "only copy");
    let before = r.read(".rusty/index");
    for name in ["bad name", "refs/heads/x", "topic", "new"] {
        assert!(!r.command(&["switch", "--orphan", name]).status.success());
    }
    assert_eq!(r.read(".rusty/index"), before);
    assert_eq!(r.read("added"), b"only copy");
    assert_eq!(r.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
}
