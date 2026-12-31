//! Exercise the public status formats and process exit codes together.
#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use serde_json::Value;

fn run(r: &Repo, args: &[&str], code: i32) -> String {
    let out = r.command(args);
    assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn operation(r: &Repo) -> Value {
    let value: Value = serde_json::from_str(&run(r, &["status", "--json"], 0)).unwrap();
    value.get("operation").unwrap().clone()
}

fn state(r: &Repo) -> Vec<Option<Vec<u8>>> {
    [
        ".rusty/HEAD",
        ".rusty/refs/heads/main",
        ".rusty/refs/heads/topic",
        ".rusty/index",
        ".rusty/MERGE_HEAD",
        ".rusty/MERGE_STATE",
        ".rusty/REPLAY_STATE",
        ".rusty/REBASE_STATE",
        ".rusty/BISECT_STATE",
        "file",
    ]
    .iter()
    .map(|name| {
        let path = r.root.join(name);
        path.try_exists().unwrap().then(|| r.read(name))
    })
    .collect()
}

fn pause(action: &str) -> Repo {
    let r = Repo::new();
    r.base();
    r.stage("file", "incoming\n");
    r.run(&["commit", "-m", "incoming"]);
    if action != "revert" {
        r.run(&["switch", "topic"]);
    }
    r.stage("file", "local\n");
    r.run(&["commit", "-m", "local"]);
    let target = if action == "revert" { "HEAD^" } else { "main" };
    run(&r, &[action, target], 1);
    r
}

fn check_conflict(r: &Repo, action: &str, resolved: bool) {
    let before = state(r);
    let plain = run(r, &["status"], 0);
    let short = run(r, &["status", "--short"], 0);
    let op = operation(r);
    assert_eq!(op["kind"], action);
    assert_eq!(op["conflicts"].as_array().unwrap().is_empty(), resolved);
    assert_eq!(plain.contains("Unmerged paths:"), !resolved, "{plain}");
    assert_eq!(
        short.lines().any(|line| line == "UU file"),
        !resolved,
        "{short}"
    );
    assert!(!short.contains("rusty ") && !short.contains("in progress"));
    assert!(
        plain.contains(&format!("rusty {action} --abort")),
        "{plain}"
    );
    assert_eq!(plain.contains("rusty add"), !resolved, "{plain}");
    if resolved {
        assert!(short.lines().any(|line| line == "M  file"), "{short}");
        assert!(!plain.contains("Stage resolutions"), "{plain}");
    } else {
        assert_eq!(op["conflicts"][0]["path"], "file");
        assert!(!plain.contains("file (unstaged modification)"), "{plain}");
        assert_eq!(
            short.lines().filter(|line| line.ends_with(" file")).count(),
            1
        );
    }
    if action == "merge" {
        assert!(
            plain.contains("rusty commit") && !plain.contains("merge --continue"),
            "{plain}"
        );
    } else {
        assert!(!plain.contains("rusty commit") && !plain.contains("currently merging"));
        assert!(
            plain.contains(&format!("rusty {action} --continue")),
            "{plain}"
        );
    }
    assert_eq!(state(r), before);
}

fn finish(action: &str) {
    let r = pause(action);
    check_conflict(&r, action, false);
    let args = if action == "merge" {
        vec!["commit", "-m", "resolve"]
    } else {
        vec![action, "--continue"]
    };
    let before = state(&r);
    r.refuse(&["switch", "main"], "in progress");
    assert_eq!(state(&r), before);
    run(&r, &args, 1);
    assert_eq!(state(&r), before, "premature {action} completion");
    r.stage("file", "resolved\n");
    check_conflict(&r, action, true);
    run(&r, &args, 0);
    assert!(operation(&r).is_null());
    assert_eq!(run(&r, &["show", "HEAD:file"], 0), "resolved\n");
    assert!(!run(&r, &["status"], 0).contains("--continue"));
}

#[test]
fn merge_completion() {
    finish("merge");
}
#[test]
fn rebase_completion() {
    finish("rebase");
}
#[test]
fn cherry_pick_completion() {
    finish("cherry-pick");
}
#[test]
fn revert_completion() {
    finish("revert");
}

#[test]
fn clean_merge_awaits_commit_while_clean_replays_finish_immediately() {
    for action in ["merge", "rebase", "cherry-pick", "revert"] {
        let r = Repo::new();
        r.base();
        r.stage("new", "upstream");
        r.run(&["commit", "-m", "upstream"]);
        if action != "revert" {
            r.run(&["switch", "topic"]);
        }
        r.stage("file", "local");
        r.run(&["commit", "-m", "local"]);
        let target = if action == "revert" { "HEAD^" } else { "main" };
        run(&r, &[action, target], 0);
        if action == "merge" {
            let op = operation(&r);
            assert_eq!(op["kind"], "merge");
            assert_eq!(op["conflicts"], serde_json::json!([]));
            assert!(run(&r, &["status"], 0).contains("rusty commit"));
            run(&r, &["commit", "-m", "merged"], 0);
        }
        assert!(operation(&r).is_null());
        assert_eq!(r.root.join("new").exists(), action != "revert");
        assert_eq!(r.read("file"), b"local");
        assert!(!run(&r, &["status", "--short"], 0).contains("UU "));
    }
}

#[test]
fn abort_clears_operation_and_restores_original_branch() {
    for action in ["merge", "rebase", "cherry-pick", "revert"] {
        let r = pause(action);
        let branch = if action == "revert" { "main" } else { "topic" };
        let tip = r.read(&format!(".rusty/refs/heads/{branch}"));
        run(&r, &[action, "--abort"], 0);
        assert_eq!(
            r.read(".rusty/HEAD"),
            format!("ref: refs/heads/{branch}\n").as_bytes()
        );
        assert_eq!(r.read(&format!(".rusty/refs/heads/{branch}")), tip);
        assert_eq!(r.read("file"), b"local\n");
        assert!(operation(&r).is_null());
        assert!(!run(&r, &["status", "--short"], 0).contains("UU file"));
        let before = state(&r);
        run(&r, &[action, "--abort"], 1);
        assert_eq!(state(&r), before);
    }
}

#[test]
fn bisect_guidance_tracks_testing_finished_and_inconclusive_states() {
    for verdict in ["good", "bad", "skip"] {
        let r = Repo::new();
        r.base();
        for value in ["one", "two"] {
            r.stage("file", value);
            r.run(&["commit", "-m", value]);
        }
        let before = state(&r);
        run(&r, &["bisect", "start", "main", "topic"], 0);
        let op = operation(&r);
        assert_eq!(op["kind"], "bisect");
        assert_eq!(op["finished"], false);
        assert_eq!(op["testing"], run(&r, &["rev-parse", "HEAD"], 0).trim());
        let plain = run(&r, &["status"], 0);
        for cmd in ["good", "bad", "skip", "reset"] {
            assert!(plain.contains(&format!("rusty bisect {cmd}")), "{plain}");
        }
        assert!(!run(&r, &["status", "--short"], 0).contains("bisect"));
        run(&r, &["bisect", verdict], 0);
        let completed = state(&r);
        let op = operation(&r);
        assert_eq!(op["finished"], true);
        let plain = run(&r, &["status"], 0);
        assert!(plain.contains("rusty bisect reset") && !plain.contains("rusty bisect good"));
        if verdict == "skip" {
            assert_eq!(op["candidates"].as_array().unwrap().len(), 2);
            assert!(plain.contains("inconclusive") && plain.contains("rusty bisect log"));
        } else {
            assert_eq!(op["candidates"].as_array().unwrap().len(), 1);
            assert!(plain.contains(op["candidates"][0].as_str().unwrap()));
        }
        run(&r, &["bisect", "good"], 1);
        assert_eq!(state(&r), completed);
        run(&r, &["bisect", "reset"], 0);
        assert_eq!(state(&r), before);
        assert!(operation(&r).is_null());
    }
}
