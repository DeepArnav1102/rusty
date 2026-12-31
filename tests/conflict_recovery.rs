#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use std::fs;

fn paused(operation: &str) -> Repo {
    let repo = Repo::new();
    repo.base();
    repo.run(&["checkout", "topic"]);
    repo.stage("file", "topic\n");
    repo.stage("incoming", "from topic");
    repo.run(&["commit", "-m", "topic"]);
    repo.run(&["checkout", "main"]);
    repo.stage("file", "main\n");
    repo.stage("local", "from main");
    repo.run(&["commit", "-m", "main"]);
    repo.put("draft", "untracked before the operation");
    repo.refuse(&[operation, "topic"], "paused with conflicts");
    assert!(repo.read("file").starts_with(b"<<<<<<< "));
    repo
}

fn staged(repo: &Repo, path: &str) -> Option<String> {
    let index: serde_json::Value = serde_json::from_slice(&repo.read(".rusty/index")).unwrap();
    index["entries"][path]["blob_hash"]
        .as_str()
        .map(String::from)
}

#[test]
fn rebase_status_has_one_banner_and_preserves_progress_and_instructions() {
    let repo = paused("rebase");
    for resolved in [false, true] {
        if resolved {
            repo.stage("file", "resolved\n");
        }
        let json = repo.command(&["status", "--json"]);
        assert!(json.status.success());
        let status: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        let operation = &status["operation"];
        assert_eq!(operation["kind"], "rebase");
        assert_eq!(operation["completed"], 0);
        assert_eq!(operation["total"], 1);
        let out = repo.command(&["status"]);
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(text.matches("rebase in progress").count(), 1, "{text}");
        assert!(text.contains("0/1 completed"));
        assert!(text.contains(&operation["target"].as_str().unwrap()[..8]));
        assert!(text.contains("rusty rebase --continue") && text.contains("rusty rebase --abort"));
        assert!(!text.contains("rusty commit"));
        let short = repo.command(&["status", "--short"]);
        assert!(short.status.success());
        assert!(!String::from_utf8_lossy(&short.stdout).contains("in progress"));
    }
}

#[test]
fn restore_selects_operation_sides_without_resolving() {
    for op in ["merge", "rebase"] {
        let r = paused(op);
        let status: serde_json::Value =
            serde_json::from_slice(&r.command(&["status", "--json"]).stdout).unwrap();
        assert_eq!(status["operation"]["kind"], op);
        let original = r.read(".rusty/index");
        for side in ["--ours", "--theirs"] {
            r.run(&["restore", side, "file"]);
            let main = (side == "--ours") == (op == "merge");
            assert_eq!(
                r.read("file"),
                if main { "main\n" } else { "topic\n" }.as_bytes()
            );
        }
        assert_eq!(original, r.read(".rusty/index"));
        r.put("keep", "dirty");
        r.run(&["restore", "keep"]);
        assert_eq!(r.read("keep"), b"base");
    }
}

#[test]
fn abort_preserves_unrelated_staged_and_unstaged_work() {
    for operation in ["merge", "rebase"] {
        let repo = paused(operation);
        repo.put("keep", "staged");
        repo.run(&["add", "."]);
        let draft = staged(&repo, "draft").unwrap();
        let keep = staged(&repo, "keep").unwrap();
        repo.put("keep", "unstaged");
        repo.put("draft", "more writing");
        repo.run(&[operation, "--abort"]);
        assert_eq!(repo.read("keep"), b"unstaged");
        assert_eq!(repo.read("draft"), b"more writing");
        assert_eq!(staged(&repo, "draft"), Some(draft));
        assert_eq!(staged(&repo, "keep"), Some(keep));
        assert_eq!(repo.read("file"), b"main\n");
        assert_eq!(repo.read("local"), b"from main");
        assert!(!repo.root.join("incoming").exists());
        assert_eq!(repo.read(".rusty/HEAD"), b"ref: refs/heads/main\n");
        for name in [
            "MERGE_STATE",
            "MERGE_HEAD",
            "REBASE_STATE",
            "transactions/active.json",
        ] {
            assert!(!repo.root.join(".rusty").join(name).exists());
        }
        repo.run(&["fsck"]);
    }
}

#[test]
fn abort_preserves_unrelated_deletions() {
    for operation in ["merge", "rebase"] {
        let repo = paused(operation);
        fs::remove_file(repo.root.join("keep")).unwrap();
        repo.run(&["add", "keep"]);
        repo.run(&[operation, "--abort"]);
        assert!(!repo.root.join("keep").exists());
        assert_eq!(staged(&repo, "keep"), None);
    }
}

#[test]
fn skip_preserves_unrelated_changes_and_undoes_only_the_current_pick() {
    let repo = paused("rebase");
    repo.run(&["add", "draft"]);
    let draft = staged(&repo, "draft").unwrap();
    repo.put("keep", "unstaged");
    repo.run(&["rebase", "--skip"]);
    assert_eq!(repo.read("keep"), b"unstaged");
    assert_eq!(repo.read("draft"), b"untracked before the operation");
    assert_eq!(staged(&repo, "draft"), Some(draft));
    assert_eq!(repo.read("file"), b"topic\n");
    assert_eq!(repo.read("incoming"), b"from topic");
    assert!(!repo.root.join("local").exists());
    assert!(!repo.root.join(".rusty/REBASE_STATE").exists());
}

#[test]
fn overlapping_edits_stop_recovery_before_any_write() {
    for (operation, action, path) in [
        ("merge", "--abort", "incoming"),
        ("rebase", "--abort", "incoming"),
        ("rebase", "--skip", "local"),
    ] {
        let repo = paused(operation);
        let markers = repo.read("file");
        let original = repo.read(path);
        let metadata = [".rusty/HEAD", ".rusty/index", ".rusty/MERGE_STATE"];
        let before = metadata.map(|name| repo.read(name));
        repo.put(path, "do not discard");
        repo.refuse(&[operation, action], path);
        assert_eq!(repo.read(path), b"do not discard");
        assert_eq!(repo.read("file"), markers);
        assert_eq!(metadata.map(|name| repo.read(name)), before);
        assert!(!repo.root.join(".rusty/transactions/active.json").exists());
        repo.put(path, original);
        repo.run(&[operation, action]);
    }
}

#[test]
fn staged_edits_are_protected_even_if_disk_matches_the_operation() {
    let repo = paused("merge");
    repo.stage("incoming", "staged only");
    let before = repo.read(".rusty/index");
    repo.put("incoming", "from topic");
    repo.refuse(&["merge", "--abort"], "incoming");
    assert_eq!(repo.read(".rusty/index"), before);
    assert_eq!(repo.read("incoming"), b"from topic");
    assert!(repo.root.join(".rusty/MERGE_HEAD").exists());
}

#[test]
fn staged_markers_block_completion_even_after_the_disk_file_is_fixed() {
    for operation in ["merge", "rebase"] {
        let repo = paused(operation);
        let finish: &[&str] = if operation == "merge" {
            &["commit", "-m", "resolution"]
        } else {
            &["rebase", "--continue"]
        };
        let head = repo.read(".rusty/HEAD");
        let branch = repo.read(".rusty/refs/heads/main");
        repo.run(&["add", "file"]);
        repo.put("file", "resolved\n");
        repo.refuse(finish, "Conflict markers");
        assert_eq!(repo.read(".rusty/HEAD"), head);
        assert_eq!(repo.read(".rusty/refs/heads/main"), branch);
        assert!(repo.root.join(".rusty/MERGE_STATE").exists());
        repo.run(&["add", "file"]);
        repo.run(finish);
        assert_eq!(repo.command(&["show", "HEAD:file"]).stdout, b"resolved\n");
        repo.run(&["fsck"]);
    }
}

#[test]
fn reintroducing_markers_reopens_only_the_original_conflict() {
    for operation in ["merge", "rebase"] {
        let repo = paused(operation);
        let markers = repo.read("file");
        repo.stage("file", "resolved\n");
        repo.put("file", &markers);
        repo.run(&["add", "."]);
        let state: serde_json::Value =
            serde_json::from_slice(&repo.read(".rusty/MERGE_STATE")).unwrap();
        assert_eq!(state["conflicts"][0]["path"], "file");
        repo.stage("file", "resolved again\n");
        repo.stage("example", "<<<<<<< documented example\n");
        // New unstaged work must neither block nor leak into the commit.
        repo.put("file", &markers);
        if operation == "merge" {
            repo.run(&["commit", "-m", "resolve"]);
        } else {
            repo.run(&["rebase", "--continue"]);
        }
        assert_eq!(repo.read("file"), markers);
        assert_eq!(
            repo.command(&["show", "HEAD:file"]).stdout,
            b"resolved again\n"
        );
    }
}

#[test]
fn legacy_pauses_with_cleared_conflicts_still_validate_staged_blobs() {
    for operation in ["merge", "rebase"] {
        let repo = paused(operation);
        repo.run(&["add", "."]);
        let mut state: serde_json::Value =
            serde_json::from_slice(&repo.read(".rusty/MERGE_STATE")).unwrap();
        state.as_object_mut().unwrap().remove("text_conflicts");
        state["conflicts"] = serde_json::json!([]);
        repo.put(".rusty/MERGE_STATE", serde_json::to_vec(&state).unwrap());
        repo.put("file", "only fixed on disk");
        if operation == "merge" {
            repo.refuse(&["commit", "-m", "blocked"], "Conflict markers");
        } else {
            repo.refuse(&["rebase", "--continue"], "Conflict markers");
        }
        assert_eq!(repo.read("file"), b"only fixed on disk");
        repo.run(&["add", "file"]);
        if operation == "merge" {
            repo.run(&["commit", "-m", "fixed"]);
        } else {
            repo.run(&["rebase", "--continue"]);
        }
        repo.run(&["fsck"]);
    }
}

#[test]
fn manual_resolution_is_not_mistaken_for_generated_content() {
    for operation in ["merge", "rebase"] {
        let repo = paused(operation);
        repo.put("file", "a partial hand-written resolution\n");
        repo.refuse(&[operation, "--abort"], "file");
        assert_eq!(repo.read("file"), b"a partial hand-written resolution\n");
        assert!(repo.root.join(".rusty/MERGE_STATE").exists());
    }
}

#[test]
fn abort_between_replays_preserves_the_edit_that_stopped_replay() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["checkout", "topic"]);
    repo.stage("file", "topic");
    repo.run(&["commit", "-m", "topic"]);
    repo.run(&["checkout", "main"]);
    repo.stage("file", "main");
    repo.run(&["commit", "-m", "first"]);
    repo.stage("next", "later");
    repo.run(&["commit", "-m", "second"]);
    repo.refuse(&["rebase", "topic"], "paused with conflicts");
    repo.stage("file", "resolved");
    repo.put("keep", "unrelated work");
    repo.refuse(&["rebase", "--continue"], "keep");
    assert!(!repo.root.join(".rusty/MERGE_STATE").exists());
    let status = repo.command(&["status"]);
    assert!(status.status.success());
    let text = String::from_utf8(status.stdout).unwrap();
    assert!(text.contains("1/2 completed"), "{text}");
    assert!(text.contains("rusty rebase --continue") && text.contains("rusty rebase --abort"));
    assert!(!text.contains("Unmerged paths") && !text.contains("rebase --skip"));
    let report: serde_json::Value =
        serde_json::from_slice(&repo.command(&["status", "--json"]).stdout).unwrap();
    assert_eq!(report["operation"]["kind"], "rebase");
    assert_eq!(report["operation"]["completed"], 1);
    assert!(report["operation"]["target"].is_null());
    repo.run(&["rebase", "--abort"]);
    assert_eq!(repo.read("keep"), b"unrelated work");
    assert_eq!(repo.read("file"), b"main");
    assert_eq!(repo.read("next"), b"later");
    repo.run(&["fsck"]);
}
