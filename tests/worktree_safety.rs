#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;

#[test]
fn repeated_clean_keeps_nested_ignore_rules_and_the_files_they_protect() {
    let repo = Repo::new();
    repo.put("pkg/sub/.rustyignore", "*.local\n");
    repo.put("pkg/.gitignore", "*.private\n");
    repo.put("pkg/sub/config.local", "local");
    repo.put("pkg/token.private", "private");
    repo.put("pkg/sub/.rustyignore.old", "unprotected");
    let preview = repo.command(&["clean", "-nd"]);
    assert!(preview.status.success());
    let output = String::from_utf8(preview.stdout).unwrap();
    assert!(output.contains("pkg/sub/.rustyignore.old"));
    assert!(
        !output
            .lines()
            .any(|s| s.ends_with(".rustyignore") || s.ends_with(".gitignore"))
    );
    repo.run(&["clean", "-fd"]);
    assert!(!repo.root.join("pkg/sub/.rustyignore.old").exists());
    repo.run(&["clean", "-fd"]);
    assert_eq!(repo.read("pkg/sub/.rustyignore"), b"*.local\n");
    assert_eq!(repo.read("pkg/.gitignore"), b"*.private\n");
    assert_eq!(repo.read("pkg/sub/config.local"), b"local");
    assert_eq!(repo.read("pkg/token.private"), b"private");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn chmod(repo: &Repo, name: &str, mode: u32) {
        fs::set_permissions(repo.root.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode(repo: &Repo, name: &str) -> u32 {
        fs::metadata(repo.root.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    fn checkout_recreates_executable_from_staged_mode_not_commit_time_mode() {
        let repo = Repo::new();
        repo.base();
        repo.put("bin/run", "#!/bin/sh\n");
        chmod(&repo, "bin/run", 0o755);
        repo.run(&["add", "bin"]);
        chmod(&repo, "bin/run", 0o644);
        repo.run(&["commit", "-m", "script"]);
        chmod(&repo, "bin/run", 0o755);
        repo.run(&["switch", "topic"]);
        assert!(!repo.root.join("bin/run").exists());
        repo.run(&["checkout", "main"]);
        assert_ne!(mode(&repo, "bin/run") & 0o100, 0);
        assert_eq!(repo.read("bin/run"), b"#!/bin/sh\n");
        repo.run(&["fsck"]);
    }

    #[test]
    fn switch_applies_mode_only_changes_in_both_directions() {
        let repo = Repo::new();
        repo.base();
        chmod(&repo, "file", 0o755);
        repo.run(&["add", "file"]);
        repo.run(&["commit", "-m", "chmod"]);
        repo.run(&["checkout", "topic"]);
        assert_eq!(mode(&repo, "file") & 0o111, 0);
        repo.run(&["switch", "main"]);
        assert_ne!(mode(&repo, "file") & 0o100, 0);
        assert_eq!(repo.read("file"), b"base");
    }

    #[test]
    fn checkout_protects_unstaged_and_staged_permission_changes() {
        let repo = Repo::new();
        repo.base();
        repo.run(&["switch", "topic"]);
        repo.stage("file", "other content");
        repo.run(&["commit", "-m", "change file across branches"]);
        repo.run(&["switch", "main"]);
        chmod(&repo, "file", 0o700);
        let status = String::from_utf8(repo.command(&["status"]).stdout).unwrap();
        assert!(status.contains("file (unstaged modification)"), "{status}");
        repo.refuse(&["switch", "topic"], "local changes");
        repo.run(&["add", "file"]);
        let status = String::from_utf8(repo.command(&["status"]).stdout).unwrap();
        assert!(status.contains("file (staged modification)"), "{status}");
        repo.refuse(&["checkout", "topic"], "staged changes");
        assert_eq!(mode(&repo, "file"), 0o700);
        assert_eq!(repo.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
    }

    #[test]
    fn stash_and_restore_keep_index_mode_separate_from_worktree() {
        let repo = Repo::new();
        repo.base();
        chmod(&repo, "file", 0o700);
        repo.run(&["add", "file"]);
        chmod(&repo, "file", 0o600);
        chmod(&repo, "keep", 0o700);
        repo.run(&["stash"]);
        assert_eq!(mode(&repo, "keep"), 0o600);
        repo.run(&["fsck"]);
        repo.run(&["stash", "pop"]);
        assert_eq!(mode(&repo, "keep"), 0o700);
        assert_eq!(mode(&repo, "file"), 0o600);
        repo.run(&["restore", "file"]);
        assert_eq!(mode(&repo, "file"), 0o700);
        repo.run(&["restore", "keep"]);
        assert_eq!(mode(&repo, "keep"), 0o600);
        repo.run(&["commit", "-m", "stashed mode"]);
        repo.run(&["checkout", "topic"]);
        assert_eq!(mode(&repo, "file"), 0o600);
    }

    #[test]
    fn reset_rebuilds_both_modes_before_switch() {
        let repo = Repo::new();
        repo.base();
        chmod(&repo, "file", 0o700);
        repo.run(&["add", "file"]);
        repo.run(&["commit", "-m", "executable"]);
        chmod(&repo, "file", 0o600);
        repo.run(&["add", "file"]);
        repo.run(&["reset", "--hard", "-y"]);
        assert_eq!(mode(&repo, "file"), 0o700);
        repo.run(&["switch", "topic"]);
        assert_eq!(mode(&repo, "file"), 0o600);
    }

    #[test]
    fn replay_combines_content_and_permission_edits() {
        for operation in ["merge", "rebase"] {
            let repo = Repo::new();
            repo.base();
            repo.run(&["switch", "topic"]);
            chmod(&repo, "file", 0o755);
            repo.run(&["add", "file"]);
            repo.run(&["commit", "-m", "executable"]);
            repo.run(&["switch", "main"]);
            repo.stage("file", "new text");
            repo.run(&["commit", "-m", "update text"]);
            repo.run(&[operation, "topic"]);
            if operation == "merge" {
                repo.run(&["commit", "-m", "merged"]);
            }
            assert_eq!(repo.read("file"), b"new text");
            assert_ne!(mode(&repo, "file") & 0o100, 0);
            repo.run(&["switch", "topic"]);
            repo.run(&["checkout", "main"]);
            assert_eq!(repo.read("file"), b"new text");
            assert_ne!(mode(&repo, "file") & 0o100, 0);
        }
    }
}
