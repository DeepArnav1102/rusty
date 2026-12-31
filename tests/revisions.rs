#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;

fn output(repo: &Repo, args: &[&str]) -> String {
    let out = repo.command(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn parse(repo: &Repo, rev: &str) -> String {
    output(repo, &["rev-parse", rev])
}

#[test]
fn resolves_root_from_subdirectory_and_revisions_in_order() {
    let mut repo = Repo::new();
    let root = repo.root.canonicalize().unwrap();
    repo.put("sub/file", "draft");
    repo.root.push("sub");
    assert_eq!(parse(&repo, "--show-toplevel"), root.to_str().unwrap());
    assert!(!repo.command(&["rev-parse", "HEAD"]).status.success());
    repo.root.pop();
    repo.base();
    let base = parse(&repo, "HEAD");
    assert_eq!(base.as_bytes(), repo.read(".rusty/refs/heads/topic"));
    repo.stage("file", "second");
    repo.run(&["commit", "-m", "second"]);
    let head = parse(&repo, "main");
    assert_eq!(
        output(&repo, &["rev-parse", "HEAD", "HEAD^"]),
        format!("{head}\n{base}")
    );
    let short = output(&repo, &["rev-parse", "--short", "HEAD"]);
    assert!(short.len() >= 7 && short.len() < head.len() && head.starts_with(&short));
    assert_eq!(parse(&repo, &short), head);
    let bad = repo.command(&["rev-parse", "HEAD", "missing"]);
    assert!(!bad.status.success() && bad.stdout.is_empty());
    assert!(
        !repo
            .command(&["rev-parse", "--show-toplevel", "HEAD"])
            .status
            .success()
    );
}

#[test]
fn head_history_counts_switches_not_unrelated_refs_or_failed_commands() {
    let repo = Repo::new();
    repo.base();
    let base = parse(&repo, "HEAD");
    repo.stage("file", "second");
    repo.run(&["commit", "-m", "second"]);
    let second = parse(&repo, "HEAD");
    repo.run(&["branch", "other", "topic"]);
    repo.run(&["branch", "-d", "other"]);
    repo.refuse(&["checkout", "-b", "topic"], "already exists");
    assert_eq!(parse(&repo, "HEAD@{1}"), base);
    repo.run(&["checkout", "-b", "work", "topic"]);
    assert_eq!(parse(&repo, "HEAD@{0}"), base);
    assert_eq!(parse(&repo, "HEAD@{1}"), second);
    assert_eq!(parse(&repo, "HEAD@{2}"), base);
    assert_eq!(parse(&repo, "HEAD@{1}^"), base);
    assert_eq!(output(&repo, &["show", "HEAD@{1}:file"]), "second");
    repo.run(&["checkout", "HEAD@{1}"]);
    assert_eq!(output(&repo, &["branch", "--show-current"]), "");
    assert_eq!(parse(&repo, "HEAD@{1}"), base);
    assert_eq!(parse(&repo, "HEAD@{2}"), second);
    assert!(output(&repo, &["reflog"]).contains("HEAD@{2}"));
    for rev in ["HEAD@{4}", "HEAD@{-1}", "HEAD@{}", "HEAD@{1}x", "HEAD@{+1}"] {
        assert!(!repo.command(&["rev-parse", rev]).status.success(), "{rev}");
    }
}

#[test]
fn historical_targets_are_frozen_across_branch_updates_and_reset() {
    let repo = Repo::new();
    repo.base();
    let base = parse(&repo, "HEAD");
    repo.run(&["switch", "topic"]);
    repo.stage("file", "topic");
    repo.run(&["commit", "-m", "topic"]);
    let tip = parse(&repo, "HEAD");
    assert_eq!(parse(&repo, "HEAD@{1}"), base);
    assert_eq!(parse(&repo, "HEAD@{2}"), base);
    repo.run(&["reset", "--soft", "HEAD^", "--yes"]);
    assert_eq!(parse(&repo, "HEAD@{0}"), base);
    assert_eq!(parse(&repo, "HEAD@{1}"), tip);
    assert_eq!(parse(&repo, "HEAD@{2}"), base);
    repo.run(&["branch", "saved", "HEAD@{1}"]);
    assert_eq!(parse(&repo, "saved"), tip);
    assert_eq!(parse(&repo, "HEAD@{1}"), tip);
    repo.run(&["recover", "reset", "--yes"]);
    assert_eq!(parse(&repo, "HEAD@{0}"), tip);
    assert_eq!(parse(&repo, "HEAD@{1}"), base);
    assert_eq!(parse(&repo, "HEAD@{2}"), tip);
}

#[test]
fn legacy_symbolic_events_use_the_branch_value_at_that_time() {
    let repo = Repo::new();
    repo.base();
    let base = parse(&repo, "HEAD");
    repo.stage("file", "second");
    repo.run(&["commit", "-m", "second"]);
    let tip = parse(&repo, "HEAD");
    repo.run(&["reset", "--hard", "HEAD^", "--yes"]);
    repo.run(&["switch", "topic"]);
    repo.run(&["switch", "main"]);
    repo.stage("file", "third");
    repo.run(&["commit", "-m", "third"]);
    // Before Phase 2.5 a symbolic HEAD event only contained its ref name.
    let path = ".rusty/ledger/refs.jsonl";
    let legacy = String::from_utf8(repo.read(path))
        .unwrap()
        .lines()
        .map(|line| {
            let (time, text): (u128, String) = serde_json::from_str(line).unwrap();
            serde_json::to_string(&(time, text.split(" [").next().unwrap())).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    repo.put(path, format!("{legacy}\n"));
    assert_eq!(parse(&repo, "HEAD@{1}"), base);
    assert_eq!(parse(&repo, "HEAD@{4}"), tip);
}

#[test]
fn short_ids_avoid_names_that_resolve_to_another_commit() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "second");
    repo.run(&["commit", "-m", "second"]);
    let id = parse(&repo, "HEAD");
    repo.run(&["branch", &id[..7], "topic"]);
    let short = output(&repo, &["rev-parse", "--short", "HEAD"]);
    assert!(short.len() > 7);
    assert_eq!(parse(&repo, &short), id);
}
