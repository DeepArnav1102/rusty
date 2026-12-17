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
