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
    String::from_utf8(out.stdout).unwrap()
}

fn tip(repo: &Repo, name: &str) -> String {
    String::from_utf8(repo.read(&format!(".rusty/refs/heads/{name}")))
        .unwrap()
        .trim()
        .into()
}

fn snapshot(repo: &Repo) -> [Vec<u8>; 4] {
    [".rusty/HEAD", ".rusty/index", "file", "keep"].map(|p| repo.read(p))
}

#[test]
fn show_current_and_rename_before_the_first_commit() {
    let repo = Repo::new();
    assert_eq!(output(&repo, &["branch", "--show-current"]), "main\n");
    repo.stage("first", "draft");
    repo.run(&["branch", "-m", "team/main"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "team/main\n");
    repo.run(&["commit", "-m", "first"]);
    assert_eq!(output(&repo, &["show", "team/main:first"]), "draft");
    assert!(!repo.root.join(".rusty/refs/heads/main").exists());
}

#[test]
fn creating_a_ref_must_not_move_unborn_head_behind_the_index() {
    let repo = Repo::new();
    repo.base();
    repo.put(".rusty/HEAD", "ref: refs/heads/unborn\n");
    let before = snapshot(&repo);
    repo.refuse(&["branch", "unborn", "topic"], "current branch");
    assert_eq!(snapshot(&repo), before);
    assert!(!repo.root.join(".rusty/refs/heads/unborn").exists());
}

#[test]
fn create_at_a_revision_without_touching_local_changes() {
    let repo = Repo::new();
    repo.base();
    let base = tip(&repo, "main");
    repo.stage("file", "next");
    repo.run(&["commit", "-m", "next"]);
    repo.stage("keep", "staged");
    repo.put("keep", "working");
    let before = snapshot(&repo);
    repo.run(&["branch", "team/base", "HEAD~1"]);
    assert_eq!(tip(&repo, "team/base"), base);
    repo.refuse(&["branch", "bad", "HEAD~9"], "no parents");
    assert!(!repo.root.join(".rusty/refs/heads/bad").exists());
    assert_eq!(snapshot(&repo), before);
    assert!(output(&repo, &["reflog"]).contains(&format!("branch refs/heads/team/base: {base}")));
}

#[test]
fn rename_current_and_other_branches_preserves_edits_and_records_refs() {
    let repo = Repo::new();
    repo.base();
    let head = tip(&repo, "main");
    repo.stage("file", "staged");
    repo.put("file", "working");
    let before = snapshot(&repo);
    repo.run(&["branch", "-m", "topic", "team/topic"]);
    assert_eq!(snapshot(&repo), before);
    repo.run(&["branch", "--move", "main", "team/trunk"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "team/trunk\n");
    assert_eq!(tip(&repo, "team/trunk"), head);
    assert_eq!(&snapshot(&repo)[1..], &before[1..]);
    assert!(!repo.root.join(".rusty/refs/heads/main").exists());
    let log = output(&repo, &["reflog"]);
    assert!(log.contains("branch rename refs/heads/main: (deleted)"));
    assert!(log.contains(&format!("branch rename refs/heads/team/trunk: {head}")));
    repo.run(&["commit", "-m", "after rename"]);
    assert_eq!(output(&repo, &["show", "team/trunk:file"]), "staged");
    assert_eq!(repo.read("file"), b"working");
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn deletion_requires_merge_and_never_deletes_the_current_branch() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["switch", "topic"]);
    repo.stage("file", "unmerged");
    repo.run(&["commit", "-m", "topic"]);
    repo.run(&["switch", "main"]);
    let before = snapshot(&repo);
    let log = output(&repo, &["reflog"]);
    repo.refuse(&["branch", "-d", "topic"], "not fully merged");
    repo.refuse(&["branch", "-D", "main"], "current branch");
    repo.refuse(&["branch", "-m", "topic", "main"], "already exists");
    assert_eq!(output(&repo, &["reflog"]), log);
    assert_eq!(output(&repo, &["show", "topic:file"]), "unmerged");
    repo.run(&["branch", "-D", "topic"]);
    assert!(!repo.root.join(".rusty/refs/heads/topic").exists());
    assert_eq!(snapshot(&repo), before);
    assert!(output(&repo, &["reflog"]).contains("branch delete refs/heads/topic: (deleted)"));
}

#[test]
fn safe_delete_follows_both_parents_and_releases_nested_names() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["switch", "topic"]);
    repo.stage("file", "feature");
    repo.run(&["commit", "-m", "feature"]);
    repo.run(&["switch", "main"]);
    repo.stage("keep", "other");
    repo.run(&["commit", "-m", "main"]);
    repo.run(&["merge", "topic"]);
    repo.refuse(&["branch", "-D", "topic"], "Merge in progress");
    repo.refuse(&["checkout", "-b", "early"], "Merge in progress");
    repo.run(&["commit", "-m", "merge topic"]);
    repo.run(&["branch", "-m", "topic", "team/topic"]);
    repo.run(&["branch", "--delete", "team/topic"]);
    repo.run(&["branch", "team"]);
    assert_eq!(output(&repo, &["show", "team:file"]), "feature");
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn checkout_b_at_head_keeps_staged_and_unstaged_changes_separate() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "staged");
    repo.put("file", "working");
    let before = snapshot(&repo);
    repo.run(&["checkout", "-b", "new/topic"]);
    assert_eq!(tip(&repo, "new/topic"), tip(&repo, "main"));
    assert_eq!(&snapshot(&repo)[1..], &before[1..]);
    repo.refuse(&["checkout", "-b", "main"], "already exists");
    repo.run(&["commit", "-m", "staged only"]);
    assert_eq!(output(&repo, &["show", "new/topic:file"]), "staged");
    assert_eq!(output(&repo, &["show", "main:file"]), "base");
    assert_eq!(repo.read("file"), b"working");
}

#[test]
fn create_and_switch_at_another_revision_is_all_or_nothing() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "second");
    repo.stage("extra", "tracked");
    repo.run(&["commit", "-m", "next"]);
    repo.put("file", "dirty");
    let before = snapshot(&repo);
    repo.refuse(&["checkout", "-b", "old", "HEAD^"], "local changes");
    assert_eq!(snapshot(&repo), before);
    assert!(!repo.root.join(".rusty/refs/heads/old").exists());
    repo.run(&["restore", "file"]);
    repo.run(&["checkout", "-b", "old", "HEAD^"]);
    assert_eq!(repo.read("file"), b"base");
    assert!(!repo.root.join("extra").exists());
    repo.put("extra", "private");
    repo.refuse(&["switch", "-c", "copy", "main"], "untracked");
    assert!(!repo.root.join(".rusty/refs/heads/copy").exists());
    assert_eq!(repo.read("extra"), b"private");
    fs::remove_file(repo.root.join("extra")).unwrap();
    repo.run(&["switch", "-c", "copy", "main"]);
    assert_eq!(repo.read("file"), b"second");
    assert_eq!(tip(&repo, "copy"), tip(&repo, "main"));
}

#[test]
fn checkout_revisions_detaches_and_switch_returns_to_a_branch() {
    let repo = Repo::new();
    repo.base();
    let base = tip(&repo, "main");
    repo.stage("file", "second");
    repo.run(&["commit", "-m", "second"]);
    let main = tip(&repo, "main");
    repo.run(&["checkout", &base[..12]]);
    assert_eq!(
        String::from_utf8(repo.read(".rusty/HEAD")).unwrap().trim(),
        base
    );
    assert_eq!(output(&repo, &["branch", "--show-current"]), "");
    assert_eq!(repo.read("file"), b"base");
    repo.refuse(&["commit", "-m", "detached"], "detached");
    assert!(!repo.command(&["switch", &main]).status.success());
    repo.run(&["checkout", "--detach", "main"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "");
    assert_eq!(repo.read("file"), b"second");
    repo.run(&["checkout", "HEAD^"]);
    assert_eq!(repo.read("file"), b"base");
    repo.run(&["switch", "main"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "main\n");
    assert_eq!(tip(&repo, "main"), main);
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn branch_beats_tag_and_explicit_detach_never_creates_a_tracking_ref() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "next");
    repo.run(&["commit", "-m", "next"]);
    repo.run(&["tag", "topic"]);
    repo.put(".rusty/refs/remotes/origin/remote", tip(&repo, "main"));
    let checkout = repo.command(&["checkout", "topic"]);
    assert!(checkout.status.success());
    assert!(String::from_utf8_lossy(&checkout.stderr).contains("ambiguous revision 'topic'"));
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(output(&repo, &["branch", "--show-current"]), "topic\n");
    repo.run(&["switch", "--detach", "origin/remote"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "");
    assert_eq!(repo.read("file"), b"next");
    assert!(!repo.root.join(".rusty/refs/heads/remote").exists());
    repo.refuse(&["branch", "-m", "renamed"], "detached");
    repo.run(&["checkout", "-b", "saved"]);
    assert_eq!(tip(&repo, "saved"), tip(&repo, "main"));
    repo.run(&["tag", "remote", "topic"]);
    let tracking = repo.command(&["checkout", "remote"]);
    assert!(tracking.status.success());
    assert!(String::from_utf8_lossy(&tracking.stderr).contains("using refs/remotes/origin/remote"));
    assert_eq!(tip(&repo, "remote"), tip(&repo, "main"));
    assert_eq!(output(&repo, &["branch", "--show-current"]), "remote\n");
}

#[test]
fn ambiguous_revisions_warn_once_and_leave_stdout_machine_readable() {
    let repo = Repo::new();
    repo.base();
    let base = tip(&repo, "main");
    repo.run(&["tag", "main"]);
    repo.stage("file", "next");
    repo.run(&["commit", "-m", "next"]);
    let current = tip(&repo, "main");
    let result = repo.command(&["rev-parse", "main", "main~1", "main"]);
    assert!(result.status.success());
    assert_eq!(
        result.stdout,
        format!("{current}\n{base}\n{current}\n").as_bytes()
    );
    let warning = String::from_utf8(result.stderr).unwrap();
    assert_eq!(warning.matches("ambiguous revision").count(), 1);
    assert!(warning.contains("using refs/heads/main") && warning.contains("refs/tags/main"));
    let exact = repo.command(&["rev-parse", "refs/tags/main", "refs/heads/main", "topic"]);
    assert!(exact.status.success() && exact.stderr.is_empty());
    assert_eq!(
        exact.stdout,
        format!("{base}\n{current}\n{base}\n").as_bytes()
    );
    repo.put(".rusty/refs/remotes/origin/main", &current);
    repo.run(&["tag", "origin/main", &base]);
    let remote = repo.command(&["rev-parse", "origin/main"]);
    assert!(remote.status.success());
    assert_eq!(remote.stdout, format!("{current}\n").as_bytes());
    assert!(String::from_utf8_lossy(&remote.stderr).contains("using refs/remotes/origin/main"));

    let prefix = &base[..7];
    repo.run(&["branch", prefix, "main"]);
    let short = repo.command(&["rev-parse", "--short", &base]);
    assert!(short.status.success() && short.stderr.is_empty());
    assert!(String::from_utf8(short.stdout).unwrap().trim().len() > 7);
    let collision = repo.command(&["rev-parse", prefix]);
    assert!(collision.status.success());
    assert_eq!(collision.stdout, format!("{current}\n").as_bytes());
    assert!(
        String::from_utf8_lossy(&collision.stderr)
            .contains(&format!("also matches commit {prefix}"))
    );
}

#[test]
fn invalid_branch_names_are_rejected_consistently_without_publishing_refs() {
    let repo = Repo::new();
    repo.base();
    let before = fs::read_dir(repo.root.join(".rusty/refs/heads"))
        .unwrap()
        .count();
    for bad in [
        "foo bar",
        "bad..name",
        "a~1",
        "a^1",
        "a.lock",
        ".hidden",
        "trailing.",
        "-dash",
        "@",
        "HEAD",
        "refs/heads/dup",
        "a//b",
    ] {
        for args in [
            vec!["branch", bad],
            vec!["branch", "-m", "topic", bad],
            vec!["switch", "-c", bad],
            vec!["checkout", "-b", bad],
            vec!["switch", "--orphan", bad],
        ] {
            let out = repo.command(&args);
            assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
        }
    }
    let after = fs::read_dir(repo.root.join(".rusty/refs/heads"))
        .unwrap()
        .count();
    assert_eq!(before, after);
    assert!(repo.root.join(".rusty/refs/heads/topic").is_file());
}

#[test]
fn overwrite_refusals_name_the_invoking_command_and_preserve_local_state() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["switch", "topic"]);
    repo.stage("file", "topic");
    repo.stage("dir/new", "incoming");
    repo.run(&["commit", "-m", "topic"]);
    repo.run(&["switch", "main"]);
    repo.stage("file", "local");
    let staged = snapshot(&repo);
    repo.refuse(&["switch", "topic"], "Cannot switch: staged changes");
    repo.refuse(
        &["switch", "--orphan", "empty"],
        "Cannot switch: staged changes",
    );
    repo.refuse(&["checkout", "topic"], "Cannot checkout: staged changes");
    assert_eq!(snapshot(&repo), staged);
    repo.stage("file", "base");
    let before = snapshot(&repo);
    repo.put("dir", "blocking");
    repo.refuse(&["switch", "topic"], "Cannot switch: untracked file 'dir'");
    assert_eq!(repo.read("dir"), b"blocking");
    fs::remove_file(repo.root.join("dir")).unwrap();
    repo.put("dir/new", "mine");
    repo.refuse(
        &["switch", "topic"],
        "Cannot switch: untracked path 'dir/new'",
    );
    assert_eq!(repo.read("dir/new"), b"mine");
    assert_eq!(snapshot(&repo), before);
}

#[cfg(unix)]
#[test]
fn checkout_selected_paths_restores_executability_and_refuses_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let repo = Repo::new();
    repo.base();
    let file = repo.root.join("file");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    repo.run(&["add", "file"]);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    repo.run(&["checkout", "--", "file"]);
    assert_ne!(file.metadata().unwrap().permissions().mode() & 0o100, 0);
    repo.run(&["checkout", "HEAD", "--", "file"]);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o100, 0);
    assert!(!output(&repo, &["diff", "--cached"]).is_empty());
    symlink("file", repo.root.join("alias")).unwrap();
    symlink("main", repo.root.join(".rusty/refs/heads/alias")).unwrap();
    let before = snapshot(&repo);
    repo.refuse(&["checkout", "--", "alias"], "symlink");
    repo.refuse(&["branch", "-D", "alias"], "symlink");
    repo.refuse(&["branch", "-m", "alias", "foo"], "symlink");
    assert_eq!(snapshot(&repo), before);
    assert!(repo.root.join(".rusty/refs/heads/alias").is_symlink());
}

#[test]
fn checkout_paths_uses_index_or_overlays_a_revision_without_moving_head() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "staged");
    repo.put("file", "working");
    repo.put("keep", "unrelated");
    let before = snapshot(&repo);
    repo.run(&["checkout", "--", "file"]);
    assert_eq!(repo.read("file"), b"staged");
    assert_eq!(repo.read(".rusty/index"), before[1]);
    repo.stage("new", "not in base");
    let staged = repo.read(".rusty/index");
    repo.run(&["checkout", "topic", "--", "file"]);
    assert_eq!(repo.read(".rusty/index"), staged);
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read("keep"), b"unrelated");
    assert_eq!(repo.read(".rusty/HEAD"), before[0]);
    repo.refuse(&["checkout", "HEAD", "--", "new"], "Path not tracked");
    repo.run(&["checkout", "HEAD", "--", "."]);
    repo.run(&["commit", "-m", "extra"]);
    assert_eq!(output(&repo, &["show", "HEAD:new"]), "not in base");
    assert_eq!(output(&repo, &["show", "HEAD:file"]), "staged");
}

#[test]
fn full_ref_names_cannot_shadow_local_branches() {
    let repo = Repo::new();
    repo.base();
    let before = snapshot(&repo);
    let log = output(&repo, &["reflog"]);
    for args in [
        &["branch", "refs/demo"][..],
        &["branch", "-m", "topic", "refs/heads/main"],
        &["checkout", "-b", "refs/heads/main"],
        &["switch", "-c", "refs/heads/main"],
    ] {
        repo.refuse(args, "refs/");
    }
    assert_eq!(snapshot(&repo), before);
    assert_eq!(output(&repo, &["reflog"]), log);
    repo.run(&["switch", "refs/heads/topic"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "topic\n");
    repo.run(&["checkout", "refs/heads/main"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "main\n");
}

#[test]
fn empty_checkout_selection_never_changes_head() {
    let repo = Repo::new();
    repo.base();
    let before = snapshot(&repo);
    let log = output(&repo, &["reflog"]);
    for args in [
        &["checkout", "topic", "--"][..],
        &["checkout", "-b", "new", "--"],
        &["checkout", "--detach", "--"],
    ] {
        assert!(!repo.command(args).status.success(), "{args:?}");
    }
    assert_eq!(snapshot(&repo), before);
    assert_eq!(output(&repo, &["reflog"]), log);
    assert!(!repo.root.join(".rusty/refs/heads/new").exists());
    repo.put("--", "saved");
    repo.run(&["add", "--", "--"]);
    repo.put("--", "edited");
    repo.run(&["checkout", "--", "--"]);
    assert_eq!(repo.read("--"), b"saved");
}

#[test]
fn path_checkout_refuses_untracked_collisions_and_invalid_batches() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["switch", "topic"]);
    repo.stage("file", "other");
    repo.stage("extra", "other");
    repo.run(&["commit", "-m", "other"]);
    repo.run(&["switch", "main"]);
    repo.put("extra", "private");
    repo.put("file", "local");
    let before = snapshot(&repo);
    repo.refuse(
        &["checkout", "topic", "--", "file", "extra"],
        "Cannot checkout: untracked path 'extra' would be overwritten",
    );
    repo.refuse(
        &["restore", "--source", "topic", "--", "file", "extra"],
        "Cannot restore: untracked path 'extra' would be overwritten",
    );
    repo.refuse(&["checkout", "--", "file", "missing"], "Path not tracked");
    assert!(!repo.command(&["checkout", "--", ""]).status.success());
    assert_eq!(snapshot(&repo), before);
    assert_eq!(repo.read("extra"), b"private");
    assert_eq!(repo.read("file"), b"local");
}

#[test]
fn invalid_operations_cannot_publish_refs_or_change_head() {
    let repo = Repo::new();
    repo.base();
    let before = snapshot(&repo);
    let log = output(&repo, &["reflog"]);
    for args in [
        &["branch", "--show-current", "other"][..],
        &["branch", "-m", "topic", "bad..name"],
        &["branch", "-d", "-m", "topic"],
        &["branch", "-D", "../../HEAD"],
        &["checkout", "-b", "bad..name"],
        &["checkout", "-b", "new", "--", "file"],
        &["checkout", "--detach", "--", "file"],
        &["checkout", "-b", "new", "missing"],
    ] {
        assert!(!repo.command(args).status.success(), "{args:?}");
    }
    assert_eq!(snapshot(&repo), before);
    assert_eq!(output(&repo, &["reflog"]), log);
    assert_eq!(tip(&repo, "topic"), tip(&repo, "main"));
    assert!(!repo.root.join(".rusty/refs/heads/new").exists());
}
