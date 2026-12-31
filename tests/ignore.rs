//! Integration tests for `.rustyignore` behavior.
//!
//! These drive the installed `rusty` binary so they cover argument parsing,
//! discovery, the index, and status output together.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::TempDir;

const RUSTY: &str = env!("CARGO_BIN_EXE_rusty");

fn run_rusty(repo: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(RUSTY);
    cmd.current_dir(repo)
        .args(args)
        .env("RUSTY_GLOBAL_IGNORE", "")
        .env("RUSTY_KG", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run_rusty_output(repo: &Path, args: &[&str]) -> std::process::Output {
    run_rusty(repo, args).output().expect("failed to run rusty")
}

fn assert_ok(repo: &Path, args: &[&str]) -> String {
    let out = run_rusty_output(repo, args);
    assert!(
        out.status.success(),
        "rusty {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_err_contains(repo: &Path, args: &[&str], needle: &str) {
    let out = run_rusty_output(repo, args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "rusty {:?} unexpectedly succeeded:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        stderr
    );
    assert!(
        stderr.to_lowercase().contains(&needle.to_lowercase()),
        "expected {needle:?} in stderr:\n{stderr}"
    );
}

fn write_file(repo: &Path, rel: &str, content: &str) {
    let path = repo.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut file = fs::File::create(path).unwrap();
    file.write_all(content.as_bytes()).unwrap();
}

fn init_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    assert_ok(dir.path(), &["init"]);
    dir
}

#[test]
fn add_skips_ignored_untracked_files() {
    let repo = init_repo();
    write_file(repo.path(), ".rustyignore", "target/\n*.log\n");
    write_file(repo.path(), "src/lib.rs", "pub fn lib() {}\n");
    write_file(repo.path(), "target/debug/app", "binary\n");
    write_file(repo.path(), "app.log", "log\n");
    write_file(repo.path(), "nested/server.log", "log\n");

    assert_ok(repo.path(), &["add", "."]);
    let status = assert_ok(repo.path(), &["status"]);

    assert!(status.contains("src/lib.rs"), "status:\n{status}");
    assert!(status.contains(".rustyignore"), "status:\n{status}");
    assert!(!status.contains("target/debug/app"), "status:\n{status}");
    assert!(!status.contains("app.log"), "status:\n{status}");
    assert!(!status.contains("server.log"), "status:\n{status}");
}

#[test]
fn explicit_ignored_path_requires_force() {
    let repo = init_repo();
    write_file(repo.path(), ".rustyignore", "*.log\n");
    write_file(repo.path(), "app.log", "log\n");

    assert_err_contains(repo.path(), &["add", "app.log"], "ignored");
    assert_ok(repo.path(), &["add", "-f", "app.log"]);

    let status = assert_ok(repo.path(), &["status"]);
    assert!(status.contains("app.log"), "status:\n{status}");
}

#[test]
fn check_ignore_reports_nested_rules() {
    let repo = init_repo();
    write_file(repo.path(), ".rustyignore", "*.log\n");
    write_file(repo.path(), "src/.rustyignore", "!keep.log\n");
    write_file(repo.path(), "src/keep.log", "");
    write_file(repo.path(), "src/other.log", "");
    write_file(repo.path(), "other.log", "");

    let out = run_rusty_output(repo.path(), &["check-ignore", "src/keep.log"]);
    assert_eq!(out.status.code(), Some(1), "keep.log should not be ignored");

    let out = run_rusty_output(repo.path(), &["check-ignore", "-v", "src/other.log"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(".rustyignore"), "stdout:\n{stdout}");
    assert!(stdout.contains("*.log"), "stdout:\n{stdout}");

    assert_ok(repo.path(), &["check-ignore", "other.log"]);
    assert_ok(repo.path(), &["check-ignore", "missing.log"]);
}

#[test]
fn tracked_ignored_file_remains_tracked() {
    let repo = init_repo();
    write_file(repo.path(), "tracked.log", "before\n");
    assert_ok(repo.path(), &["add", "tracked.log"]);
    assert_ok(repo.path(), &["commit", "-m", "initial"]);

    write_file(repo.path(), ".rustyignore", "*.log\n");
    assert_ok(repo.path(), &["add", ".rustyignore"]);
    write_file(repo.path(), "tracked.log", "after\n");

    let status = assert_ok(repo.path(), &["status"]);
    assert!(
        status.contains("M  tracked.log (unstaged modification)"),
        "status:\n{status}"
    );
    assert!(
        !status.contains("Tracked files matching ignore rules"),
        "status:\n{status}"
    );
    assert!(
        assert_ok(repo.path(), &["status", "--ignored"])
            .contains("Tracked files matching ignore rules")
    );

    // `add .` must still stage a modified tracked file even though it now
    // matches an ignore rule (directory discovery prunes ignored dirs, so the
    // index is what keeps tracked paths in scope).
    assert_ok(repo.path(), &["add", "."]);
    let status = assert_ok(repo.path(), &["status"]);
    assert!(
        status.contains("M  tracked.log (staged modification)"),
        "status:\n{status}"
    );
}

#[test]
fn status_ignored_lists_ignored_paths() {
    let repo = init_repo();
    write_file(repo.path(), ".rustyignore", "target/\n");
    write_file(repo.path(), "target/debug/app", "binary\n");
    write_file(repo.path(), "src/lib.rs", "");

    let normal = assert_ok(repo.path(), &["status"]);
    assert!(!normal.contains("target/debug/app"), "status:\n{normal}");

    let ignored = assert_ok(repo.path(), &["status", "--ignored"]);
    assert!(ignored.contains("Ignored files:"), "status:\n{ignored}");
    assert!(ignored.contains("target/debug/app"), "status:\n{ignored}");
}

#[test]
fn force_never_adds_internal_paths() {
    let repo = init_repo();
    assert_err_contains(repo.path(), &["add", "-f", ".rusty"], "internal");
    assert_err_contains(repo.path(), &["add", "-f", ".rusty/index"], "internal");
}

#[test]
fn init_creates_private_exclude_file() {
    let repo = init_repo();
    let exclude = repo.path().join(".rusty/info/exclude");
    assert!(exclude.is_file(), "{} should exist", exclude.display());

    write_file(repo.path(), ".rusty/info/exclude", "local-only.txt\n");
    write_file(repo.path(), "local-only.txt", "");
    assert_ok(repo.path(), &["check-ignore", "local-only.txt"]);
}

#[test]
fn init_creates_starter_rustyignore() {
    let repo = init_repo();
    let path = repo.path().join(".rustyignore");
    let content = fs::read_to_string(&path).unwrap();

    assert!(content.contains(".rusty/"), "content:\n{content}");
    assert!(content.contains(".git/"), "content:\n{content}");
    assert!(content.contains(".kg/"), "content:\n{content}");

    write_file(repo.path(), ".kg/store.bin", "");
    assert_ok(repo.path(), &["check-ignore", ".kg/store.bin"]);
}

#[test]
fn init_does_not_overwrite_existing_rustyignore() {
    let dir = TempDir::new().unwrap();
    write_file(dir.path(), ".rustyignore", "custom.log\n");

    assert_ok(dir.path(), &["init"]);

    let content = fs::read_to_string(dir.path().join(".rustyignore")).unwrap();
    assert_eq!(content, "custom.log\n");
}

#[test]
fn rm_cached_recursive_untracks_without_deleting() {
    let repo = init_repo();
    write_file(repo.path(), ".rustyignore", "*.log\n");
    write_file(repo.path(), "app.log", "log\n");
    assert_ok(repo.path(), &["add", "-f", "app.log"]);

    assert_ok(repo.path(), &["rm", "--cached", "--recursive", "app.log"]);
    assert!(
        repo.path().join("app.log").exists(),
        "working file was deleted"
    );

    let status = assert_ok(repo.path(), &["status"]);
    assert!(!status.contains("app.log"), "status:\n{status}");
}
