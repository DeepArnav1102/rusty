#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;

fn log(repo: &Repo, args: &[&str]) -> String {
    let out = repo.command(&[&["log"][..], args].concat());
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn commit(repo: &Repo, message: &str) {
    repo.stage("file", message);
    repo.run(&["commit", "-m", message]);
}

#[test]
fn explicit_limits_and_subjects_preserve_the_plain_log_default() {
    let repo = Repo::new();
    assert_eq!(log(&repo, &["--oneline"]), "");
    repo.base();
    for i in 1..=6 {
        commit(&repo, &format!("change {i}\nbody"));
    }
    assert_eq!(log(&repo, &[]).matches("commit ").count(), 5);
    assert_eq!(log(&repo, &["--oneline"]).lines().count(), 7);
    let short = log(&repo, &["-n2", "--oneline"]);
    assert_eq!(short.lines().count(), 2);
    assert!(short.lines().next().unwrap().ends_with(" change 6"));
    assert!(short.ends_with(" change 5\n"));
    assert_eq!(log(&repo, &["--max-count", "0"]), "");
    assert_eq!(log(&repo, &["-n", "1"]).matches("commit ").count(), 1);
}

#[test]
fn author_filter_applies_before_limit() {
    let repo = Repo::new();
    for name in ["Alice", "Bob", "Alice again", "Carol"] {
        repo.stage("file", name);
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_rusty"))
            .current_dir(&repo.root)
            .env("HOME", &repo.home)
            .env("RUSTY_AUTHOR", name)
            .args(["--no-graph", "commit", "-m", name])
            .output()
            .unwrap();
        assert!(result.status.success());
    }
    let result = log(&repo, &["--author", "ALIce", "-n1", "--oneline"]);
    assert_eq!(result.lines().count(), 1);
    assert!(result.ends_with(" Alice again\n"));
    assert_eq!(log(&repo, &["--author", "absent"]), "");
}

#[test]
fn ranges_and_graph_follow_both_merge_parents() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["switch", "topic"]);
    commit(&repo, "side");
    repo.run(&["switch", "main"]);
    repo.stage("keep", "other");
    repo.run(&["commit", "-m", "trunk"]);
    repo.run(&["merge", "topic"]);
    repo.run(&["commit", "-m", "joined"]);
    let range = log(&repo, &["--oneline", "topic..main"]);
    assert_eq!(range.lines().count(), 2);
    assert!(range.contains("joined") && range.contains("trunk"));
    assert_eq!(log(&repo, &["--oneline", "topic.."]), range);
    assert_eq!(log(&repo, &["--oneline", "main..topic"]), "");
    assert_eq!(
        log(&repo, &["--oneline", "HEAD^2"]),
        log(&repo, &["--oneline", "topic"])
    );
    let graph = log(&repo, &["--graph", "--oneline"]);
    assert_eq!(graph.lines().count(), 4);
    let first = graph.lines().next().unwrap();
    let head = log(&repo, &["--oneline", "-n1"]);
    assert!(first.starts_with(&format!(
        "* {} -> ",
        head.split_whitespace().next().unwrap()
    )));
    for parent in ["HEAD^1", "HEAD^2"] {
        let line = log(&repo, &["--oneline", "-n1", parent]);
        assert!(first.contains(line.split_whitespace().next().unwrap()));
    }
}

#[test]
fn all_keeps_detached_head_and_rejects_invalid_refs_before_output() {
    let repo = Repo::new();
    repo.base();
    commit(&repo, "detached tip");
    repo.run(&["checkout", "--detach"]);
    repo.run(&["branch", "-D", "main"]);
    let text = log(&repo, &["--all", "--oneline"]);
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("detached tip"));
    repo.put(".rusty/refs/tags/broken", "invalid");
    let result = repo.command(&["log", "--all", "--oneline"]);
    assert!(!result.status.success() && result.stdout.is_empty());
}

#[test]
fn all_includes_nested_branches_tags_and_remote_tips_once() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["checkout", "-b", "team/work"]);
    commit(&repo, "nested");
    repo.run(&["switch", "main"]);
    commit(&repo, "tagged");
    repo.run(&["tag", "v1"]);
    commit(&repo, "remote");
    repo.put(
        ".rusty/refs/remotes/origin/team/other",
        repo.read(".rusty/refs/heads/main"),
    );
    repo.run(&["switch", "topic"]);
    repo.run(&["branch", "-D", "main"]);
    let text = log(&repo, &["--all", "--oneline"]);
    assert_eq!(text.lines().count(), 4);
    for message in ["nested", "tagged", "remote", "base"] {
        assert_eq!(text.matches(message).count(), 1);
    }
    std::fs::remove_file(repo.root.join(".rusty/refs/remotes/origin/team/other")).unwrap();
    assert_eq!(log(&repo, &["--all", "--oneline"]).lines().count(), 3);
}

#[test]
fn grep_matches_message_bodies_before_limiting_path_history() {
    let repo = Repo::new();
    repo.base();
    repo.stage("src/a", "first");
    repo.run(&["commit", "-m", "subject\nFix Widget"]);
    repo.stage("src2/a", "other");
    repo.run(&["commit", "-m", "fix unrelated"]);
    repo.run(&["rm", "src/a"]);
    repo.run(&["commit", "-m", "removed"]);
    let result = log(&repo, &["--grep", "fix", "--oneline", "-n1", "--", "src"]);
    assert!(result.ends_with(" subject\n"));
    let paths = log(&repo, &["--oneline", "--", "src/a", "src"]);
    assert_eq!(paths.lines().count(), 2);
    assert!(paths.contains("removed"));
    assert!(log(&repo, &["--oneline", "--", "absent"]).is_empty());
    repo.refuse(&["log", "--", "../file"], "outside");
    repo.refuse(&["log", "HEAD", "--"], "path");
}

#[test]
fn bad_ranges_do_not_print_partial_history() {
    let repo = Repo::new();
    repo.base();
    repo.refuse(&["log", "--all", "main"], "cannot be used with");
    for rev in ["missing..HEAD", "HEAD...topic", "main..topic..main", ".."] {
        let result = repo.command(&["log", "--oneline", rev]);
        assert!(!result.status.success() && result.stdout.is_empty());
    }
}

#[test]
fn date_filters_and_json_include_commit_metadata() {
    let repo = Repo::new();
    repo.base();
    commit(&repo, "older change");
    commit(&repo, "newest change\nwith body");

    let json: serde_json::Value = serde_json::from_str(&log(&repo, &["--json"])).unwrap();
    let entries = json.as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["subject"], "newest change");
    assert_eq!(entries[0]["message"], "newest change\nwith body");
    assert_eq!(entries[0]["hash"].as_str().unwrap().len(), 64);
    assert_eq!(entries[0]["short_hash"].as_str().unwrap().len(), 12);
    assert_eq!(entries[0]["parents"].as_array().unwrap().len(), 1);
    assert!(entries[0]["timestamp"].as_u64().is_some());
    assert_eq!(entries[1]["subject"], "older change");

    let limited: serde_json::Value = serde_json::from_str(&log(&repo, &["--json", "-n1"])).unwrap();
    assert_eq!(limited.as_array().unwrap().len(), 1);
    assert_eq!(limited[0]["subject"], "newest change");

    assert_eq!(
        log(&repo, &["--since", "1 hour ago", "--oneline"])
            .lines()
            .count(),
        3
    );
    assert_eq!(
        log(&repo, &["--until", "1 hour ago", "--oneline"])
            .lines()
            .count(),
        0
    );
    assert_eq!(
        log(&repo, &["--since", "2099-01-01T00:00:00Z", "--oneline"])
            .lines()
            .count(),
        0
    );
    assert_eq!(
        log(&repo, &["--until", "4102444800", "--oneline"])
            .lines()
            .count(),
        3
    );
    assert_eq!(
        log(
            &repo,
            &["--since", "2000-01-01T00:00:00+02:00", "--oneline"]
        )
        .lines()
        .count(),
        3
    );
    assert_eq!(
        log(&repo, &["--until", "2000-01-01", "--oneline"])
            .lines()
            .count(),
        0
    );

    for args in [
        &["--since", "not-a-date", "--oneline"][..],
        &["--until", "2026-02-31", "--oneline"][..],
        &[
            "--since",
            "2 days ago",
            "--until",
            "3 days ago",
            "--oneline",
        ][..],
    ] {
        let result = repo.command(&[&["log"][..], args].concat());
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?} printed partial output");
    }
    repo.refuse(&["log", "--json", "--graph"], "cannot be used with");
}
