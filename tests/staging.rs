#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;
use serde_json::Value;
use std::fs;

fn output(repo: &Repo, args: &[&str]) -> String {
    let out = repo.command(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn entries(repo: &Repo) -> Value {
    let index: Value = serde_json::from_slice(&repo.read(".rusty/index")).unwrap();
    index["entries"].clone()
}

#[test]
fn add_batches_files_directories_and_deletions_once() {
    let repo = Repo::new();
    repo.base();
    repo.put("sub/one", "new");
    repo.put("-file", "dash");
    repo.put("keep", "not selected");
    fs::remove_file(repo.root.join("file")).unwrap();
    let out = output(&repo, &["add", "sub", "./sub/one", "file", "--", "-file"]);
    assert_eq!(out.matches("sub/one").count(), 1);
    repo.run(&["commit", "-m", "batch"]);
    assert_eq!(output(&repo, &["show", "HEAD:keep"]), "base");
    assert_eq!(output(&repo, &["show", "HEAD:-file"]), "dash");
    assert_eq!(output(&repo, &["show", "HEAD:sub/one"]), "new");
    repo.refuse(&["show", "HEAD:file"], "Path not in snapshot");
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn add_rejects_whole_batch_before_publishing_an_invalid_selection() {
    let repo = Repo::new();
    repo.base();
    repo.put(".rustyignore", "*.log\n");
    repo.put("ignored.log", "ignored");
    repo.put("new", "first");
    let before = repo.read(".rusty/index");
    repo.refuse(&["add", "new", "ignored.log"], "ignored");
    repo.refuse(&["add", "new", "unknown"], "Path not found");
    repo.refuse(&["add", "-f", "new", ".rusty/HEAD"], "internal");
    repo.refuse(&["add", "-f", "new", "../outside"], "outside");
    assert_eq!(repo.read(".rusty/index"), before);
    repo.run(&["add", "-f", "new", "ignored.log"]);
    assert!(entries(&repo)["ignored.log"].is_object());
}

#[test]
fn all_and_update_default_to_repo_root_but_honor_explicit_scopes() {
    let mut repo = Repo::new();
    repo.base();
    repo.stage("src/one", "old");
    repo.run(&["commit", "-m", "nested"]);
    repo.put("src/one", "modified");
    repo.put("src/new", "new");
    repo.put("outside", "new");
    repo.put(".rustyignore", "src/one\n*.log\n");
    repo.put("src/output.log", "ignored");
    fs::remove_file(repo.root.join("file")).unwrap();
    let root = repo.root.clone();
    repo.root = root.join("src");
    let out = output(&repo, &["add", "-u", "."]);
    assert!(out.contains("src/one") && !out.contains("src/new"));
    assert!(output(&repo, &["diff", "--cached"]).contains("+modified"));
    assert!(!output(&repo, &["diff", "--cached"]).contains("a/file"));
    repo.run(&["add", "--update"]);
    let staged = output(&repo, &["diff", "--cached"]);
    assert!(staged.contains("a/file") && !staged.contains("src/new"));
    repo.run(&["add", "--all", "."]);
    let staged = output(&repo, &["diff", "--cached"]);
    assert!(staged.contains("src/new") && !staged.contains("outside"));
    repo.run(&["add", "-A"]);
    repo.root = root;
    let staged = entries(&repo);
    assert!(staged["outside"].is_object());
    assert!(staged["src/output.log"].is_null());
    assert!(staged["file"].is_null());
    assert!(!repo.command(&["add", "-Au"]).status.success());
    assert!(!repo.command(&["add"]).status.success());
}

#[test]
fn add_handles_deleted_directories_and_file_directory_replacements() {
    let repo = Repo::new();
    repo.base();
    repo.stage("old/sub/file", "tracked");
    repo.stage("other/item", "tracked");
    repo.run(&["commit", "-m", "directories"]);
    fs::remove_dir_all(repo.root.join("old")).unwrap();
    fs::remove_dir_all(repo.root.join("other")).unwrap();
    fs::remove_file(repo.root.join("file")).unwrap();
    repo.put("file/child", "new file");
    repo.put("other", "replaced directory");
    repo.run(&["add", "old", "other", "file"]);
    let index = entries(&repo);
    assert!(index["old/sub/file"].is_null() && index["other/item"].is_null());
    assert!(index["file"].is_null() && index["file/child"].is_object());
    assert!(index["other"].is_object());
    repo.run(&["commit", "-m", "replace"]);
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn add_preview_does_not_publish_objects_or_change_the_index() {
    let repo = Repo::new();
    repo.base();
    repo.put("new", "never stored");
    fs::remove_file(repo.root.join("file")).unwrap();
    let count = || {
        fs::read_dir(repo.root.join(".rusty/objects/blobs"))
            .unwrap()
            .count()
    };
    let before = (repo.read(".rusty/index"), count());
    let preview = output(&repo, &["add", "-n", "file", "new", "keep"]);
    assert!(preview.contains("file") && preview.contains("new") && !preview.contains("keep"));
    assert_eq!((repo.read(".rusty/index"), count()), before);
}

#[test]
fn rm_batches_missing_and_present_files_and_stages_deletions() {
    let repo = Repo::new();
    repo.base();
    repo.stage("another", "stay");
    repo.run(&["commit", "-m", "another"]);
    fs::remove_file(repo.root.join("file")).unwrap();
    repo.run(&["rm", "keep", "file", "keep"]);
    assert!(!repo.root.join("keep").exists());
    assert_eq!(entries(&repo).as_object().unwrap().len(), 1);
    repo.run(&["commit", "-m", "remove"]);
    repo.refuse(&["show", "HEAD:keep"], "Path not in snapshot");
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn recursive_rm_requires_opt_in_and_leaves_untracked_and_ignored_files() {
    let repo = Repo::new();
    repo.base();
    repo.stage("src/deep/item", "tracked");
    repo.stage("src/item", "tracked");
    repo.run(&["commit", "-m", "nested"]);
    repo.put(".rustyignore", "*.log\n");
    repo.put("src/ignored.log", "ignored");
    repo.put("src/untracked", "private");
    repo.refuse(&["rm", "src"], "-r");
    let before = repo.read(".rusty/index");
    let preview = output(&repo, &["rm", "-rn", "src", "src/item"]);
    assert_eq!(preview.matches("src/item").count(), 1);
    assert!(!preview.contains("ignored.log") && !preview.contains("untracked"));
    assert_eq!(repo.read("src/deep/item"), b"tracked");
    assert_eq!(repo.read(".rusty/index"), before);
    repo.run(&["rm", "-r", "src"]);
    assert!(!repo.root.join("src/item").exists());
    assert!(!repo.root.join("src/deep").exists());
    assert_eq!(repo.read("src/untracked"), b"private");
    assert_eq!(repo.read("src/ignored.log"), b"ignored");
    assert_eq!(repo.read("keep"), b"base");
}

#[test]
fn rm_checks_the_entire_batch_for_staged_and_local_edits() {
    let repo = Repo::new();
    repo.base();
    repo.put("keep", "local");
    let before = repo.read(".rusty/index");
    repo.refuse(&["rm", "file", "keep"], "local changes");
    assert_eq!(repo.read(".rusty/index"), before);
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read("keep"), b"local");
    repo.run(&["add", "keep"]);
    let staged = repo.read(".rusty/index");
    repo.refuse(&["rm", "file", "keep"], "staged changes");
    repo.put("keep", "newer");
    repo.refuse(&["rm", "--cached", "file", "keep"], "staged changes");
    assert_eq!(repo.read(".rusty/index"), staged);
    assert_eq!(repo.read("file"), b"base");
    repo.run(&["rm", "-fn", "file", "keep"]);
    assert_eq!(repo.read("keep"), b"newer");
    repo.run(&["rm", "-f", "keep"]);
    assert!(!repo.root.join("keep").exists());
    assert_eq!(repo.read("file"), b"base");
}

#[test]
fn rm_refuses_to_delete_the_last_copy_of_a_corrupt_blob() {
    let repo = Repo::new();
    repo.base();
    let before = repo.read(".rusty/index");
    let index = entries(&repo);
    let hash = index["file"]["blob_hash"].as_str().unwrap();
    repo.put(&format!(".rusty/objects/blobs/{hash}"), "corrupt");
    repo.refuse(&["rm", "file"], "corrupt object");
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read(".rusty/index"), before);
}

#[test]
fn force_does_not_bypass_repository_boundaries_or_remove_a_replacement_directory() {
    let repo = Repo::new();
    repo.base();
    let before = repo.read(".rusty/index");
    fs::remove_file(repo.root.join("keep")).unwrap();
    repo.put("keep/other", "untracked");
    for path in ["keep", ".rusty/index", "../home", ""] {
        assert!(
            !repo
                .command(&["rm", "-rf", "--ignore-unmatch", "file", path])
                .status
                .success()
        );
        assert_eq!(repo.read("file"), b"base");
        assert_eq!(repo.read("keep/other"), b"untracked");
        assert_eq!(repo.read(".rusty/index"), before);
    }
}

#[test]
fn cached_multi_remove_and_ignore_unmatch_preserve_worktree() {
    let repo = Repo::new();
    repo.base();
    repo.put("keep", "local");
    repo.put("extra", "untracked");
    let before = repo.read(".rusty/index");
    repo.refuse(&["rm", "-fc", "file", "extra"], "not tracked");
    repo.refuse(&["rm", "-f", "file", "extra"], "not tracked");
    assert_eq!(repo.read(".rusty/index"), before);
    repo.run(&[
        "rm",
        "--cached",
        "--ignore-unmatch",
        "file",
        "extra",
        "keep",
    ]);
    assert!(entries(&repo).as_object().unwrap().is_empty());
    repo.run(&["rm", "--ignore-unmatch", "extra"]);
    assert_eq!(repo.read("extra"), b"untracked");
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read("keep"), b"local");
}

#[cfg(unix)]
#[test]
fn rm_detects_mode_changes_and_force_never_follows_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let repo = Repo::new();
    repo.base();
    fs::set_permissions(repo.root.join("keep"), fs::Permissions::from_mode(0o755)).unwrap();
    repo.refuse(&["rm", "keep"], "local changes");
    let before = repo.read(".rusty/index");
    fs::remove_file(repo.root.join("keep")).unwrap();
    symlink("file", repo.root.join("keep")).unwrap();
    repo.refuse(&["rm", "-rf", "."], "symlink");
    repo.refuse(&["add", "-f", "keep"], "symlink");
    assert!(repo.root.join("keep").is_symlink());
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read(".rusty/index"), before);
}

#[test]
fn conflict_resolution_is_atomic_across_paths_and_previews() {
    let repo = Repo::new();
    repo.base();
    for branch in ["topic", "main"] {
        repo.run(&["switch", branch]);
        repo.stage("keep", branch);
        repo.stage("file", branch);
        repo.run(&["commit", "-m", branch]);
    }
    repo.refuse(&["merge", "topic"], "paused with conflicts");
    repo.put("file", "resolved");
    let snapshot = || [".rusty/MERGE_STATE", ".rusty/index", "file", "keep"].map(|p| repo.read(p));
    let before = snapshot();
    repo.run(&["add", "--dry-run", "file", "keep"]);
    repo.refuse(&["add", "file", "missing"], "Path not found");
    repo.run(&["rm", "-fn", "keep"]);
    assert_eq!(snapshot(), before);
    repo.run(&["rm", "-f", "keep"]);
    repo.run(&["add", "-u"]);
    repo.run(&["commit", "-m", "resolved"]);
    assert_eq!(output(&repo, &["show", "HEAD:file"]), "resolved");
    repo.refuse(&["show", "HEAD:keep"], "Path not in snapshot");
    repo.run(&["fsck", "--strict"]);
}
