use super::{Repo, Value, fs, json};

#[test]
fn disabled_or_unavailable_status_is_one_json_document() {
    let r = Repo::new();
    for stats in [false, true] {
        let mut args = vec!["graph", "status", "--json"];
        if stats {
            args.push("--stats");
        }
        let out = r.command(&args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut expected = json!({"available":cfg!(feature="knowledge-graph"),"enabled":false,"active":false,"stale":false});
        if stats {
            expected["stats"] = Value::Null;
        }
        assert_eq!(report, expected);
    }
    assert!(!r.root.join(".rusty/kg").exists());
}

#[cfg(feature = "knowledge-graph")]
#[test]
fn missing_status_does_not_initialize_the_store() {
    let r = Repo::new();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&r.root)
        .env("HOME", &r.home)
        .env("USERPROFILE", &r.home)
        .env("RUSTY_KG", "1")
        .env_remove("RUSTY_KG_STORE_DIR")
        .args(["graph", "status", "--stats", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["available"], true);
    assert_eq!(report["enabled"], true);
    assert_eq!(report["active"], false);
    assert_eq!(report["stale"], false);
    assert_eq!(report.get("stats"), Some(&Value::Null));
    assert!(!r.root.join(".rusty/kg").exists());
}

#[test]
fn invalid_settings_leave_both_scopes_byte_identical() {
    let r = Repo::new();
    for (scope, path) in [
        ("--local", r.root.join(".rusty/config")),
        ("--global", r.home.join(".rustyconfig")),
    ] {
        r.run(&["config", scope, "kg.enabled", "true"]);
        let before = fs::read(&path).unwrap();
        for (key, value) in [
            ("kg.enabeld", "true"),
            ("kg.enabled", "1"),
            ("kg.required", "yes"),
            ("kg.semantic_check", "always"),
            ("kg.semantic_check_threshold", "huge"),
            ("kg.max_impact_depth", "0"),
            ("kg.max_impact_depth", "33"),
            ("kg.max_impact_nodes", "0"),
            ("kg.max_impact_nodes", "5001"),
            ("kg.max_impact_nodes", "1.5"),
            ("kg.ignore_files", r#"["../x"]"#),
            ("kg.ignore_files", r#"["good",false]"#),
            ("kg.store_dir", "../outside"),
            ("kg.store_dir", "."),
            ("kg.store_dir", "/tmp/kg"),
            ("kg.store_dir", ".rusty/refs/x"),
            ("kg.store_dir", ".rusty/MERGE_STATE"),
            ("kg.store_dir", " "),
            ("kg.ignore_files", r#"[" "]"#),
            ("kg.store_dir", ".git/store"),
            ("kg.store_dir", "cache/../kg"),
        ] {
            r.refuse(&["config", scope, key, value], "Invalid");
            assert_eq!(fs::read(&path).unwrap(), before, "{scope} {key} {value}");
        }
    }
}

#[test]
fn valid_settings_round_trip_with_local_precedence() {
    let r = Repo::new();
    r.run(&["config", "--global", "kg.max_impact_nodes", "1"]);
    for (key, value) in [
        ("kg.max_impact_depth", "1"),
        ("kg.max_impact_depth", "32"),
        ("kg.max_impact_nodes", "5000"),
        ("kg.semantic_check", "strict"),
        ("kg.semantic_check_threshold", "critical"),
        ("kg.store_dir", ".rusty/custom"),
        ("kg.ignore_files", r#"[".kgignore","custom"]"#),
        ("kg.required", "false"),
    ] {
        r.run(&["config", key, value]);
        let out = r.command(&["config", key]);
        assert!(out.status.success());
        assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), value);
    }
    r.run(&["config", "--unset", "kg.max_impact_nodes"]);
    assert_eq!(r.command(&["config", "kg.max_impact_nodes"]).stdout, b"1\n");
    assert!(!r.root.join(".rusty/custom").exists());
}

#[test]
fn local_store_rejects_tracked_paths_files_and_symlinks() {
    let r = Repo::new();
    r.stage("src/lib.rs", "tracked");
    r.put("file", "plain");
    r.run(&["config", "kg.store_dir", "cache/graph"]);
    let before = r.read(".rusty/config");
    for path in ["src", "src/lib.rs/graph", "file", "file/cache"] {
        r.refuse(&["config", "kg.store_dir", path], "Invalid");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&r.home, r.root.join("escape")).unwrap();
        r.refuse(&["config", "kg.store_dir", "escape/graph"], "Invalid");
    }
    assert_eq!(r.read(".rusty/config"), before);
}
