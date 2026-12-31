#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn output(r: &Repo, args: &[&str]) -> String {
    let out = r.command(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn head(r: &Repo) -> String {
    output(r, &["rev-parse", "HEAD"]).trim().to_string()
}

#[test]
fn fsck_strict_rejects_blank_messages_and_dangling_is_a_normal_flag() {
    let r = Repo::new();
    r.base();
    let tip = head(&r);
    let commit: Value =
        serde_json::from_slice(&r.read(&format!(".rusty/objects/commits/{tip}"))).unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "tree": commit["tree"],
        "parents": [tip],
        "message": "   \n\t",
        "author": "Tester",
        "timestamp": 1u64,
    }))
    .unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    r.put(&format!(".rusty/objects/commits/{hash}"), bytes);
    r.put(".rusty/refs/heads/main", format!("{hash}\n"));

    r.run(&["fsck"]);
    let strict = r.command(&["fsck", "--strict", "--json"]);
    assert!(!strict.status.success());
    let report: Value = serde_json::from_slice(&strict.stdout).unwrap();
    let problems = report["problems"].as_array().unwrap();
    let blank = problems
        .iter()
        .find(|problem| problem["code"] == "EMPTY_COMMIT_MESSAGE")
        .unwrap_or_else(|| panic!("missing empty-message problem: {report}"));
    assert_eq!(blank["target"], hash);
    assert!(
        blank["hint"]
            .as_str()
            .is_some_and(|hint| !hint.trim().is_empty())
    );

    let text = r.command(&["fsck", "--strict"]);
    assert!(!text.status.success());
    let stderr = String::from_utf8_lossy(&text.stderr);
    assert!(stderr.contains("EMPTY_COMMIT_MESSAGE"), "{stderr}");
    assert!(stderr.contains("hint:"), "{stderr}");

    let dangling_hash = hex::encode(Sha256::digest(b"orphan data"));
    r.put(
        &format!(".rusty/objects/blobs/{dangling_hash}"),
        b"orphan data",
    );
    let default = output(&r, &["fsck"]);
    assert!(!default.contains(&format!("dangling blob {dangling_hash}")));
    let shown = output(&r, &["fsck", "--dangling"]);
    assert!(
        shown.contains(&format!("dangling blob {dangling_hash}")),
        "{shown}"
    );
}

#[test]
fn reset_json_previews_or_executes_explicitly() {
    let r = Repo::new();
    r.base();
    let base = head(&r);
    r.stage("file", "second");
    r.run(&["commit", "-m", "second"]);
    let tip = head(&r);

    let preview: Value = serde_json::from_str(&output(
        &r,
        &["reset", "--soft", "HEAD^", "--json", "--dry-run"],
    ))
    .unwrap();
    assert_eq!(preview["status"], "preview");
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["executed"], false);
    assert_eq!(preview["plan"]["ref_update"]["from_commit"], tip);
    assert_eq!(preview["plan"]["ref_update"]["to_commit"], base);
    assert!(preview["result"].is_null());
    assert_eq!(head(&r), tip);

    let refused = r.command(&["reset", "--soft", "HEAD^", "--json"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("non-interactive"));
    assert_eq!(head(&r), tip);

    let executed: Value = serde_json::from_str(&output(
        &r,
        &["reset", "--hard", "HEAD^", "--json", "--yes"],
    ))
    .unwrap();
    assert_eq!(executed["status"], "completed");
    assert_eq!(executed["dry_run"], false);
    assert_eq!(executed["executed"], true);
    assert_eq!(executed["result"]["ref_updated"], true);
    assert_eq!(executed["result"]["index_updated"], true);
    assert_eq!(executed["result"]["worktree_updated"], true);
    assert_eq!(executed["result"]["aborted_merge"], false);
    assert!(
        executed["result"]["changed_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "file")
    );
    assert_eq!(head(&r), base);
    assert_eq!(r.read("file"), b"base");

    let noop: Value =
        serde_json::from_str(&output(&r, &["reset", "--soft", "HEAD", "--json", "--yes"])).unwrap();
    assert_eq!(noop["status"], "noop");
    assert_eq!(noop["executed"], false);
    assert_eq!(head(&r), base);
}

#[test]
fn recover_reset_can_restore_index_and_worktree_without_touching_untracked_files() {
    let r = Repo::new();
    r.base();
    let base = head(&r);
    r.stage("file", "new");
    r.stage("added", "added");
    r.run(&["commit", "-m", "second"]);
    let tip = head(&r);
    r.run(&["reset", "--hard", "HEAD^", "--yes"]);
    assert_eq!(head(&r), base);
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join("added").exists());
    r.put("untracked", "keep me");

    r.run(&["recover", "reset", "--index", "--yes"]);
    assert_eq!(head(&r), tip);
    let index: Value = serde_json::from_slice(&r.read(".rusty/index")).unwrap();
    assert!(index["entries"].get("added").is_some());
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join("added").exists());
    assert_eq!(r.read("untracked"), b"keep me");

    let preview: Value = serde_json::from_str(&output(
        &r,
        &["recover", "reset", "--worktree", "--dry-run", "--json"],
    ))
    .unwrap();
    assert_eq!(preview["status"], "preview");
    assert_eq!(preview["executed"], false);
    assert_eq!(preview["already_restored"], true);
    assert_eq!(preview["restore_plan"]["destinations"]["worktree"], true);
    assert_eq!(
        preview["restore_plan"]["worktree_changes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(r.read("file"), b"base");

    let executed: Value = serde_json::from_str(&output(
        &r,
        &["recover", "reset", "--worktree", "--json", "--yes"],
    ))
    .unwrap();
    assert_eq!(executed["status"], "completed");
    assert_eq!(executed["executed"], true);
    assert_eq!(executed["result"]["ref_restored"], false);
    assert_eq!(executed["result"]["index_restored"], false);
    assert_eq!(executed["result"]["worktree_restored"], true);
    assert!(
        executed["result"]["changed_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "added")
    );
    assert_eq!(head(&r), tip);
    assert_eq!(r.read("file"), b"new");
    assert_eq!(r.read("added"), b"added");
    assert_eq!(r.read("untracked"), b"keep me");
}

#[test]
fn recover_reset_optional_restore_refuses_untracked_collisions_and_confirmation_is_required() {
    let r = Repo::new();
    r.base();
    let base = head(&r);
    r.stage("file", "new");
    r.stage("added", "added");
    r.run(&["commit", "-m", "second"]);
    r.run(&["reset", "--hard", "HEAD^", "--yes"]);
    let index = r.read(".rusty/index");
    let tip = head(&r);
    r.put("added", "local work");

    let refused = r.command(&["recover", "reset", "--hard", "--yes"]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("Untracked file would be overwritten"),
        "{stderr}"
    );
    assert_eq!(head(&r), base);
    assert_eq!(r.read(".rusty/index"), index);
    assert_eq!(r.read("added"), b"local work");
    assert_eq!(r.read("file"), b"base");

    r.put("added", "added");
    r.run(&["add", "added"]);
    let _ = tip;
    let before = head(&r);
    let unconfirmed = r.command(&["recover", "reset", "--hard"]);
    assert!(!unconfirmed.status.success());
    assert!(String::from_utf8_lossy(&unconfirmed.stderr).contains("non-interactive"));
    assert_eq!(head(&r), before);
    assert_eq!(r.read("file"), b"base");
}

#[test]
fn recover_reset_lists_history_and_selects_a_specific_operation() {
    let r = Repo::new();
    r.base();
    let a = head(&r);
    r.stage("file", "two");
    r.run(&["commit", "-m", "two"]);
    let b = head(&r);
    r.stage("file", "three");
    r.run(&["commit", "-m", "three"]);
    let c = head(&r);

    r.run(&["reset", "--soft", &c, "--yes"]);
    let noop: Value =
        serde_json::from_str(&output(&r, &["reset", "--soft", &c, "--json", "--yes"])).unwrap();
    assert_eq!(noop["status"], "noop");
    r.run(&["reset", "--soft", &b, "--yes"]);
    r.run(&["reset", "--soft", &a, "--yes"]);
    assert_eq!(head(&r), a);

    let list: Value =
        serde_json::from_str(&output(&r, &["recover", "reset", "--list", "--json"])).unwrap();
    let rows = list.as_array().unwrap();
    let newer = rows
        .iter()
        .find(|row| row["from_commit"] == b && row["to_commit"] == a)
        .unwrap();
    let older = rows
        .iter()
        .find(|row| row["from_commit"] == c && row["to_commit"] == b)
        .unwrap();
    assert_eq!(newer["state"], "recoverable");
    assert_eq!(older["state"], "stale");
    assert!(newer["recoveries"].as_array().unwrap().is_empty());
    let newer_id = newer["operation_id"].as_str().unwrap().to_string();
    let older_id = older["operation_id"].as_str().unwrap().to_string();

    let stale = r.command(&["recover", "reset", "--operation", &older_id, "--yes"]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("moved"));
    assert_eq!(head(&r), a);

    r.run(&["recover", "reset", "--operation", &newer_id, "--yes"]);
    assert_eq!(head(&r), b);
    let after: Value =
        serde_json::from_str(&output(&r, &["recover", "reset", "--list", "--json"])).unwrap();
    let rows = after.as_array().unwrap();
    let newer = rows
        .iter()
        .find(|row| row["operation_id"] == newer_id.as_str())
        .unwrap();
    assert_eq!(newer["state"], "already_restored");
    assert_eq!(newer["recoveries"].as_array().unwrap().len(), 1);
    let older = rows
        .iter()
        .find(|row| row["operation_id"] == older_id.as_str())
        .unwrap();
    assert_eq!(older["state"], "recoverable");

    r.run(&["recover", "reset", "--operation", &older_id, "--yes"]);
    assert_eq!(head(&r), c);
    let text = output(&r, &["recover", "reset", "--list"]);
    assert!(text.contains(&older_id), "{text}");
    assert!(text.contains("recovers"), "{text}");
    assert!(output(&r, &["reflog"]).contains("recover reset"));
    r.refuse(
        &["recover", "reset", "--list", "--yes"],
        "cannot be used with",
    );
}

#[test]
fn retained_recovery_snapshot_keeps_staged_blobs_alive_through_gc() {
    let r = Repo::new();
    r.base();
    r.stage("file", "second");
    r.run(&["commit", "-m", "second"]);
    r.stage("staged", "only in index");
    let index: Value = serde_json::from_slice(&r.read(".rusty/index")).unwrap();
    let staged_hash = index["entries"]["staged"]["blob_hash"]
        .as_str()
        .unwrap()
        .to_string();
    let blob = format!(".rusty/objects/blobs/{staged_hash}");

    r.run(&["reset", "--hard", "HEAD^", "--yes"]);
    assert!(r.root.join(&blob).is_file());
    r.run(&["reflog", "expire", "--expire", "now"]);
    r.run(&["prune", "--expire", "now"]);
    assert!(
        r.root.join(&blob).is_file(),
        "GC pruned a blob needed by the retained reset snapshot"
    );

    r.run(&["recover", "reset", "--hard", "--yes"]);
    let restored: Value = serde_json::from_slice(&r.read(".rusty/index")).unwrap();
    assert_eq!(
        restored["entries"]["staged"]["blob_hash"],
        staged_hash.as_str()
    );
    assert_eq!(r.read("staged"), b"only in index");
    r.run(&["fsck", "--strict"]);
}

#[test]
fn recover_reset_verifies_worktree_backup_checksums_before_mutation() {
    let r = Repo::new();
    r.base();
    let base = head(&r);
    r.stage("file", "new");
    r.stage("added", "added");
    r.run(&["commit", "-m", "second"]);
    let tip = head(&r);
    r.run(&["reset", "--hard", "HEAD^", "--yes"]);
    assert_eq!(head(&r), base);

    let snapshot = std::fs::read_dir(r.root.join(".rusty/refs/recover/operations"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let backup = snapshot.join("backups/files/file");
    let original = std::fs::read(&backup).unwrap();
    r.put(
        backup.strip_prefix(&r.root).unwrap().to_str().unwrap(),
        b"tampered",
    );

    let refused = r.command(&["recover", "reset", "--worktree", "--yes"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("Checksum mismatch"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(head(&r), base);
    assert_eq!(r.read("file"), b"base");
    assert!(!r.root.join("added").exists());

    // Ref-only recovery does not depend on worktree backup bytes.
    r.put(
        backup.strip_prefix(&r.root).unwrap().to_str().unwrap(),
        &original,
    );
    r.run(&["recover", "reset", "--yes"]);
    assert_eq!(head(&r), tip);
    assert_eq!(r.read("file"), b"base");
}
