#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use serde_json::Value;

fn out(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}
fn id(r: &Repo, rev: &str) -> String {
    out(r, &["rev-parse", rev])
}
fn series(n: usize) -> Repo {
    let r = Repo::new();
    for i in 0..=n {
        let v = i.to_string();
        r.stage("number", &v);
        r.run(&["commit", "-m", &v]);
        if i == 0 {
            r.run(&["branch", "base"]);
        }
    }
    r
}
fn start(n: usize) -> Repo {
    let r = series(n);
    r.run(&["bisect", "start", "main", "base"]);
    r
}
fn log(r: &Repo) -> Value {
    serde_json::from_str(&out(r, &["bisect", "log"])).unwrap()
}

#[test]
fn skip_and_replay_recreate_decisions_and_checkout() {
    let r = start(8);
    assert_eq!(r.read("number"), b"4");
    r.run(&["bisect", "skip"]);
    assert_ne!(r.read("number"), b"4");
    r.run(&["bisect", "good"]);
    let history = log(&r);
    let tested = id(&r, "HEAD");
    assert_eq!(history["decisions"][0]["verdict"], "skip");
    assert_eq!(history["decisions"][1]["verdict"], "good");
    r.put("decisions.json", history.to_string());
    r.run(&["bisect", "reset"]);
    r.run(&["bisect", "replay", "decisions.json"]);
    assert_eq!(log(&r), history);
    assert_eq!(id(&r, "HEAD"), tested);
    r.run(&["bisect", "reset"]);
    assert_eq!(r.read("number"), b"8");
}

#[test]
fn replay_validates_every_decision_before_detaching() {
    let r = start(8);
    r.run(&["bisect", "good"]);
    let mut saved = log(&r);
    r.run(&["bisect", "reset"]);
    let before = r.read(".rusty/index");
    saved["decisions"] = serde_json::json!([{"commit":id(&r,"base"),"verdict":"bad"}]);
    r.put("bad.json", saved.to_string());
    r.refuse(&["bisect", "replay", "bad.json"], "decision");
    assert_eq!(r.read(".rusty/index"), before);
    assert_eq!(r.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
    assert!(!r.root.join(".rusty/BISECT_STATE").exists());
}

#[test]
fn skipped_only_interval_reports_ambiguity_not_a_false_culprit() {
    let r = start(2);
    let skipped = id(&r, "HEAD");
    let result = out(&r, &["bisect", "skip"]);
    assert!(!result.contains("First bad commit:"));
    assert!(
        result.contains(&skipped) && result.contains(&id(&r, "main")),
        "{result}"
    );
    r.refuse(&["bisect", "good"], "finished");
    r.run(&["bisect", "reset"]);
}

#[test]
fn dirty_bisect_can_stash_before_reset() {
    let r = start(4);
    r.put("number", "draft");
    let before = log(&r);
    r.refuse(&["bisect", "reset"], "local changes");
    assert_eq!(log(&r), before);
    r.run(&["stash", "push", "-m", "test draft"]);
    r.refuse(&["stash", "branch", "blocked"], "Bisect");
    r.run(&["bisect", "reset"]);
    assert_eq!(r.read("number"), b"4");
    r.run(&["stash", "branch", "draft"]);
    assert_eq!(r.read("number"), b"draft");
    assert_eq!(out(&r, &["show", "HEAD:number"]), "2");
}

#[cfg(unix)]
#[test]
fn automated_bisect_uses_real_exit_codes_and_passes_arguments_literally() {
    let r = start(8);
    let result = out(
        &r,
        &[
            "bisect",
            "run",
            "sh",
            "-c",
            r#"test "$1" = 'a b; exit 127' || exit 127
        n=$(cat number)
        if test "$n" = 4; then exit 125; fi
        test "$n" -lt 6"#,
            "check",
            "a b; exit 127",
        ],
    );
    assert!(
        result.contains(&format!("First bad commit: {}", id(&r, "main~2"))),
        "{result}"
    );
    let saved = log(&r);
    assert_eq!(saved["decisions"][0]["verdict"], "skip");
    assert_eq!(r.read("number"), b"6");
    r.run(&["fsck", "--strict"]);
    r.run(&["bisect", "reset"]);
    r.put("saved", saved.to_string());
    r.run(&["bisect", "replay", "saved"]);
    assert_eq!(log(&r), saved);
}

#[cfg(unix)]
#[test]
fn runner_errors_or_dirty_outputs_never_classify_a_commit() {
    let r = start(4);
    let before = log(&r);
    for code in ["126", "127", "130"] {
        r.refuse(
            &["bisect", "run", "sh", "-c", &format!("exit {code}")],
            code,
        );
        assert_eq!(log(&r), before);
    }
    r.refuse(
        &["bisect", "run", "sh", "-c", "echo mine > number"],
        "local changes",
    );
    assert_eq!(log(&r), before);
    assert_eq!(r.read("number"), b"mine\n");
}

#[test]
fn branch_selectors_filter_other_branches_and_show_times() {
    let r = series(2);
    let tip = id(&r, "main");
    let parent = id(&r, "main^");
    r.run(&["switch", "-c", "team/new"]);
    r.stage("number", "other");
    r.run(&["commit", "-m", "other"]);
    assert_eq!(id(&r, "main@{0}"), tip);
    assert_eq!(id(&r, "main@{1}"), parent);
    assert_eq!(id(&r, "team/new@{1}^"), parent);
    let entries: Value =
        serde_json::from_str(&out(&r, &["reflog", "show", "main", "--json"])).unwrap();
    assert_eq!(entries.as_array().unwrap().len(), 3);
    assert_eq!(entries[0]["selector"], "main@{0}");
    assert_eq!(entries[0]["commit"], tip);
    assert!(entries[0]["timestamp_unix_ms"].as_u64().unwrap() > 0);
    let text = out(&r, &["reflog", "--branch", "main", "--date"]);
    assert!(
        text.contains("main@{1}")
            && !text.contains("team/new")
            && text.contains(&entries[0]["timestamp_unix_ms"].to_string())
    );
}

#[test]
fn index_only_reset_is_not_a_movement_and_reset_recovery_is_numbered() {
    let r = series(2);
    let tip = id(&r, "main");
    let parent = id(&r, "HEAD^");
    let before = out(&r, &["reflog"]);
    r.stage("number", "index");
    r.run(&["reset", "--index", "--yes", "--", "number"]);
    assert_eq!(out(&r, &["reflog"]), before);
    r.run(&["reset", "--soft", "HEAD^", "--yes"]);
    assert_eq!(id(&r, "main@{1}"), tip);
    r.run(&["recover", "reset", "--yes"]);
    assert_eq!(id(&r, "main@{1}"), parent);
    assert!(out(&r, &["reflog", "main"]).contains("recover reset"));
}

#[test]
fn recover_deleted_branch_without_touching_local_edits() {
    let r = Repo::new();
    r.base();
    r.run(&["switch", "-c", "gone"]);
    r.stage("number", "lost");
    r.run(&["commit", "-m", "lost"]);
    let tip = id(&r, "HEAD");
    r.run(&["switch", "main"]);
    r.run(&["branch", "-D", "gone"]);
    r.stage("number", "staged");
    r.put("number", "work");
    let before = r.read(".rusty/index");
    r.run(&["gc", "--expire", "now"]);
    r.run(&["reflog", "recover", "gone@{0}", "rescued"]);
    assert_eq!(id(&r, "rescued"), tip);
    assert_eq!(r.read("number"), b"work");
    assert_eq!(r.read(".rusty/index"), before);
    assert_eq!(r.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
    r.refuse(
        &["reflog", "recover", "HEAD@{1}", "rescued"],
        "already exists",
    );
}

#[test]
fn expiry_preview_and_collection_preserve_live_and_recovered_tips() {
    let r = series(2);
    let old = id(&r, "HEAD");
    r.stage("number", "amended");
    r.run(&["commit", "--amend", "-m", "amend"]);
    let live = id(&r, "HEAD");
    let history = out(&r, &["reflog"]);
    r.run(&["reflog", "expire", "--expire", "now", "--dry-run"]);
    assert_eq!(out(&r, &["reflog"]), history);
    r.run(&["gc", "--expire", "now"]);
    assert_eq!(id(&r, "HEAD@{1}"), old);
    r.run(&["reflog", "expire", "--expire", "now"]);
    assert!(!r.command(&["rev-parse", "HEAD@{1}"]).status.success());
    assert_eq!(id(&r, "HEAD@{0}"), live);
    r.run(&["gc", "--expire", "now"]);
    assert!(
        !r.root
            .join(format!(".rusty/objects/commits/{old}"))
            .exists()
    );
    assert_eq!(id(&r, "main"), live);
    r.run(&["fsck", "--strict"]);
}

#[test]
fn bisect_reset_leaves_unrelated_edits_in_place() {
    let r = Repo::new();
    r.base();
    for v in ["middle", "last"] {
        r.stage("file", v);
        r.run(&["commit", "-m", v]);
    }
    r.run(&["bisect", "start", "HEAD", "topic"]);
    r.put("keep", "my draft");
    r.run(&["bisect", "reset"]);
    assert_eq!(r.read("file"), b"last");
    assert_eq!(r.read("keep"), b"my draft");
    assert_eq!(r.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
}

#[test]
fn already_adjacent_endpoints_are_terminal() {
    let r = series(1);
    let tip = id(&r, "HEAD");
    assert_eq!(
        out(&r, &["bisect", "start", "main", "base"]),
        format!("First bad commit: {tip}")
    );
    let before = log(&r);
    for action in ["good", "bad", "skip"] {
        r.refuse(&["bisect", action], "finished");
    }
    assert_eq!(log(&r), before);
    r.run(&["bisect", "reset"]);
}

#[cfg(unix)]
#[test]
fn automation_cannot_classify_a_different_revision_if_the_runner_advances_bisect() {
    let r = start(8);
    r.refuse(
        &[
            "bisect",
            "run",
            env!("CARGO_BIN_EXE_rusty"),
            "bisect",
            "good",
        ],
        "changed",
    );
    let state = log(&r);
    assert_eq!(state["decisions"].as_array().unwrap().len(), 1);
    assert_eq!(r.read("number"), b"6");
}

#[cfg(unix)]
#[test]
fn all_skips_terminate_with_inconclusive_result_and_replayable_log() {
    let r = start(5);
    r.refuse(&["bisect", "run", "sh", "-c", "exit 125"], "inconclusive");
    let state = log(&r);
    let decisions = state["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 4);
    assert_eq!(state["candidates"].as_array().unwrap().len(), 5);
    r.put("session", state.to_string());
    r.run(&["bisect", "reset"]);
    r.run(&["bisect", "replay", "session"]);
    assert_eq!(log(&r), state);
}

#[test]
fn branch_only_root_survives_gc_until_expiry_and_recovery_makes_it_permanent() {
    let r = series(2);
    let old = id(&r, "HEAD");
    r.stage("number", "replacement");
    r.run(&["commit", "--amend", "-m", "replacement"]);
    r.run(&["reflog", "expire", "--expire", "now"]);
    r.run(&["branch", "temporary", &old]);
    r.run(&["branch", "-D", "temporary"]);
    r.run(&["prune", "--expire", "now"]);
    assert_eq!(id(&r, "temporary@{0}"), old);
    r.run(&["reflog", "recover", "temporary@{0}", "rescue"]);
    r.run(&["reflog", "expire", "--expire", "now"]);
    r.run(&["prune", "--expire", "now"]);
    assert_eq!(id(&r, "rescue"), old);
    r.run(&["fsck", "--strict"]);
}

#[test]
fn expiry_by_age_keeps_recent_events_and_preserves_reset_recovery() {
    let r = series(3);
    let path = ".rusty/ledger/refs.jsonl";
    let raw = String::from_utf8(r.read(path)).unwrap();
    let mut records: Vec<Value> = raw
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    records[0][0] = 1.into();
    r.put(
        path,
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    );
    let tip = id(&r, "HEAD");
    let previous = id(&r, "HEAD^");
    r.run(&["reset", "--soft", "HEAD^", "--yes"]);
    let ledger = r.read(".rusty/ledger/operations.jsonl");
    r.run(&["reflog", "expire", "--expire", "1d"]);
    assert_eq!(
        String::from_utf8(r.read(path)).unwrap().lines().count(),
        records.len() - 1
    );
    assert_eq!(id(&r, "HEAD@{1}"), tip);
    assert_eq!(id(&r, "main@{2}"), previous);
    assert!(!r.command(&["rev-parse", "HEAD@{4}"]).status.success());
    r.run(&["reflog", "expire", "--expire", "now"]);
    assert!(out(&r, &["reflog"]).is_empty());
    assert_eq!(ledger, r.read(".rusty/ledger/operations.jsonl"));
    r.run(&["recover", "reset", "--yes"]);
    assert_eq!(id(&r, "HEAD"), tip);
    assert!(out(&r, &["reflog"]).contains("recover reset"));
}

#[test]
fn expiry_freezes_retained_legacy_symbolic_entries() {
    let r = series(2);
    let base = id(&r, "base");
    r.run(&["switch", "base"]);
    r.run(&["switch", "main"]);
    let path = ".rusty/ledger/refs.jsonl";
    let history = String::from_utf8(r.read(path)).unwrap();
    let mut entries = Vec::new();
    for line in history.lines() {
        let (mut time, mut msg): (u128, String) = serde_json::from_str(line).unwrap();
        if msg.starts_with("branch refs/heads/base:") {
            time = 1;
        }
        if msg.starts_with("switch HEAD: ref: refs/heads/base") {
            msg = "switch HEAD: ref: refs/heads/base".into();
        }
        entries.push(serde_json::to_string(&(time, msg)).unwrap());
    }
    r.put(path, entries.join("\n") + "\n");
    assert_eq!(id(&r, "HEAD@{1}"), base);
    r.run(&["reflog", "expire", "--expire", "1d"]);
    assert_eq!(id(&r, "HEAD@{1}"), base);
    assert!(
        !String::from_utf8(r.read(path))
            .unwrap()
            .contains("branch refs/heads/base:")
    );
}

#[test]
fn invalid_expiry_and_non_numeric_recovery_are_safe() {
    let r = series(2);
    r.run(&["branch", "-u", "base"]);
    let before = out(&r, &["reflog"]);
    for value in ["bad", "-5d", "99999999999999999999w"] {
        assert!(
            !r.command(&["reflog", "expire", "--expire", value])
                .status
                .success()
        );
    }
    for rev in ["HEAD", "@{u}", "HEAD@{upstream}", "HEAD@{100}", "main@{-1}"] {
        assert!(
            !r.command(&["reflog", "recover", rev, "invalid"])
                .status
                .success(),
            "{rev}"
        );
    }
    assert_eq!(out(&r, &["reflog"]), before);
    assert!(!r.root.join(".rusty/refs/heads/invalid").exists());
}

#[test]
fn deleted_branch_history_survives_namespace_reuse() {
    let r = series(2);
    r.run(&["branch", "team", "main^"]);
    r.run(&["branch", "-d", "team"]);
    r.run(&["branch", "team/topic"]);
    assert_eq!(id(&r, "team@{0}"), id(&r, "main^"));
    r.run(&["branch", "-d", "team/topic"]);
    r.run(&["branch", "team", "base"]);
    r.run(&["reflog", "recover", "team/topic@{0}", "rescued"]);
    assert_eq!(id(&r, "rescued"), id(&r, "main"));
    assert_eq!(
        out(&r, &["reflog", "--json", "show", "main"]),
        out(&r, &["reflog", "main", "--json"])
    );
}

#[test]
fn legacy_session_resumes_and_status_reports_a_finished_search() {
    let r = start(2);
    let mut saved = log(&r);
    for key in ["initial_good", "initial_bad", "decisions", "candidates"] {
        saved.as_object_mut().unwrap().remove(key);
    }
    r.put(".rusty/BISECT_STATE", saved.to_string());
    r.run(&["bisect", "bad"]);
    let status: Value = serde_json::from_str(&out(&r, &["status", "--json"])).unwrap();
    assert_eq!(
        status["operation"]["candidates"],
        serde_json::json!([id(&r, "main^")])
    );
    assert_eq!(status["operation"]["finished"], true);
    assert!(out(&r, &["status"]).contains("first bad commit"));
    r.run(&["bisect", "reset"]);
}

#[test]
fn bisect_handles_directory_to_file_history_and_detects_corrupt_reset_destinations() {
    let r = Repo::new();
    r.base();
    r.stage("file", "middle");
    r.run(&["commit", "-m", "middle"]);
    std::fs::remove_file(r.root.join("file")).unwrap();
    r.put("file/child", "nested");
    r.run(&["add", "file"]);
    r.run(&["commit", "-m", "tree"]);
    let index: Value = serde_json::from_slice(&r.read(".rusty/index")).unwrap();
    let blob = format!(
        ".rusty/objects/blobs/{}",
        index["entries"]["keep"]["blob_hash"].as_str().unwrap()
    );
    r.run(&["bisect", "start", "main", "topic"]);
    assert_eq!(r.read("file"), b"middle");
    let bytes = r.read(&blob);
    r.put(&blob, "corrupt");
    r.refuse(&["bisect", "reset"], "corrupt object");
    assert_eq!(r.read("file"), b"middle");
    r.put(&blob, bytes);
    r.run(&["bisect", "reset"]);
    assert_eq!(r.read("file/child"), b"nested");
}
