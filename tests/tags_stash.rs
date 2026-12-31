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
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

#[test]
fn show_distinguishes_index_from_reverted_working_copy() {
    let r = Repo::new();
    r.base();
    r.stage("file", "stage\n");
    r.put("file", "base");
    r.run(&["stash"]);
    let summary = out(&r, &["stash", "show"]);
    assert!(
        summary.contains("file") && summary.contains("Staged") && !summary.contains("No changes"),
        "{summary}"
    );
    let patch = out(&r, &["stash", "show", "-p"]);
    assert!(
        patch.contains("+stage") && patch.contains("-stage"),
        "{patch}"
    );
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"base");
    r.run(&["restore", "file"]);
    assert_eq!(r.read("file"), b"stage\n");
}

#[test]
fn staged_only_preserves_independent_changes_even_in_same_file() {
    let r = Repo::new();
    r.stage("file", "a\nb\nc\n");
    r.stage("other", "base");
    r.run(&["commit", "-m", "base"]);
    r.stage("file", "A\nb\nc\n");
    r.put("file", "A\nb\nC\n");
    r.put("other", "draft");
    let index = r.read(".rusty/index");
    r.run(&["stash", "push", "--staged"]);
    assert_eq!(r.read("file"), b"a\nb\nC\n");
    assert_eq!(r.read("other"), b"draft");
    assert!(!out(&r, &["stash", "show", "-p"]).contains("+C"));
    r.run(&["stash", "pop"]);
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("file"), b"A\nb\nC\n");
}

#[test]
fn staged_only_refuses_overlapping_edits_atomically() {
    let r = Repo::new();
    r.base();
    r.stage("keep", "index");
    r.stage("file", "staged");
    r.put("file", "newer");
    let index = r.read(".rusty/index");
    r.refuse(&["stash", "--staged"], "overlap");
    assert_eq!(index, r.read(".rusty/index"));
    assert_eq!(r.read("keep"), b"index");
    assert_eq!(r.read("file"), b"newer");
    assert!(!r.root.join(".rusty/stashes.json").exists());
}

#[test]
fn staged_only_cannot_silently_drop_an_unstaged_reversal() {
    let r = Repo::new();
    r.base();
    r.stage("file", "staged");
    r.put("file", "base");
    let before = r.read(".rusty/index");
    r.refuse(&["stash", "push", "--staged"], "overlap");
    assert_eq!(r.read(".rusty/index"), before);
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join(".rusty/stashes.json").exists());
}

#[test]
fn staged_pop_collision_can_be_retried() {
    let r = Repo::new();
    r.base();
    r.stage("file", "staged");
    r.run(&["stash", "-S"]);
    let stash = r.read(".rusty/stashes.json");
    let index = r.read(".rusty/index");
    r.put("file", "private");
    r.refuse(&["stash", "pop"], "overlap");
    assert_eq!(r.read(".rusty/stashes.json"), stash);
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("file"), b"private");
    r.run(&["restore", "file"]);
    r.run(&["stash", "pop"]);
    assert_eq!(r.read("file"), b"staged");
}

#[test]
fn empty_path_batch_and_incompatible_options_leave_work_intact() {
    let r = Repo::new();
    r.base();
    r.stage("file", "index");
    r.put("keep", "draft");
    let before = r.read(".rusty/index");
    for args in [
        &["stash", "push", "--"][..],
        &["stash", "push", "-S", "-u"],
        &["stash", "-S", "--keep-index"],
        &["stash", "list", "-S"],
    ] {
        assert!(!r.command(args).status.success(), "{args:?}");
    }
    assert_eq!(before, r.read(".rusty/index"));
    assert_eq!(r.read("keep"), b"draft");
    assert!(!r.root.join(".rusty/stashes.json").exists());
}

#[test]
fn path_selection_is_atomic_and_includes_only_selected_untracked_files() {
    let r = Repo::new();
    r.base();
    r.stage("file", "index");
    r.put("file", "work");
    r.stage("keep", "staged");
    r.put("keep", "draft");
    r.put("dir/a", "new");
    r.put("private", "private");
    let index = r.read(".rusty/index");
    r.refuse(&["stash", "push", "--", "file", "missing"], "missing");
    assert_eq!(index, r.read(".rusty/index"));
    assert_eq!(r.read("file"), b"work");
    r.run(&["stash", "push", "-u", "--", "file", "dir"]);
    assert_eq!(r.read("file"), b"base");
    assert_eq!(r.read("keep"), b"draft");
    assert!(!r.root.join("dir/a").exists());
    assert_eq!(r.read("private"), b"private");
    assert!(!out(&r, &["stash", "show"]).contains("keep"));
    r.run(&["stash", "pop"]);
    assert_eq!(index, r.read(".rusty/index"));
    assert_eq!(r.read("file"), b"work");
    assert_eq!(r.read("dir/a"), b"new");
}

#[test]
fn selected_staged_additions_and_deletions_round_trip() {
    let r = Repo::new();
    r.base();
    r.stage("added", "new");
    r.run(&["rm", "file"]);
    r.stage("keep", "unchanged");
    let index = r.read(".rusty/index");
    r.run(&["stash", "push", "-S", "--", "added", "file"]);
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join("added").exists());
    assert_eq!(r.read("keep"), b"unchanged");
    r.run(&["stash", "pop"]);
    assert_eq!(r.read(".rusty/index"), index);
    assert!(!r.root.join("file").exists());
    assert_eq!(r.read("added"), b"new");
}

#[test]
fn stash_branch_restores_selected_entry_at_its_base() {
    let r = Repo::new();
    r.base();
    r.stage("file", "index");
    r.put("file", "draft");
    r.put("new", "new");
    let index = r.read(".rusty/index");
    r.run(&["stash", "push", "-u", "-m", "old"]);
    r.stage("file", "later");
    r.run(&["commit", "-m", "later"]);
    r.put("keep", "another");
    r.run(&["stash", "push", "-m", "latest"]);
    r.run(&["stash", "branch", "rescue", "stash@{1}"]);
    assert_eq!(out(&r, &["branch", "--show-current"]), "rescue");
    assert_eq!(
        out(&r, &["rev-parse", "HEAD"]),
        out(&r, &["rev-parse", "topic"])
    );
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("new"), b"new");
    assert_eq!(r.read("file"), b"draft");
    assert_eq!(out(&r, &["stash", "list"]), "stash@{0}: latest");
    r.run(&["fsck", "--strict"]);
}

#[test]
fn stash_branch_collision_publishes_nothing() {
    let r = Repo::new();
    r.base();
    r.put("draft", "mine");
    r.run(&["stash", "-u"]);
    r.put("draft", "other");
    let saved = r.read(".rusty/stashes.json");
    r.refuse(&["stash", "branch", "rescue"], "untracked");
    assert_eq!(saved, r.read(".rusty/stashes.json"));
    assert_eq!(r.read("draft"), b"other");
    assert!(!r.root.join(".rusty/refs/heads/rescue").exists());
    assert_eq!(out(&r, &["branch", "--show-current"]), "main");
}

#[test]
fn stash_branch_protects_untracked_file_at_an_index_only_path() {
    let r = Repo::new();
    r.base();
    r.stage("new", "staged");
    std::fs::remove_file(r.root.join("new")).unwrap();
    r.run(&["stash"]);
    r.put("new", "untracked");
    let before = r.read(".rusty/stashes.json");
    r.refuse(&["stash", "branch", "rescue"], "untracked");
    assert_eq!(r.read("new"), b"untracked");
    assert_eq!(r.read(".rusty/stashes.json"), before);
    assert!(!r.root.join(".rusty/refs/heads/rescue").exists());
}

#[test]
fn tag_filters_and_force_replacement() {
    let r = Repo::new();
    r.base();
    r.run(&["tag", "release/v1"]);
    r.run(&["tag", "other"]);
    r.stage("file", "next");
    r.run(&["commit", "-m", "next"]);
    r.run(&["tag", "release/v2", "-m", "two"]);
    assert_eq!(
        out(&r, &["tag", "-l", "release/*", "-n"]),
        "release/v1\nrelease/v2  two"
    );
    assert_eq!(out(&r, &["tag", "--contains", "HEAD"]), "release/v2");
    assert_eq!(
        out(&r, &["tag", "--points-at", "topic"]),
        "other\nrelease/v1"
    );
    assert_eq!(
        out(&r, &["tag", "--merged", "topic", "-l", "release/*"]),
        "release/v1"
    );
    assert_eq!(out(&r, &["tag", "-l"]), "other\nrelease/v1\nrelease/v2");
    let old = r.read(".rusty/refs/tags/release/v2");
    r.refuse(&["tag", "-f", "release/v2", "missing"], "missing");
    assert_eq!(r.read(".rusty/refs/tags/release/v2"), old);
    r.run(&["tag", "-f", "release/v2", "topic"]);
    assert_eq!(out(&r, &["show", "release/v2:file"]), "base");
    r.refuse(&["tag", "-v", "release/v2"], "not signed");
}

#[cfg(unix)]
#[test]
fn signed_tag_binds_name_target_and_message() {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let r = Repo::new();
    r.base();
    let home = r.home.join("gnupg");
    fs::create_dir(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    if Command::new("gpg").arg("--version").output().is_err() {
        return;
    }
    assert!(
        Command::new("gpg")
            .env("GNUPGHOME", &home)
            .args([
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
                "--quick-generate-key",
                "Tag Test <tag@example.invalid>",
                "ed25519",
                "sign",
                "1d"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    let tag = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rusty"))
            .current_dir(&r.root)
            .env("HOME", &r.home)
            .env("GNUPGHOME", &home)
            .arg("tag")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(tag(&["-s", "-m", "release", "v1"]).status.success());
    assert!(tag(&["-v", "v1"]).status.success());
    let original = r.read(".rusty/refs/tags/v1");
    assert!(
        !tag(&["-f", "-u", "missing@example.invalid", "-m", "bad", "v1"])
            .status
            .success()
    );
    assert_eq!(original, r.read(".rusty/refs/tags/v1"));
    r.put(".rusty/refs/tags/v2", &original);
    assert!(!tag(&["-v", "v2"]).status.success());
    let mut value: serde_json::Value = serde_json::from_slice(&original).unwrap();
    value["annotation"]["message"] = "altered".into();
    r.put(".rusty/refs/tags/v1", value.to_string());
    assert!(!tag(&["-v", "v1"]).status.success());
    value["annotation"]["message"] = "release".into();
    value["target"] = "a".repeat(64).into();
    r.put(".rusty/refs/tags/v1", value.to_string());
    assert!(!tag(&["-v", "v1"]).status.success());
}
