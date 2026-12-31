#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

fn invoke(r: &Repo, args: &[&str], input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .args(args)
        .current_dir(&r.root)
        .env("HOME", &r.home)
        .env("RUSTY_KG", "0")
        .env("RUSTY_EDITOR", "printf 'edited' >")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().into()
}
fn out(r: &Repo, args: &[&str]) -> String {
    invoke(r, args, "")
}
#[test]
fn init_repairs_only_empty_skeletons_and_isolates_bare_stores() {
    let mut r = Repo::new();
    fs::create_dir_all(r.root.join("partial/.rusty/objects/blobs")).unwrap();
    r.put("partial/.rusty/.HEAD.rusty-tmp-111-0", "ref: refs/");
    r.run(&["init", "-b", "dev", "partial"]);
    assert_eq!(r.read("partial/.rusty/HEAD"), b"ref: refs/heads/dev\n");
    r.put("broken/.rusty/objects/blobs/data", "save");
    r.refuse(&["init", "broken"], "partial");
    assert_eq!(r.read("broken/.rusty/objects/blobs/data"), b"save");
    r.run(&["init", "--bare", "store"]);
    r.root.push("store");
    assert!(r.root.join("HEAD").exists());
    r.run(&["fsck"]);
    r.refuse(&["add", "HEAD"], "bare");
}

#[test]
fn ordinary_marker_filename_does_not_hide_a_directory() {
    let r = Repo::new();
    r.put("docs/rusty-bare", "ordinary file");
    r.run(&["add", "docs"]);
    assert!(out(&r, &["status", "-s"]).contains("A  docs/rusty-bare"));
}

#[test]
fn refusing_interactive_changes_leaves_index_and_files_intact() {
    let r = Repo::new();
    r.base();
    let index = r.read(".rusty/index");
    r.put("file", "edit");
    r.put("draft", "new");
    r.refuse(&["add", "-i", "file"], "cancelled");
    r.refuse(&["clean", "-i", "draft"], "cancelled");
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("draft"), b"new");
}

#[test]
fn invalid_init_branch_does_not_create_layout() {
    let r = Repo::new();
    r.refuse(
        &["init", "--initial-branch", "branch name", "other"],
        "Invalid",
    );
    assert!(!r.root.join("other").exists());
}

#[test]
fn blank_commit_is_refused_and_amend_no_edit_keeps_parent_and_subject() {
    let r = Repo::new();
    r.refuse(&["commit", "--allow-empty", "-m", ""], "empty");
    r.run(&["commit", "--allow-empty", "-m", "first"]);
    r.stage("f", "new");
    r.run(&["commit", "--amend", "--no-edit"]);
    assert_eq!(out(&r, &["show", "HEAD:f"]), "new");
    let log = out(&r, &["log", "--oneline"]);
    assert!(log.ends_with(" first") && log.lines().count() == 1);
}
#[test]
fn config_rejects_bad_types_and_malformed_remote_maps() {
    let r = Repo::new();
    for key in ["remotes", "kg.enabled", "ignore.honor_gitignore", "user"] {
        r.refuse(&["config", key, "oops"], "Invalid");
    }
    r.put(".rusty/config", r#"{"remotes":"oops"}"#);
    r.refuse(
        &["remote", "add", "test", "https://example.invalid"],
        "Invalid",
    );
    assert_eq!(r.read(".rusty/config"), br#"{"remotes":"oops"}"#);
}
#[test]
fn config_scopes_types_and_author_fallback() {
    let r = Repo::new();
    r.run(&["config", "--global", "user.name", "Global"]);
    assert!(out(&r, &["config", "--show-origin", "user.name"]).contains("Global"));
    r.base();
    assert!(out(&r, &["show"]).contains("Author: Global"));
    r.run(&["config", "user.name", "Local"]);
    assert_eq!(out(&r, &["config", "user.name"]), "Local");
    r.run(&["config", "--bool", "ignore.honor_gitignore", "yes"]);
    r.run(&["config", "--type=int", "custom.count", "42"]);
    let v: Value = serde_json::from_slice(&r.read(".rusty/config")).unwrap();
    assert_eq!(v["ignore"]["honor_gitignore"], true);
    assert_eq!(v["custom"]["count"], 42);
}
#[test]
fn commit_message_amend_and_auto_stage() {
    let r = Repo::new();
    r.base();
    let base = out(&r, &["rev-parse", "HEAD"]);
    r.put("file", "modified");
    fs::remove_file(r.root.join("keep")).unwrap();
    r.put("draft", "untracked");
    r.refuse(&["commit", "-am", "   "], "empty");
    r.run(&["commit", "-am", "update", "--author", "Ada"]);
    assert_eq!(out(&r, &["show", "HEAD:file"]), "modified");
    assert!(!r.command(&["show", "HEAD:keep"]).status.success());
    assert!(!r.command(&["show", "HEAD:draft"]).status.success());
    r.run(&["commit", "--amend", "-m", "revised"]);
    assert_eq!(out(&r, &["rev-parse", "HEAD^"]), base);
    assert!(out(&r, &["show"]).contains("Author: Ada"));
    r.run(&["commit", "--allow-empty", "-m", "checkpoint"]);
}
#[cfg(unix)]
#[test]
fn commit_editor_and_signer_failure_are_atomic() {
    let r = Repo::new();
    r.base();
    r.put("file", "edited");
    let index = r.read(".rusty/index");
    r.refuse(
        &[
            "commit",
            "-a",
            "-Snonexistent-test-key@invalid",
            "-m",
            "signed",
        ],
        "sign",
    );
    assert_eq!(r.read(".rusty/index"), index);
    invoke(&r, &["commit", "-a"], "");
    assert!(out(&r, &["log", "-n1", "--oneline"]).ends_with(" edited"));
}
#[test]
fn branch_status_counts_and_short_format() {
    let r = Repo::new();
    r.base();
    r.put(
        ".rusty/refs/remotes/origin/main",
        r.read(".rusty/refs/heads/main"),
    );
    r.stage("file", "change");
    r.run(&["commit", "-m", "ahead"]);
    r.stage("file", "staged");
    r.put("file", "unstaged");
    let v: Value = serde_json::from_str(&out(&r, &["status", "--json"])).unwrap();
    assert_eq!(v["branch"], "main");
    assert_eq!(v["ahead"], 1);
    assert_eq!(v["behind"], 0);
    assert!(out(&r, &["status", "-sb"]).contains("MM file"));
}
#[test]
fn interactive_add_and_restore_preserve_declined_hunks() {
    let r = Repo::new();
    let old = "old\n1\n2\n3\n4\n5\n6\n7\nend\n";
    let new = "new\n1\n2\n3\n4\n5\n6\n7\nlast\n";
    r.stage("file", old);
    r.run(&["commit", "-m", "base"]);
    r.put("file", new);
    invoke(&r, &["add", "-p", "file"], "y\nn\n");
    r.run(&["commit", "-m", "part"]);
    assert_eq!(
        out(&r, &["show", "HEAD:file"]),
        old.replace("old", "new").trim_end()
    );
    invoke(&r, &["restore", "-p", "file"], "y\n");
    assert_eq!(r.read("file"), old.replace("old", "new").as_bytes());
    r.put("a", "one");
    r.put("b", "two");
    invoke(&r, &["add", "-i", "a", "b"], "y\nn\n");
    assert!(out(&r, &["status", "-s"]).contains("?? b"));
}
#[test]
fn move_batch_keeps_dirty_versions_and_preflights_collisions() {
    let r = Repo::new();
    r.stage("dir/f", "staged");
    r.put("dir/f", "working");
    r.stage("x", "x");
    r.put("dest/x", "collision");
    r.refuse(&["mv", "dir", "x", "dest"], "exists");
    r.run(&["mv", "-nf", "dir", "x", "dest"]);
    assert!(r.root.join("dir/f").exists());
    r.run(&["mv", "-f", "dir", "x", "dest"]);
    assert_eq!(r.read("dest/dir/f"), b"working");
    assert!(!r.root.join("dir").exists());
    r.run(&["commit", "-m", "move"]);
    assert_eq!(out(&r, &["show", "HEAD:dest/dir/f"]), "staged");
}
#[test]
fn clean_filters_and_ignore_stdin() {
    let r = Repo::new();
    r.put(".rustyignore", "*.log\n");
    for f in ["a/x.log", "a/y.log", "a/draft", "b/z.log"] {
        r.put(f, "data");
    }
    let v: Value = serde_json::from_str(&invoke(
        &r,
        &["check-ignore", "--stdin", "--json", "--non-matching"],
        "a/x.log\na/draft\n",
    ))
    .unwrap();
    assert_eq!(v[0]["ignored"], true);
    assert_eq!(v[1]["ignored"], false);
    r.run(&["clean", "-fX", "-e", "y.log", "a"]);
    assert!(!r.root.join("a/x.log").exists());
    assert!(r.root.join("a/y.log").exists());
    assert!(r.root.join("b/z.log").exists());
    invoke(&r, &["clean", "-ix", "a/draft"], "y\n");
    assert!(!r.root.join("a/draft").exists());
}
#[test]
fn hash_only_typed_storage_and_subtree() {
    let r = Repo::new();
    let hash = invoke(&r, &["hash-object", "--stdin", "--hash-only"], "unique");
    let id = hash.strip_prefix("Hash = ").unwrap();
    assert!(!r.root.join(".rusty/objects/blobs").join(id).exists());
    r.stage("dir/file", "unique");
    r.stage("other", "outside");
    let tree = out(&r, &["write-tree", "--prefix", "dir/"]);
    let id = tree.strip_prefix("Root tree: ").unwrap();
    let data = fs::read_to_string(r.root.join(".rusty/objects/trees").join(id)).unwrap();
    assert!(data.contains("\"file\"") && !data.contains("outside") && !data.contains("other"));
    assert_eq!(
        invoke(&r, &["hash-object", "-t", "tree", "--stdin"], &data),
        format!("Hash = {id}")
    );
    assert!(
        !r.command(&["hash-object", "-t", "tree", "other"])
            .status
            .success()
    );
    r.run(&["fsck", "--strict"]);
}

#[test]
fn bisect_restore_unblocks_reset() {
    let r = Repo::new();
    r.base();
    for change in ["two", "three"] {
        r.stage("file", change);
        r.run(&["commit", "-m", change]);
    }
    r.run(&["bisect", "start", "HEAD", "topic"]);
    r.put("file", "dirty");
    r.run(&["restore", "file"]);
    assert_eq!(r.read("file"), b"two");
    r.run(&["bisect", "reset"]);
    assert_eq!(r.read("file"), b"three");
}

#[test]
fn nested_bare_objects_are_never_staged_or_cleaned() {
    let r = Repo::new();
    r.run(&["init", "--bare", "storage"]);
    r.run(&["add", "-A"]);
    assert!(!out(&r, &["status", "-s"]).contains("storage/"));
    r.run(&["clean", "-fdx"]);
    assert!(r.root.join("storage/HEAD").is_file());
    r.refuse(&["add", "-f", "storage/HEAD"], "bare");
}

#[test]
fn clean_ignored_does_not_remove_internal_graph_store() {
    let r = Repo::new();
    r.put(".kg/graph", "private");
    r.run(&["clean", "-fdx"]);
    assert_eq!(r.read(".kg/graph"), b"private");
}

#[test]
fn restore_staged_patch_keeps_worktree() {
    let r = Repo::new();
    r.base();
    r.stage("file", "staged");
    r.put("file", "local");
    invoke(&r, &["restore", "-Sp", "file"], "y\n");
    assert_eq!(r.read("file"), b"local");
    assert!(out(&r, &["diff", "--cached"]).is_empty());
}

#[test]
fn ignored_directory_stages_tracked_edits_and_leaves_untracked_files() {
    let r = Repo::new();
    r.stage("dir/known", "base");
    r.run(&["commit", "-m", "base"]);
    r.put(".rustyignore", "dir/\n");
    r.put("dir/known", "new");
    r.put("dir/unknown", "private");
    r.run(&["add", "dir"]);
    r.run(&["commit", "-m", "tracked"]);
    assert_eq!(out(&r, &["show", "HEAD:dir/known"]), "new");
    assert!(!r.command(&["show", "HEAD:dir/unknown"]).status.success());
}

#[cfg(unix)]
#[test]
fn signed_commit_verifies_against_unsigned_payload() {
    let r = Repo::new();
    let home = r.home.join("gnupg");
    fs::create_dir(&home).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let gpg = || {
        let mut cmd = Command::new("gpg");
        cmd.env("GNUPGHOME", &home);
        cmd
    };
    if gpg().arg("--version").output().is_err() {
        return;
    }
    assert!(
        gpg()
            .args([
                "--batch",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "",
                "--quick-generate-key",
                "Test <test@example.invalid>",
                "ed25519",
                "sign",
                "1d"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    r.base();
    r.stage("file", "new");
    let result = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&r.root)
        .env("GNUPGHOME", &home)
        .env("HOME", &r.home)
        .env("RUSTY_KG", "0")
        .args(["commit", "-S", "-m", "signed"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let id = out(&r, &["rev-parse", "HEAD"]);
    let data = String::from_utf8(r.read(&format!(".rusty/objects/commits/{id}"))).unwrap();
    let v: Value = serde_json::from_str(&data).unwrap();
    r.put("signature", v["signature"].as_str().unwrap());
    r.put(
        "payload",
        format!("{}}}", data.rsplit_once(",\"signature\":").unwrap().0),
    );
    assert!(
        gpg()
            .current_dir(&r.root)
            .args(["--verify", "signature", "payload"])
            .output()
            .unwrap()
            .status
            .success()
    );
    r.run(&["fsck", "--strict"]);
}
