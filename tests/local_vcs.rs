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

fn tracked(repo: &Repo) -> Vec<String> {
    let index: Value = serde_json::from_slice(&repo.read(".rusty/index")).unwrap();
    index["entries"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn cached_removal_accepts_missing_files_and_missing_parents() {
    let repo = Repo::new();
    repo.base();
    repo.stage("gone/nested", "tracked");
    repo.run(&["commit", "-m", "nested"]);
    fs::remove_dir_all(repo.root.join("gone")).unwrap();
    fs::remove_file(repo.root.join("file")).unwrap();
    repo.run(&["rm", "--cached", "./file"]);
    let missing = repo.root.join("gone/nested");
    repo.run(&["rm", "--cached", missing.to_str().unwrap()]);
    assert_eq!(tracked(&repo), ["keep"]);
    assert!(!repo.root.join("gone").exists());
    repo.run(&["commit", "-m", "remove missing files"]);
    repo.run(&["fsck"]);
}

#[test]
fn recursive_dot_untracks_everything_without_touching_disk() {
    let repo = Repo::new();
    repo.base();
    repo.stage("nested/script", "script");
    repo.put("keep", "local edits");
    repo.put("untracked", "draft");
    repo.run(&["rm", "-r", "--cached", "."]);
    assert!(tracked(&repo).is_empty());
    assert_eq!(repo.read("keep"), b"local edits");
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read("nested/script"), b"script");
    assert_eq!(repo.read("untracked"), b"draft");
}

#[test]
fn cached_removal_is_scoped_to_the_callers_directory() {
    let repo = Repo::new();
    repo.base();
    repo.stage("src/one", "one");
    repo.stage("src/deep/two", "two");
    repo.stage("src2/other", "other");
    fs::remove_dir_all(repo.root.join("src/deep")).unwrap();
    let run = |path: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_rusty"))
            .current_dir(repo.root.join("src"))
            .env("HOME", &repo.home)
            .env("RUSTY_KG", "0")
            .args(["rm", "-rc", path])
            .output()
            .unwrap()
    };
    let before = repo.read(".rusty/index");
    for path in ["", "../.rusty", "../..", "missing/..", "unknown"] {
        assert!(!run(path).status.success(), "accepted {path:?}");
        assert_eq!(repo.read(".rusty/index"), before);
    }
    let out = run(".");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(tracked(&repo), ["file", "keep", "src2/other"]);
    assert_eq!(repo.read("src/one"), b"one");
    assert!(run("../src2").status.success());
    assert_eq!(tracked(&repo), ["file", "keep"]);
    assert_eq!(repo.read("src2/other"), b"other");
}

#[test]
fn cached_deletion_resolves_only_the_selected_conflict() {
    let repo = Repo::new();
    repo.base();
    for branch in ["topic", "main"] {
        repo.run(&["switch", branch]);
        repo.stage("keep", branch);
        repo.stage("file", branch);
        repo.run(&["commit", "-m", branch]);
    }
    repo.refuse(&["merge", "topic"], "paused with conflicts");
    let markers = repo.read("file");
    repo.run(&["rm", "--cached", "file"]);
    let state: Value = serde_json::from_slice(&repo.read(".rusty/MERGE_STATE")).unwrap();
    assert_eq!(state["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(state["conflicts"][0]["path"], "keep");
    repo.stage("keep", "resolution");
    repo.run(&["commit", "-m", "resolve by deletion"]);
    assert_eq!(repo.read("file"), markers);
    repo.refuse(&["show", "HEAD:file"], "Path not in snapshot");
}

#[test]
fn branch_creation_uses_the_same_name_rules_as_switch() {
    let repo = Repo::new();
    repo.base();
    let before = output(&repo, &["reflog"]);
    for name in [
        "bad..name",
        "bad name",
        "a@{1}",
        "a/b.lock",
        ".private",
        "a/.b",
        "a.lock/b",
        "HEAD",
    ] {
        for args in [&["branch", name][..], &["switch", "-c", name]] {
            assert!(!repo.command(args).status.success(), "accepted {args:?}");
        }
        assert!(!repo.root.join(".rusty/refs/heads").join(name).exists());
    }
    assert_eq!(output(&repo, &["reflog"]), before);
    repo.put(
        ".rusty/refs/remotes/origin/bad..name",
        repo.read(".rusty/refs/heads/main"),
    );
    repo.refuse(&["checkout", "bad..name"], "Invalid ref");
    assert!(!repo.root.join(".rusty/refs/heads/bad..name").exists());
    assert_eq!(repo.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
}

#[test]
fn reflog_records_successful_nested_branch_creation_exactly_once() {
    let repo = Repo::new();
    repo.base();
    let head = String::from_utf8(repo.read(".rusty/refs/heads/main")).unwrap();
    repo.run(&["branch", "team/topic"]);
    repo.refuse(&["branch", "team/topic"], "already exists");
    let log = output(&repo, &["reflog"]);
    let expected = format!("branch refs/heads/team/topic: {}", head.trim());
    assert_eq!(log.lines().next(), Some(expected.as_str()));
    assert_eq!(log.matches("refs/heads/team/topic").count(), 1);
    assert_eq!(repo.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
    repo.run(&["fsck"]);
}

#[cfg(unix)]
#[test]
fn cached_removal_never_follows_an_alias_to_another_tracked_path() {
    let repo = Repo::new();
    repo.base();
    std::os::unix::fs::symlink("file", repo.root.join("alias")).unwrap();
    let before = repo.read(".rusty/index");
    for flag in ["--cached", "-rc"] {
        repo.refuse(&["rm", flag, "alias"], "symlink");
        assert_eq!(repo.read(".rusty/index"), before);
    }
}

#[cfg(unix)]
mod modes {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn set_mode(repo: &Repo, path: &str, mode: u32) {
        fs::set_permissions(repo.root.join(path), fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn worktree_diff_reports_mode_without_inventing_content_changes() {
        let repo = Repo::new();
        repo.base();
        set_mode(&repo, "file", 0o700);
        let patch = output(&repo, &["diff", "--", "file"]);
        assert!(
            patch.contains("old mode 100644\nnew mode 100755"),
            "{patch}"
        );
        assert!(!patch.contains("@@"));
        assert!(output(&repo, &["diff", "--cached"]).is_empty());
        assert_eq!(
            output(&repo, &["diff", "--numstat", "--", "file"]),
            "0\t0\tfile\n"
        );
        assert!(output(&repo, &["diff", "--stat"]).contains("100644 => 100755"));
        assert!(output(&repo, &["diff", "--format", "side-by-side"]).contains("new mode 100755"));
        set_mode(&repo, "file", 0o600);
        assert!(output(&repo, &["diff", "--", "file"]).is_empty());
    }

    #[test]
    fn binary_chmod_and_renames_retain_mode_and_operation() {
        let repo = Repo::new();
        repo.put("data", b"abc\0xyz");
        repo.run(&["add", "."]);
        repo.run(&["commit", "-m", "binary"]);
        set_mode(&repo, "data", 0o755);
        let patch = output(&repo, &["diff"]);
        assert!(patch.contains("new mode 100755"));
        assert!(!patch.contains("Binary files"));
        assert_eq!(output(&repo, &["diff", "--numstat"]), "0\t0\tdata\n");
        fs::rename(repo.root.join("data"), repo.root.join("renamed")).unwrap();
        repo.run(&["add", "."]);
        let json: Value = serde_json::from_str(&output(
            &repo,
            &["diff", "--cached", "-M", "--json", "--", "data"],
        ))
        .unwrap();
        let file = &json["files"][0];
        assert_eq!(file["status"]["Renamed"]["from"], "data");
        assert_eq!(file["path"], "renamed");
        assert_eq!(file["new_mode"], "100755");
        assert!(file["binary"].is_object());
    }

    #[test]
    fn whitespace_filter_does_not_hide_a_simultaneous_mode_change() {
        let repo = Repo::new();
        repo.base();
        repo.put("file", "   base");
        set_mode(&repo, "file", 0o755);
        let patch = output(&repo, &["diff", "--", "file"]);
        assert!(patch.contains("new mode 100755") && patch.contains("+   base"));
        let filtered = output(&repo, &["diff", "-w", "--", "file"]);
        assert!(filtered.contains("new mode 100755") && !filtered.contains("@@"));
    }

    #[test]
    fn cached_diff_uses_staged_mode_even_when_worktree_is_changed_back() {
        let repo = Repo::new();
        repo.base();
        set_mode(&repo, "file", 0o755);
        repo.run(&["add", "file"]);
        set_mode(&repo, "file", 0o644);
        let json: Value =
            serde_json::from_str(&output(&repo, &["diff", "--cached", "-w", "--json"])).unwrap();
        assert_eq!(json["changed_files"], 1);
        let file = &json["files"][0];
        assert_eq!(file["old_mode"], "100644");
        assert_eq!(file["new_mode"], "100755");
        assert_eq!(file["old_hash"], file["new_hash"]);
        assert_eq!(file["hunks"], serde_json::json!([]));
        assert!(
            output(&repo, &["diff", "index", "worktree"])
                .contains("old mode 100755\nnew mode 100644")
        );
        repo.run(&["commit", "-m", "executable"]);
        assert!(output(&repo, &["diff", "HEAD^", "HEAD"]).contains("new mode 100755"));
    }
}
