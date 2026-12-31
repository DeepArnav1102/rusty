use super::*;
use serde_json::{Value, json};

fn stage(root: &Path, path: &str, text: &str) {
    write_file(root, path, text);
    add_file(root, path);
}
fn query(root: &Path, args: &[&str], ok: bool) -> String {
    let out = run_rusty_output(root, &[&["graph", "query"][..], args].concat());
    assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
    if !ok {
        assert!(out.stdout.is_empty());
        return String::from_utf8(out.stderr).unwrap();
    }
    String::from_utf8(out.stdout).unwrap()
}
fn impact(root: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&query(
        root,
        &[&["impact", "-f", "json"][..], args].concat(),
        true,
    ))
    .unwrap()
}

#[test]
fn staged_uses_only_index_and_head_despite_stale_graph() {
    let repo = init_repo();
    let root = repo.path();
    stage(
        root,
        "a.rs",
        "fn work() { old(); }\nfn caller() { work(); }\n",
    );
    commit(root, "base");
    stage(
        root,
        "a.rs",
        "fn work() { new(); }\nfn caller() { work(); }\nfn staged() {}\n",
    );
    write_file(root, "a.rs", "fn dirty() {}\n");
    assert_rusty_ok(root, &["graph", "index"], "stale worktree graph");
    let state = || {
        [
            ".rusty/kg/graph.redb",
            ".rusty/index",
            ".rusty/HEAD",
            "a.rs",
        ]
        .map(|p| fs::read(root.join(p)).unwrap())
    };
    let before = state();
    let result = impact(root, &["--staged"]);
    assert_eq!(result["incomplete"], false);
    assert_eq!(result["mode"], "staged");
    assert_eq!(result["modified"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["before"]["roots"][0]["name"], "work");
    assert_eq!(result["after"]["direct_callers"][0]["name"], "caller");
    assert!(result["added"][0].as_str().unwrap().contains("staged"));
    assert!(!result.to_string().contains("dirty"));
    assert_eq!(result, impact(root, &["--staged"]));
    assert!(
        query(
            root,
            &["impact", "--staged", "--view", "named", "--risk"],
            true
        )
        .contains("risk:")
    );
    assert_eq!(before, state());
}

#[test]
fn unborn_index_root_commit_and_empty_diff_need_no_active_store() {
    let repo = TempDir::new().unwrap();
    let root = repo.path();
    assert_rusty_ok(root, &["--no-graph", "init"], "init");
    stage(root, "a.rs", "fn first() {}\n");
    let preview = impact(root, &["--staged"]);
    assert_eq!(preview["base"], "empty");
    assert_eq!(preview["after"]["root"]["name"], "first");
    assert_rusty_ok(root, &["--no-graph", "commit", "-m", "root"], "root");
    let initial = impact(root, &["--commit", "HEAD"]);
    assert_eq!(initial["added"], preview["added"]);
    assert!(initial["before"].is_null());
    for args in [&["--staged"][..], &["--between", "HEAD", "main"]] {
        let empty = impact(root, args);
        assert_eq!(empty["changed_files"], json!([]));
        assert!(empty["before"].is_null() && empty["after"].is_null());
    }
    assert!(!root.join(STORE_DIR).exists());
}

#[test]
fn deleted_and_renamed_definitions_keep_old_callers() {
    let repo = init_repo();
    let root = repo.path();
    stage(root, "old.rs", "pub fn target() {}\n");
    stage(root, "main.rs", "fn caller() { target(); }\n");
    commit(root, "base");
    branch(root, "base");
    assert_rusty_ok(root, &["rm", "--cached", "old.rs"], "delete from index");
    let removed = impact(root, &["--staged"]);
    assert_eq!(
        removed["before"]["direct_callers"][0]["name"], "caller",
        "{removed}"
    );
    assert!(removed["after"].is_null());
    stage(root, "new.rs", "pub fn target() {}\n");
    commit(root, "move");
    let moved = impact(root, &["--between", "base", "main"]);
    assert_eq!(moved["removed"], removed["removed"]);
    assert_eq!(moved["after"]["root"]["file_path"], "new.rs");
    assert_eq!(moved["added"], impact(root, &["--commit", "HEAD"])["added"]);
    assert_eq!(
        moved["removed"],
        impact(root, &["--between", "main", "base"])["added"]
    );
}

#[test]
fn merge_compares_first_parent_and_between_compares_tips() {
    let repo = init_repo();
    let root = repo.path();
    stage(root, "a.rs", "fn base() {}\n");
    commit(root, "base");
    branch(root, "topic");
    checkout(root, "topic");
    stage(root, "b.rs", "fn topic_fn() {}\n");
    commit(root, "topic");
    checkout(root, "main");
    stage(root, "c.rs", "fn main_fn() {}\n");
    commit(root, "main");
    let tips = impact(root, &["--between", "main", "topic"]);
    assert_eq!(tips["changed_files"], json!(["b.rs", "c.rs"]));
    assert_rusty_ok(root, &["merge", "topic"], "merge");
    commit(root, "merge topic");
    assert_eq!(
        impact(root, &["--between", "HEAD^2", "HEAD"])["base"],
        tips["tip"]
    );
    let merged = impact(root, &["--commit", "HEAD"]);
    assert_eq!(merged["base"], tips["base"]);
    assert_eq!(merged["changed_files"], json!(["b.rs"]));
    assert_eq!(merged["after"]["root"]["name"], "topic_fn");
}

#[test]
fn ignored_unsupported_and_binary_changes_are_explicit() {
    let repo = init_repo();
    let root = repo.path();
    stage(root, "a.rs", "fn keep() {}\n");
    commit(root, "base");
    stage(root, "notes.txt", "text");
    stage(root, "ignore.rs", "fn hidden() {}\n");
    stage(root, ".kgignore", "ignore.rs\n");
    fs::write(root.join("a.rs"), [0xff]).unwrap();
    add_file(root, "a.rs");
    let report = impact(root, &["--staged"]);
    assert_eq!(report["incomplete"], true);
    assert_eq!(
        report["skipped_files"],
        json!([".kgignore", "a.rs", "ignore.rs", "notes.txt"])
    );
    assert_eq!(report["removed"], json!([]));
    assert_eq!(report["added"], json!([]));
    assert!(query(root, &["impact", "--staged"], true).contains("No changed symbols"));
}

#[test]
fn shallow_boundary_is_not_a_root_and_truncated_reports_are_explicit() {
    let repo = init_repo();
    let root = repo.path();
    stage(
        root,
        "lib.rs",
        "fn target() {}\nfn caller() { target(); }\n",
    );
    commit(root, "base");
    stage(
        root,
        "lib.rs",
        "fn target() { new(); }\nfn caller() { target(); }\n",
    );
    commit(root, "edit");
    let limited = impact(root, &["--commit", "HEAD", "--max-nodes", "1"]);
    assert_eq!(limited["incomplete"], true);
    assert_eq!(limited["after"]["truncated"], true);
    let tip = limited["tip"].as_str().unwrap();
    fs::write(
        root.join(".rusty/shallow"),
        json!({(tip):[limited["base"].clone()]}).to_string(),
    )
    .unwrap();
    assert!(query(root, &["impact", "--commit", "HEAD"], false).contains("shallow"));
    let direct = impact(
        root,
        &["--between", limited["base"].as_str().unwrap(), "HEAD"],
    );
    assert_eq!(direct["incomplete"], false);
    assert_eq!(direct["modified"], limited["modified"]);
}

#[test]
fn corrupt_source_cannot_fall_back_to_current_graph() {
    use sha2::{Digest, Sha256};
    let repo = init_repo();
    let root = repo.path();
    let text = "fn original() {}\n";
    stage(root, "a.rs", text);
    commit(root, "base");
    stage(root, "a.rs", "fn changed() {}\n");
    let file = root.join(".rusty/kg/graph.redb");
    let original = fs::read(&file).unwrap();
    fs::write(
        root.join(".rusty/objects/blobs")
            .join(hex::encode(Sha256::digest(text))),
        "corrupt",
    )
    .unwrap();
    assert!(query(root, &["impact", "--staged", "-f", "json"], false).contains("Corrupt blob"));
    assert_eq!(fs::read(file).unwrap(), original);
}

#[test]
fn invalid_modes_and_over_budget_roots_fail_without_partial_output() {
    let repo = init_repo();
    let root = repo.path();
    stage(root, "a.rs", "fn one() {}\nfn two() {}\n");
    commit(root, "base");
    for args in [
        &["impact"][..],
        &["impact", "one", "--staged"],
        &["impact", "--staged", "--all"],
        &["impact", "--commit", "HEAD", "--pick", "one"],
        &["impact", "--commit", "HEAD", "--staged"],
        &["impact", "--between", "HEAD", "HEAD", "--commit", "HEAD"],
        &["impact", "--between", "HEAD"],
        &["impact", "--between", "HEAD", "bad"],
        &["impact", "--commit", "HEAD", "-n", "1"],
        &["impact", "--staged", "-f", "dot"],
    ] {
        query(root, args, false);
    }
    assert!(query(root, &["impact", "one"], true).contains("IMPACT"));
}

#[test]
fn filtered_callchain_finds_longer_route_and_respects_endpoints() {
    let repo = init_repo();
    let root = repo.path();
    stage(
        root,
        "src/main.rs",
        "fn entry() { fast(); slow(); }\nfn finish() {}\n",
    );
    stage(root, "src2/fast.rs", "fn fast() { finish(); }\n");
    stage(
        root,
        "src/slow.rs",
        "fn slow() { next_step(); }\nfn next_step() { slow(); finish(); }\n",
    );
    commit(root, "routes");
    let chain = |args: &[&str], ok| {
        query(
            root,
            &[
                &[
                    "callchain",
                    "--from",
                    "entry",
                    "--to",
                    "finish",
                    "--view",
                    "named",
                ][..],
                args,
            ]
            .concat(),
            ok,
        )
    };
    assert!(chain(&[], true).contains("fast"));
    for args in [
        &["--module", "src"][..],
        &["--exclude", "src2"],
        &["--exclude-path", "src2/fast.rs"],
        &["--module", "src/main", "--module", "src/slow"],
    ] {
        let out = chain(args, true);
        assert!(out.contains("next_step") && !out.contains("fast"), "{out}");
    }
    for args in [
        &["--exclude", "src2", "--max-depth", "2"][..],
        &["--exclude", "src2", "--exclude", "src/slow.rs"],
        &["--module", "src2"],
        &["--exclude", "../bad"],
        &["--module", "/tmp"],
    ] {
        chain(args, false);
    }
}
