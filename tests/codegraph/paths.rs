use super::*;
use serde_json::Value;
#[cfg(feature = "knowledge-graph")]
use serde_json::json;

fn edit(root: &Path, op: &str, args: &[&str], success: bool) -> Value {
    let out = run_rusty_output(root, &[&["graph", op, "--json"][..], args].concat());
    assert_eq!(out.status.success(), success, "{op} {args:?}: {out:?}");
    let value: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(value["operation"], op);
    assert_eq!(value["ok"], success);
    if !success {
        assert!(!value["error"].as_str().unwrap().is_empty());
    }
    value
}

#[test]
fn preview_never_creates_store() {
    let repo = TempDir::new().unwrap();
    let root = repo.path();
    assert_rusty_ok(root, &["--no-graph", "init"], "init");
    write_file(root, "src/a.rs", "fn a() {}\n");
    for op in ["update", "remove"] {
        let preview = edit(
            root,
            op,
            &["--dry-run", "src"],
            cfg!(feature = "knowledge-graph"),
        );
        assert_eq!(preview["dry_run"], true);
        if cfg!(feature = "knowledge-graph") {
            assert_eq!(preview["changed"], if op == "update" { 1 } else { 0 });
            assert_eq!(preview["applied"], 0);
        } else {
            assert!(preview["error"].as_str().unwrap().contains("unavailable"));
        }
        assert!(!root.join(STORE_DIR).exists());
    }
}

#[cfg(feature = "knowledge-graph")]
mod enabled {
    use super::*;
    use std::collections::BTreeMap;

    fn snapshot(root: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
        fs::read_dir(root.join(STORE_DIR))
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name(), fs::read(e.path()).unwrap())
            })
            .collect()
    }
    fn indexed(root: &Path) -> Vec<String> {
        let engine = kg::Engine::open_readonly(
            root,
            kg::EngineConfig {
                store_dir: STORE_DIR.into(),
                ..Default::default()
            },
        )
        .unwrap();
        engine.store().verify().unwrap();
        engine
            .store()
            .file_manifest()
            .unwrap()
            .into_keys()
            .collect()
    }
    fn sources(root: &Path) {
        for path in ["src/a.rs", "src/deep/b.rs", "src2/c.rs"] {
            write_file(root, path, "pub fn original() {}\n");
        }
    }
    #[test]
    fn directory_plan_is_sorted_deduplicated_and_matches_execution() {
        let repo = init_repo();
        let root = repo.path();
        sources(root);
        let before = snapshot(root);
        let preview = edit(
            root,
            "update",
            &["--preview", "src/deep", "src", "src/a.rs", "src"],
            true,
        );
        assert_eq!(snapshot(root), before);
        assert_eq!(
            preview["files"],
            json!([{"path":"src/a.rs","status":"updated"},{"path":"src/deep/b.rs","status":"updated"}])
        );
        let absolute = root.join("src");
        let actual = edit(
            &absolute,
            "update",
            &[".", absolute.to_str().unwrap(), "deep/b.rs"],
            true,
        );
        assert_eq!(actual["summary"], preview["summary"]);
        assert_eq!(actual["applied"], 2);
        assert!(actual["files"][0]["nodes_written"].as_u64().unwrap() > 0);
        assert_eq!(indexed(root), ["src/a.rs", "src/deep/b.rs"]);
        write_file(root, "src/a.rs", "fn modified() {}\n");
        let preview = edit(root, "update", &["-n", "src"], true);
        assert_eq!(preview["summary"]["updated"], 1);
        assert_eq!(preview["summary"]["unchanged"], 1);
        let actual = edit(root, "update", &["src"], true);
        assert_eq!(actual["summary"], preview["summary"]);
        let forced = edit(root, "update", &["--force", "src", "--dry-run"], true);
        assert_eq!(forced["changed"], 2);
        assert_eq!(
            edit(root, "update", &["src", "-f"], true)["summary"],
            forced["summary"]
        );
    }

    #[test]
    fn unchanged_update_and_unmatched_removal_preserve_commit_coverage() {
        let repo = init_repo();
        let root = repo.path();
        write_file(root, "src/a.rs", "pub fn a() {}\n");
        add_file(root, "src/a.rs");
        commit(root, "base");
        let before = snapshot(root);
        assert_eq!(
            edit(root, "update", &["src"], true)["summary"]["unchanged"],
            1
        );
        assert_eq!(
            edit(root, "remove", &["absent"], true)["summary"]["missing"],
            1
        );
        assert_eq!(before, snapshot(root));
        assert_rusty_ok(root, &["graph", "verify"], "still fresh");
    }

    #[test]
    fn remove_uses_index_for_deleted_directories_and_preserves_sources() {
        let repo = init_repo();
        let root = repo.path();
        sources(root);
        edit(root, "update", &["."], true);
        assert_eq!(indexed(root).len(), 3);
        fs::remove_dir_all(root.join("src/deep")).unwrap();
        let before = snapshot(root);
        let plan = edit(root, "remove", &["src/deep", "-n"], true);
        assert_eq!(
            plan["files"],
            json!([{"path":"src/deep/b.rs","status":"removed"}])
        );
        assert_eq!(snapshot(root), before);
        assert_eq!(
            edit(root, "remove", &["src/deep"], true)["summary"],
            plan["summary"]
        );
        let actual = edit(root, "remove", &["src", "src/a.rs"], true);
        assert_eq!(actual["applied"], 1);
        assert_eq!(indexed(root), ["src2/c.rs"]);
        assert_eq!(
            fs::read(root.join("src/a.rs")).unwrap(),
            b"pub fn original() {}\n"
        );
        assert_eq!(edit(root, "remove", &["."], true)["applied"], 1);
        assert!(indexed(root).is_empty());
        assert!(root.join("src2/c.rs").exists());
    }

    #[test]
    fn discovery_honors_ancestor_ignores_and_prunes_other_repositories() {
        let repo = init_repo();
        let root = repo.path();
        write_file(root, ".rustyignore", "src/ignored.rs\n");
        write_file(root, "src/.kgignore", "hidden.rs\n");
        write_file(root, "src/nested/.git", "gitdir: elsewhere\n");
        write_file(root, "src/child/.rusty/format", "rusty-v1\n");
        for file in [
            "ok.rs",
            "ignored.rs",
            "hidden.rs",
            "target/skip.rs",
            "nested/n.rs",
            "child/c.rs",
            "notes.txt",
        ] {
            write_file(root, &format!("src/{file}"), "fn x() {}\n");
        }
        let plan = edit(root, "update", &["src", "-nf"], true);
        assert_eq!(plan["total"], 1, "{plan}");
        assert_eq!(plan["files"][0]["path"], "src/ok.rs");
        edit(root, "update", &["src"], true);
        assert_eq!(indexed(root), ["src/ok.rs"]);
        for path in ["src/nested", "src/child/c.rs", ".rusty", "../escape"] {
            for op in ["update", "remove"] {
                edit(root, op, &[path], false);
            }
        }
    }

    #[test]
    fn invalid_batch_keeps_original_database() {
        let repo = init_repo();
        let root = repo.path();
        sources(root);
        edit(root, "update", &["src"], true);
        let before = snapshot(root);
        write_file(root, "src/a.rs", "fn changed() {}\n");
        fs::write(root.join("src/z.rs"), [0xff]).unwrap();
        for args in [
            &["src"][..],
            &["src/a.rs", "missing"],
            &["src/a.rs", "src/z.rs", "--dry-run"],
        ] {
            edit(root, "update", args, false);
            assert_eq!(snapshot(root), before);
        }
        let out = run_rusty_output(root, &["graph", "update", "--dry-run", "src/a.rs"]);
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("dry run"));
        assert_eq!(snapshot(root), before);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_custom_graph_store_are_excluded() {
        let repo = init_repo();
        let root = repo.path();
        assert_rusty_ok(root, &["config", "kg.store_dir", "src/cache"], "store");
        write_file(root, "src/a.rs", "pub fn save() {}\n");
        edit(root, "update", &["src"], true);
        write_file(root, "src/cache/hidden.rs", "fn skip() {}\n");
        std::os::unix::fs::symlink(root, root.join("src/loop")).unwrap();
        std::os::unix::fs::symlink("a.rs", root.join("src/link.rs")).unwrap();
        assert_eq!(edit(root, "update", &["src", "-n"], true)["total"], 1);
        for path in ["src/cache", "src/link.rs", "src/loop/src/a.rs"] {
            for op in ["update", "remove"] {
                edit(root, op, &[path], false);
            }
        }
    }
}
