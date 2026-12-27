use std::{fs, process::Command};

#[test]
fn caller_locations_require_syntax_and_unambiguous_lines() {
    let repo = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kg"))
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    fs::write(
        repo.path().join("tests.rs"),
        concat!(
            "fn target() {}\n",
            "mod tests { fn ordinary() { target(); } }\n",
            "#[cfg(any(test, unix))] fn conditional() { target(); }\n",
            "#[test] #[ignore] fn check() { target(); target(); }\n",
            "#[cfg ( test )] // helper functions are test-only too\n",
            "mod fixtures {\n",
            "    fn prepare() { target(); }\n",
            "    fn one() { target(); } fn two() { target(); }\n",
            "}\n",
            "fn production() { target(); }\n",
        ),
    )
    .unwrap();
    run(&["index"]);
    let callers = |extra: &[&str]| run(&[&["query", "callers", "target"][..], extra].concat());
    let named = callers(&[]);
    assert_eq!(named, callers(&["--tests", "named"]));
    assert!(named.contains("4 check,7 fixtures::prepare"), "{named}");
    // Unindexed changes cannot change which declarations are collapsed.
    fs::write(repo.path().join("tests.rs"), "").unwrap();
    let short = callers(&["--tests", "locations"]);
    let (named, rest) = short
        .split_once("tests (locations only) --snapshot ")
        .unwrap();
    assert_eq!(
        named,
        "tests.rs:2 tests::ordinary,3 conditional,8 fixtures::one,8 fixtures::two,10 production\n"
    );
    let (snapshot, lines) = rest.split_once('\n').unwrap();
    assert_eq!(lines, "tests.rs:4,7\n");
    assert_eq!(
        callers(&[
            "--snapshot",
            snapshot,
            "--expand",
            "tests.rs:7",
            "--expand",
            "tests.rs:4"
        ]),
        "tests.rs:4 check,7 fixtures::prepare\n"
    );
    assert!(callers(&["--tests", "locations", "--max-nodes", "3"]).ends_with("[truncated]\n"));
}

#[test]
fn caller_expansion_rejects_invalid_entries_other_roots_and_changed_graphs() {
    let repo = tempfile::tempdir().unwrap();
    let mut engine = kg::Engine::open(repo.path()).unwrap();
    let source = "fn a() {}\nfn b() {}\n#[test] fn check() { a(); b(); }\nfn run() { a(); }";
    engine.update_file_content("lib.rs", source).unwrap();
    let first = engine.query_callers("a", 20, true, None, &[]).unwrap();
    let token = first
        .split_once("--snapshot ")
        .unwrap()
        .1
        .lines()
        .next()
        .unwrap();
    let good = "lib.rs:3".to_owned();
    let selected = std::slice::from_ref(&good);
    let expand = |engine: &kg::Engine, root, entries: &[String]| {
        engine.query_callers(root, 20, false, Some(token), entries)
    };
    assert_eq!(expand(&engine, "a", selected).unwrap(), "lib.rs:3 check\n");
    assert!(expand(&engine, "b", selected).is_err());
    assert!(expand(&engine, "a", &[good.clone(), "lib.rs:4".into()]).is_err());
    engine
        .update_file_content("other.rs", "fn unrelated() {}")
        .unwrap();
    assert!(
        expand(&engine, "a", selected)
            .unwrap_err()
            .to_string()
            .contains("stale")
    );
    engine
        .update_file_content("lib.rs", &source.replace("#[test] ", ""))
        .unwrap();
    assert_eq!(
        engine.query_callers("a", 20, true, None, &[]).unwrap(),
        "lib.rs:3 check,4 run\n"
    );
}

#[test]
fn named_paths_keep_branches_cycles_and_multiple_shortest_routes() {
    let repo = tempfile::tempdir().unwrap();
    fs::write(
        repo.path().join("lib.rs"),
        concat!(
            "fn start() { left(); right(); }\n",
            "fn left() { end(); }\n",
            "fn right() { end(); }\n",
            "fn end() { start(); }\n",
            "fn isolated() {}\n",
        ),
    )
    .unwrap();
    let kg = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kg"))
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let out = kg(args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    ok(&["index"]);
    let graph = ok(&[
        "query",
        "neighborhood",
        "start",
        "--edges",
        "calls",
        "--direction",
        "callees",
        "--depth",
        "3",
        "--view",
        "named",
    ]);
    assert_eq!(graph.matches(" -> ").count(), 5);
    for edge in [
        "start:1 -> left:2",
        "start:1 -> right:3",
        "left:2 -> end:4",
        "right:3 -> end:4",
        "end:4 -> start:1",
    ] {
        assert!(
            graph.lines().any(|line| line == format!("lib.rs: {edge}")),
            "{graph}"
        );
    }
    let chain = [
        "query",
        "callchain",
        "--from",
        "start",
        "--to",
        "end",
        "--view",
        "named",
    ];
    assert_eq!(
        ok(&[&chain[..], &["--max-paths", "2"]].concat()),
        "path 1: lib.rs: start:1 -> left:2 -> end:4\npath 2: lib.rs: start:1 -> right:3 -> end:4\n"
    );
    assert!(ok(&chain).ends_with("[truncated]\n"));
    let missing = kg(&[
        "query",
        "callchain",
        "--from",
        "start",
        "--to",
        "isolated",
        "--view",
        "named",
    ]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no call path"));
    assert_eq!(ok(&["query", "callers", "end"]), "lib.rs:2 left,3 right\n");
    assert_eq!(ok(&["query", "callers", "isolated"]), "no callers\n");
    assert_eq!(
        ok(&["query", "callers", "end", "--max-nodes", "1"]),
        "[truncated]\n"
    );
    assert_eq!(
        ok(&[
            "query", "impact", "left", "right", "--depth", "2", "--view", "named"
        ]),
        "lib.rs\ndirect:1 start\nindirect:4 end\n"
    );
}

#[test]
fn multi_root_impact_keeps_identity_and_shortest_depth_per_root() {
    use kg::{BlastRadiusOptions, Engine, QueryError};
    let repo = tempfile::tempdir().unwrap();
    for (file, text) in [
        (
            "a.rs",
            "fn save() {}\nfn log() {}\nfn mid() { log(); }\nfn shared() { save(); mid(); }\nfn outer() { shared(); }\nfn same() { save(); }",
        ),
        ("b.rs", "fn same() { log(); }"),
    ] {
        fs::write(repo.path().join(file), text).unwrap();
    }
    let mut engine = Engine::open(repo.path()).unwrap();
    engine.index_repository().unwrap();
    drop(engine);
    let engine = Engine::open_readonly(repo.path(), Default::default()).unwrap();
    let query = engine.query();
    let uri = |name| query.resolve_symbol(name).unwrap().uri;
    let request = |roots: &[&str], depth, cap| {
        query.blast_radius_many(
            roots,
            BlastRadiusOptions {
                max_depth: depth,
                max_nodes: cap,
                include_structural: false,
            },
        )
    };
    let report = request(&["save", &uri("save"), "log"], 3, 7).unwrap();
    assert!(!report.truncated);
    assert_eq!(report.roots.len(), 2);
    assert_eq!(
        report.render_named(false),
        "a.rs\ndirect:3 mid,4 shared,6 same\nindirect:5 outer\nb.rs\ndirect:1 same\n"
    );
    assert_eq!(report.attribution[&uri("shared")], [(0, 1), (1, 2)].into());
    assert_eq!(report.attribution[&uri("outer")], [(0, 2), (1, 3)].into());
    let shallow = request(&["save", "log"], 2, 7).unwrap();
    assert_eq!(shallow.attribution[&uri("outer")], [(0, 2)].into());
    let nested = request(&["save", "shared"], 2, 7).unwrap();
    assert_eq!(nested.attribution[&uri("outer")], [(0, 2), (1, 1)].into());
    assert!(!nested.attribution.contains_key(&uri("shared")));
    assert!(
        request(&["save", "log"], 3, 3)
            .unwrap()
            .render_named(false)
            .ends_with("[truncated]\n")
    );
    assert!(matches!(
        request(&["save", "log"], 3, 1),
        Err(QueryError::BudgetExceeded(_))
    ));
    assert!(matches!(
        request(&["save", "same"], 3, 7),
        Err(QueryError::AmbiguousSymbol { .. })
    ));
    assert!(matches!(
        request(&["save", "absent"], 3, 7),
        Err(QueryError::UnknownSymbol { .. })
    ));
    assert!(matches!(
        request(&[], 3, 7),
        Err(QueryError::InvalidOption { .. })
    ));
    assert!(!engine.graph_loaded());
}

#[test]
fn standalone_inventory_respects_cargo_targets_and_pages() {
    let repo = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kg"))
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for (file, content) in [
        (
            "Cargo.toml",
            r#"
            [package]
            name = "different-app"
            version = "0.1.0"
            autobins = false
            [[bin]]
            name = "cli"
            path = "tools/cli.rs"
            [lib]
            name = "core_app"
            path = "code/api.rs"
        "#,
        ),
        (
            "tools/cli.rs",
            "fn main() { core_app::dispatch(); }\nfn helper() { core_app::other(); }",
        ),
        ("code/api.rs", "pub fn dispatch() {}\npub fn other() {}"),
        ("src/main.rs", "fn main() {}"),
        ("examples/demo.rs", "fn main() {}"),
        ("tests/main.rs", "fn main() {}"),
        (
            "nested/Cargo.toml",
            "[package]\nname = 'nested'\nversion = '0.1.0'",
        ),
        ("nested/src/bin/tool/main.rs", "fn main() {}"),
        ("script.py", "def main(): pass"),
    ] {
        let path = repo.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    run(&["init"]);
    run(&["index"]);
    let args = [
        "query",
        "overview",
        "--view",
        "inventory",
        "--max-entries",
        "2",
    ];
    assert_eq!(
        run(&args),
        "rust:6 python:1\ncode/api.rs:1 dispatch\nnested/src/bin/tool/main.rs:1 main\n[more entries: --offset 2]\n"
    );
    let json = run(&[&args[..], &["--offset", "2", "--format", "json"]].concat());
    let report = &serde_json::from_str::<serde_json::Value>(&json).unwrap()["report"];
    assert_eq!(report["languages"]["rust"], 6);
    assert_eq!(
        report["entrypoints"],
        serde_json::json!([
            {"file_path": "tools/cli.rs", "start_line": 1, "name": "main"}
        ])
    );
    assert!(report["next_offset"].is_null());
    assert_eq!(
        run(&["query", "symbol", "dispatch"]),
        "code/api.rs:1:pub fn dispatch()\n"
    );
}
