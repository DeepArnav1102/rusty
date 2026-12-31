use super::*;
use serde_json::Value;

fn report(root: &Path, command: &str, preview: bool, success: bool) -> Value {
    let mut args = vec!["graph", command, "--json"];
    if preview {
        args.push("--dry-run");
    }
    let out = run_rusty_output(root, &args);
    assert_eq!(out.status.success(), success, "{args:?}: {out:?}");
    let result: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(result["operation"], command);
    assert_eq!(result["available"], cfg!(feature = "knowledge-graph"));
    assert_eq!(result["dry_run"], preview);
    assert_eq!(result["ok"], success);
    if success {
        assert_eq!(result.get("error"), Some(&Value::Null));
    } else {
        assert!(!result["error"].as_str().unwrap().is_empty());
    }
    result
}

#[test]
fn missing_or_unavailable_graph_returns_json_without_initializing() {
    let repo = TempDir::new().unwrap();
    assert_rusty_ok(repo.path(), &["--no-graph", "init"], "init");
    for (command, preview) in [("verify", false), ("recover", true), ("recover", false)] {
        let result = report(repo.path(), command, preview, false);
        let reason = if cfg!(feature = "knowledge-graph") {
            "not initialized"
        } else {
            "unavailable"
        };
        assert!(
            result["error"].as_str().unwrap().contains(reason),
            "{result}"
        );
        assert!(!repo.path().join(STORE_DIR).exists());
    }
}

#[cfg(feature = "knowledge-graph")]
mod enabled {
    use super::*;
    fn setup() -> TempDir {
        let repo = init_repo();
        write_file(repo.path(), "lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "lib.rs");
        commit(repo.path(), "base");
        repo
    }
    fn snapshot(root: &Path) -> std::collections::BTreeMap<std::ffi::OsString, Vec<u8>> {
        fs::read_dir(root.join(STORE_DIR))
            .unwrap()
            .map(|entry| {
                let e = entry.unwrap();
                (e.file_name(), fs::read(e.path()).unwrap())
            })
            .collect()
    }
    #[test]
    fn verify_separates_committed_coverage_from_corruption() {
        let repo = setup();
        let root = repo.path();
        let good = report(root, "verify", false, true);
        assert_eq!(good["stale"], false);
        assert_eq!(good["head"], good["last_commit"]);
        assert!(good["records"]["nodes"].as_u64().unwrap() > 0);
        assert_eq!(good["records"]["files"], 1);
        assert_rusty_ok(root, &["graph", "index"], "worktree");
        let stale = report(root, "verify", false, false);
        assert_eq!(stale["stale"], true);
        assert!(stale["records"].is_object());
        assert!(stale["error"].as_str().unwrap().contains("coverage"));
        let path = root.join(STORE_DIR).join("graph.redb");
        fs::write(&path, b"broken").unwrap();
        let corrupt = report(root, "verify", false, false);
        assert!(corrupt.get("records").is_none());
        assert_eq!(fs::read(path).unwrap(), b"broken");
    }
    #[test]
    fn preview_and_execution_agree_on_backup_and_previous_generation() {
        for previous in [false, true] {
            let repo = setup();
            let root = repo.path();
            let path = root.join(STORE_DIR).join("graph.redb");
            let before = report(root, "verify", false, true);
            if previous {
                assert_rusty_ok(root, &["graph", "rebuild"], "retain previous");
            } else {
                assert_rusty_ok(root, &["graph", "backup"], "backup");
                fs::write(path.with_extension("redb.previous"), b"bad previous").unwrap();
            }
            let source = path.with_extension(if previous {
                "redb.previous"
            } else {
                "redb.backup"
            });
            let original = fs::read(&source).unwrap();
            fs::write(&path, b"broken").unwrap();
            let untouched = snapshot(root);
            let plan = report(root, "recover", true, true);
            assert_eq!(plan["source"], source.to_str().unwrap());
            assert_eq!(plan["records"], before["records"]);
            assert_eq!(plan["last_commit"], before["head"]);
            assert_eq!(plan["restored"], false);
            let text = run_rusty_output(root, &["graph", "recover", "--preview"]);
            assert!(
                text.status.success()
                    && String::from_utf8_lossy(&text.stdout).contains("Would recover")
            );
            assert_eq!(snapshot(root), untouched);
            let actual = report(root, "recover", false, true);
            assert_eq!(actual["source"], plan["source"]);
            assert_eq!(actual["restored"], true);
            assert_eq!(fs::read(&source).unwrap(), original);
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(
                fs::read(path.with_extension("redb.bak")).unwrap(),
                b"broken"
            );
            assert_eq!(report(root, "verify", false, true), before);
        }
    }
    #[test]
    fn missing_and_invalid_backups_do_not_replace_live_graph() {
        let repo = setup();
        let root = repo.path();
        let path = root.join(STORE_DIR).join("graph.redb");
        let previous = path.with_extension("redb.previous");
        if previous.exists() {
            fs::remove_file(&previous).unwrap();
        }
        for invalid in [false, true] {
            if invalid {
                fs::copy(&path, &previous).unwrap();
                fs::write(path.with_extension("redb.backup"), b"invalid backup").unwrap();
            }
            let untouched = snapshot(root);
            for dry in [true, false] {
                let result = report(root, "recover", dry, false);
                if invalid {
                    assert_eq!(
                        result["source"],
                        path.with_extension("redb.backup").to_str().unwrap()
                    );
                }
                let reason = if invalid {
                    "graph.redb.backup"
                } else {
                    "no graph backup"
                };
                assert!(
                    result["error"].as_str().unwrap().contains(reason),
                    "{result}"
                );
                assert_eq!(snapshot(root), untouched);
            }
        }
        report(root, "verify", false, true);
    }
    #[test]
    fn recovery_rechecks_source_after_preview_and_respects_repository_lock() {
        let repo = setup();
        let root = repo.path();
        assert_rusty_ok(root, &["graph", "backup"], "backup");
        let untouched = snapshot(root);
        let lock = root.join(".rusty/lock");
        fs::write(&lock, std::process::id().to_string()).unwrap();
        report(root, "recover", true, true);
        report(root, "recover", false, false);
        assert_eq!(snapshot(root), untouched);
        fs::remove_file(lock).unwrap();
        let path = root.join(STORE_DIR).join("graph.redb");
        fs::write(path.with_extension("redb.backup"), b"changed").unwrap();
        report(root, "recover", false, false);
        report(root, "verify", false, true);
    }
    #[cfg(unix)]
    #[test]
    fn preview_preserves_permissions_and_rejects_redirected_live_database() {
        use std::os::unix::fs::PermissionsExt;
        let repo = setup();
        let root = repo.path();
        assert_rusty_ok(root, &["graph", "backup"], "backup");
        let dir = root.join(STORE_DIR);
        let manifest = dir.join("manifest.json");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).unwrap();
        fs::set_permissions(&manifest, fs::Permissions::from_mode(0o640)).unwrap();
        report(root, "recover", true, true);
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o750
        );
        assert_eq!(
            fs::metadata(&manifest).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let live = dir.join("graph.redb");
        fs::remove_file(&live).unwrap();
        std::os::unix::fs::symlink("graph.redb.backup", &live).unwrap();
        report(root, "verify", false, false);
        report(root, "recover", true, false);
        report(root, "recover", false, false);
        assert!(live.is_symlink());
    }

    #[test]
    fn older_backup_recovers_records_but_fails_current_coverage() {
        let repo = setup();
        let root = repo.path();
        let old = report(root, "verify", false, true);
        assert_rusty_ok(root, &["graph", "backup"], "backup");
        write_file(root, "lib.rs", "pub fn newer() {}\n");
        add_file(root, "lib.rs");
        commit(root, "newer");
        let current = report(root, "verify", false, true);
        assert_ne!(current["head"], old["head"]);
        assert_eq!(
            report(root, "recover", true, true)["last_commit"],
            old["head"]
        );
        assert_eq!(report(root, "verify", false, true), current);
        report(root, "recover", false, true);
        let stale = report(root, "verify", false, false);
        assert_eq!(stale["stale"], true);
        assert_eq!(stale["head"], current["head"]);
        assert_eq!(stale["last_commit"], old["head"]);
        assert_eq!(
            fs::read_to_string(root.join("lib.rs")).unwrap(),
            "pub fn newer() {}\n"
        );
    }

    #[test]
    fn invalid_manifest_and_disabled_graph_refuse_diagnostics_without_changes() {
        let repo = setup();
        let root = repo.path();
        assert_rusty_ok(root, &["graph", "backup"], "backup");
        let manifest = root.join(STORE_DIR).join("manifest.json");
        for reason in ["disabled", "corrupted manifest", "missing manifest"] {
            match reason {
                "disabled" => set_kg_config(root, Some(r#"{"enabled":false}"#)),
                "corrupted manifest" => {
                    set_kg_config(root, Some(r#"{"enabled":true}"#));
                    fs::write(&manifest, b"{").unwrap();
                }
                _ => fs::remove_file(&manifest).unwrap(),
            }
            let before = snapshot(root);
            for (op, dry) in [("verify", false), ("recover", true), ("recover", false)] {
                let result = report(root, op, dry, false);
                assert!(
                    result["error"].as_str().unwrap().contains(reason),
                    "{result}"
                );
                assert_eq!(snapshot(root), before);
            }
        }
    }

    #[test]
    fn recovery_fails_while_store_writer_is_active() {
        let repo = setup();
        let root = repo.path();
        assert_rusty_ok(root, &["graph", "backup"], "backup");
        let writer = kg::Engine::open_with_config(
            root,
            kg::EngineConfig {
                store_dir: STORE_DIR.into(),
                ..Default::default()
            },
        )
        .unwrap();
        for dry in [true, false] {
            let result = report(root, "recover", dry, false);
            assert!(
                result["error"].as_str().unwrap().contains("busy"),
                "{result}"
            );
        }
        drop(writer);
        report(root, "verify", false, true);
    }

    #[cfg(unix)]
    #[test]
    fn recovery_refuses_symlink_sources_including_dangling_links() {
        let repo = setup();
        let root = repo.path();
        let path = root.join(STORE_DIR).join("graph.redb");
        let backup = path.with_extension("redb.backup");
        fs::copy(&path, path.with_extension("redb.previous")).unwrap();
        for target in [&path, &root.join("missing")] {
            std::os::unix::fs::symlink(target, &backup).unwrap();
            for dry in [true, false] {
                let result = report(root, "recover", dry, false);
                assert!(result["error"].as_str().unwrap().contains("regular file"));
            }
            fs::remove_file(&backup).unwrap();
        }
        assert!(!path.with_extension("redb.bak").exists());
    }
}
