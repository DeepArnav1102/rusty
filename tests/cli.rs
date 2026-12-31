use std::process::Command;

const RUSTY: &str = env!("CARGO_BIN_EXE_rusty");
const RTY: &str = env!("CARGO_BIN_EXE_rty");

#[test]
fn short_and_full_commands_share_repository_and_options() {
    let repo = tempfile::tempdir().unwrap();
    let run = |bin: &str, args: &[&str]| {
        let output = Command::new(bin)
            .current_dir(repo.path())
            .env("RUSTY_GLOBAL_IGNORE", "")
            .env("RUSTY_KG", "0")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{bin} {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };

    run(RTY, &["init"]);
    std::fs::write(repo.path().join(".rustyignore"), "*.log\n").unwrap();
    std::fs::write(repo.path().join("build.log"), "first\n").unwrap();
    run(RTY, &["add", "--f", "build.log"]);
    assert_eq!(run(RTY, &["status"]), run(RUSTY, &["status"]));
    run(RUSTY, &["commit", "--m", "First build"]);

    std::fs::write(repo.path().join("build.log"), "second\n").unwrap();
    run(RUSTY, &["add", "--force", "build.log"]);
    let staged = run(RTY, &["diff", "--c", "-j"]);
    assert_eq!(staged, run(RUSTY, &["diff", "--cached", "--json"]));
    let diff: serde_json::Value = serde_json::from_slice(&staged).unwrap();
    assert_eq!(diff["files"][0]["path"], "build.log");
    assert_eq!(diff["files"][0]["status"], "Modified");
}

#[path = "support/repo.rs"]
mod support;
use support::Repo;

fn output(repo: &Repo, args: &[&str]) -> Vec<u8> {
    let out = repo.command(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

#[test]
fn staging_and_restore_preserve_independent_edits() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "staged");
    repo.put("file", "unstaged");
    repo.run(&["switch", "-c", "feature"]);
    repo.run(&["mv", "file", "nested/new"]);
    assert_eq!(repo.read("nested/new"), b"unstaged");
    repo.run(&["restore", "nested/new"]);
    assert_eq!(repo.read("nested/new"), b"staged");
    repo.run(&["restore", "--staged", "."]);
    repo.run(&["restore", "file"]);
    assert_eq!(repo.read("file"), b"base");
    repo.put(".rustyignore", "*.tmp\n");
    repo.put("saved.tmp", "ignored");
    repo.run(&["clean", "-nd"]);
    assert!(repo.root.join("nested/new").exists());
    repo.run(&["clean", "-fd"]);
    assert!(!repo.root.join("nested/new").exists());
    assert_eq!(repo.read("saved.tmp"), b"ignored");
    assert_eq!(repo.read("file"), b"base");
}

#[test]
fn history_replay_tags_and_bisect_share_the_revision_resolver() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["tag", "v1"]);
    repo.run(&["switch", "topic"]);
    repo.stage("file", "next");
    repo.run(&["commit", "-m", "next"]);
    repo.run(&["switch", "main"]);
    repo.run(&["cherry-pick", "topic"]);
    assert_eq!(repo.read("file"), b"next");
    repo.run(&["revert", "HEAD"]);
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(output(&repo, &["show", "v1:file"]), b"base");
    let head = repo.read(".rusty/refs/heads/main");
    repo.run(&["bisect", "start", "HEAD", "v1"]);
    assert_eq!(repo.read("file"), b"next");
    repo.refuse(&["switch", "main"], "Bisect in progress");
    repo.run(&["bisect", "good"]);
    repo.run(&["bisect", "reset"]);
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(head, repo.read(".rusty/refs/heads/main"));
    assert_eq!(repo.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn config_search_and_reflog_use_repository_state() {
    let repo = Repo::new();
    repo.run(&["config", "user.name", "Ada"]);
    assert_eq!(output(&repo, &["config", "--get", "user.name"]), b"Ada\n");
    repo.stage("file", "first\nStaged\n");
    repo.put("file", "Working tree\n");
    assert_eq!(
        output(&repo, &["grep", "-in", "--cached", "staged"]),
        b"file:2:Staged\n"
    );
    assert_eq!(output(&repo, &["grep", "Working"]), b"file:Working tree\n");
    repo.run(&["commit", "-m", "initial"]);
    let show = String::from_utf8(output(&repo, &["show"])).unwrap();
    assert!(show.contains("initial") && show.contains("+Staged"));
    let log = String::from_utf8(output(&repo, &["reflog"])).unwrap();
    assert!(log.contains("commit refs/heads/main"));
    repo.run(&["config", "--unset", "user.name"]);
    repo.refuse(&["config", "user.name"], "Setting not found");
}

#[test]
fn conflicting_pick_preserves_branch_index_and_files() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "ours\n");
    repo.run(&["commit", "-m", "ours"]);
    repo.run(&["switch", "topic"]);
    repo.stage("file", "theirs\n");
    repo.run(&["commit", "-m", "theirs"]);
    let head = repo.read(".rusty/refs/heads/topic");
    let index = repo.read(".rusty/index");
    repo.refuse(&["cherry-pick", "main"], "Merge conflict");
    assert_eq!(repo.read(".rusty/refs/heads/topic"), head);
    assert_eq!(repo.read(".rusty/index"), index);
    assert_eq!(repo.read("file"), b"theirs\n");
}

#[test]
fn help_and_aliases_work_outside_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let run_help = |bin: &str, args: &[&str]| {
        let out = Command::new(bin)
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{bin} {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let rusty_help = run_help(RUSTY, &["--help"]);
    let rty_help = run_help(RTY, &["--help"]);
    assert_eq!(
        rusty_help.replace("Usage: rusty", "Usage: BIN"),
        rty_help.replace("Usage: rty", "Usage: BIN")
    );
    for cmd in [
        "init",
        "status",
        "add",
        "commit",
        "log",
        "diff",
        "show",
        "blame",
        "grep",
        "branch",
        "switch",
        "checkout",
        "merge",
        "rebase",
        "cherry-pick",
        "revert",
        "tag",
        "stash",
        "bisect",
        "reflog",
        "rev-parse",
        "reset",
        "recover",
        "fsck",
        "gc",
        "prune",
        "remote",
        "fetch",
        "push",
        "pull",
        "clone",
        "login",
        "logout",
        "whoami",
        "graph",
    ] {
        assert!(rusty_help.contains(cmd), "missing {cmd} in --help");
    }

    for sub in [
        &["remote", "--help"][..],
        &["bisect", "--help"],
        &["reflog", "--help"],
        &["stash", "--help"],
        &["recover", "--help"],
        &["graph", "--help"],
        &["remote", "rm", "--help"],
        &["rebase", "--help"],
        &["reset", "--help"],
    ] {
        let out = run_help(RUSTY, sub);
        assert!(out.contains("Usage:"), "{sub:?}: {out}");
    }
}
