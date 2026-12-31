use super::*;
use serde_json::Value;

fn run(root: &Path, args: &[&str]) -> Vec<u8> {
    let out = run_rusty_output(root, args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
fn status(root: &Path) -> Value {
    serde_json::from_slice(&run(root, &["graph", "status", "--json"])).unwrap()
}
fn history() -> TempDir {
    let repo = init_repo();
    let root = repo.path();
    for name in ["older_symbol", "current_symbol"] {
        write_file(root, "lib.rs", &format!("pub fn {name}() {{}}\n"));
        add_file(root, "lib.rs");
        commit(root, name);
    }
    write_file(root, "lib.rs", "pub fn staged_symbol() {}\n");
    add_file(root, "lib.rs");
    write_file(root, "lib.rs", "pub fn dirty_symbol() {}\n");
    repo
}
fn checkout(root: &Path) -> Vec<Vec<u8>> {
    [
        "lib.rs",
        ".rusty/HEAD",
        ".rusty/index",
        ".rusty/refs/heads/main",
    ]
    .iter()
    .map(|p| fs::read(root.join(p)).unwrap())
    .collect()
}
fn graph(root: &Path) -> Vec<u8> {
    fs::read(root.join(STORE_DIR).join("graph.redb")).unwrap()
}
fn active_contains(root: &Path, name: &str) {
    let bytes = run(root, &["graph", "export"]);
    assert!(String::from_utf8_lossy(&bytes).contains(name));
}

#[test]
fn explicit_index_distinguishes_worktree_head_and_history() {
    let repo = history();
    let root = repo.path();
    let original = checkout(root);
    let head = status(root)["head"].clone();
    for args in [&["graph", "index"][..], &["graph", "index", "--worktree"]] {
        run(root, args);
        let report = status(root);
        assert_eq!(report["freshness"], "worktree");
        assert_eq!(report["snapshot_kind"], "worktree");
        assert_eq!(report["stale"], true);
        active_contains(root, "dirty_symbol");
    }
    run(root, &["graph", "index", "--rev", "HEAD^"]);
    let older = status(root);
    assert_eq!(older["snapshot_kind"], "committed");
    assert_eq!(older["freshness"], "different_commit");
    assert_eq!(older["head"], head);
    assert_ne!(older["last_commit"], head);
    active_contains(root, "older_symbol");
    assert!(
        !run_rusty_output(root, &["graph", "verify"])
            .status
            .success()
    );
    run(root, &["graph", "index", "--commit", "HEAD"]);
    let current = status(root);
    assert_eq!(current["freshness"], "synced");
    assert_eq!(current["last_commit"], head);
    active_contains(root, "current_symbol");
    run(root, &["graph", "verify"]);
    assert_eq!(checkout(root), original);
}

#[test]
fn revision_export_uses_committed_inputs_and_preserves_active_store() {
    let repo = history();
    let root = repo.path();
    run(root, &["graph", "index"]);
    let original = checkout(root);
    let before = graph(root);
    let active = status(root);
    write_file(root, ".kgignore", "lib.rs\n");
    for (rev, wanted, other) in [
        ("HEAD^", "older_symbol", "current_symbol"),
        ("HEAD", "current_symbol", "older_symbol"),
    ] {
        let bytes = run(root, &["graph", "export", "--rev", rev]);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains(wanted), "{text}");
        for unwanted in [other, "dirty_symbol", "staged_symbol"] {
            assert!(!text.contains(unwanted));
        }
    }
    assert_eq!(before, graph(root));
    assert_eq!(status(root), active);
    assert_eq!(checkout(root), original);
}

#[test]
fn isolated_export_needs_no_active_store() {
    let repo = TempDir::new().unwrap();
    let root = repo.path();
    run(root, &["--no-graph", "init"]);
    write_file(root, "lib.rs", "pub fn standalone() {}\n");
    run(root, &["--no-graph", "add", "lib.rs"]);
    run(root, &["--no-graph", "commit", "-m", "base"]);
    fs::remove_file(root.join("lib.rs")).unwrap();
    run(
        root,
        &["graph", "export", "--rev", "HEAD", "-o", "saved.json"],
    );
    assert!(
        fs::read_to_string(root.join("saved.json"))
            .unwrap()
            .contains("standalone")
    );
    assert!(!root.join(STORE_DIR).exists());
    assert!(!root.join("lib.rs").exists());
}

#[test]
fn file_export_matches_stdout_with_formats_filters_and_limits() {
    let repo = history();
    let root = repo.path();
    let sub = root.join("reports");
    fs::create_dir(&sub).unwrap();
    for format in ["json", "compact", "llm", "mermaid", "dot", "markdown"] {
        let mut args = vec![
            "graph",
            "export",
            "-f",
            format,
            "--edges",
            "calls",
            "--max-nodes",
            "5",
            "--max-edges",
            "2",
        ];
        if matches!(format, "json" | "dot") {
            args.extend(["--rev", "HEAD^"]);
        }
        let expected = run(root, &args);
        assert!(!expected.is_empty());
        args.extend(["--output", format]);
        assert!(run(&sub, &args).is_empty());
        assert_eq!(fs::read(sub.join(format)).unwrap(), expected);
    }
    assert_eq!(fs::read_dir(sub).unwrap().count(), 6);
}

#[test]
fn corrupt_historical_blob_never_publishes_or_falls_back() {
    use sha2::{Digest, Sha256};
    let repo = history();
    let root = repo.path();
    let original = checkout(root);
    let before = graph(root);
    let id = hex::encode(Sha256::digest(b"pub fn older_symbol() {}\n"));
    let blob = root.join(".rusty/objects/blobs").join(id);
    assert!(blob.is_file());
    fs::write(blob, "corrupt").unwrap();
    for args in [
        &["graph", "index", "--rev", "HEAD^"][..],
        &["graph", "export", "--rev", "HEAD^", "-o", "out.json"],
    ] {
        let out = run_rusty_output(root, args);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("Corrupt blob"),
            "{out:?}"
        );
        assert_eq!(before, graph(root));
        assert_eq!(checkout(root), original);
        assert!(!root.join("out.json").exists());
    }
}

#[test]
fn invalid_inputs_preserve_graph_and_existing_outputs() {
    let repo = history();
    let root = repo.path();
    let before = graph(root);
    write_file(root, "keep.json", "preserve");
    for args in [
        &["graph", "index", "--rev", "missing"][..],
        &["graph", "index", "--rev", "HEAD", "--worktree"],
        &["graph", "index", "--rev", "HEAD", "--no-ignore"],
        &["graph", "export", "--rev", "missing", "-o", "out.json"],
        &["graph", "export", "-o", "keep.json"],
        &["graph", "export", "-o", ".rusty/refs/heads/new"],
        &["graph", "export", "-o", ".rusty/kg/other"],
        &["graph", "export", "-o", "missing/out.json"],
        &["graph", "export", "-o", "out.json", "--edges", "bogus"],
    ] {
        let out = run_rusty_output(root, args);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{args:?}: {out:?}"
        );
    }
    assert_eq!(before, graph(root));
    assert_eq!(fs::read(root.join("keep.json")).unwrap(), b"preserve");
    for path in [
        "out.json",
        ".rusty/refs/heads/new",
        ".rusty/kg/other",
        "missing",
    ] {
        assert!(!root.join(path).exists());
    }
    fs::remove_file(root.join("lib.rs")).unwrap();
    assert!(
        !run_rusty_output(root, &["graph", "export", "-o", "lib.rs"])
            .status
            .success()
    );
    assert!(!root.join("lib.rs").exists());
}

#[cfg(unix)]
#[test]
fn custom_store_and_redirected_outputs_are_protected() {
    use std::os::unix::fs::symlink;
    let repo = history();
    let root = repo.path();
    run(root, &["config", "kg.store_dir", "cache/graph"]);
    run(root, &["graph", "index", "--rev", "HEAD"]);
    symlink("cache/graph", root.join("alias")).unwrap();
    symlink(".rusty", root.join("metadata")).unwrap();
    symlink("new", root.join("redirect")).unwrap();
    for path in [
        "cache/graph/report",
        "alias/report",
        "metadata/report",
        "redirect",
    ] {
        let out = run_rusty_output(root, &["graph", "export", "-o", path]);
        assert!(!out.status.success(), "{path}");
    }
    assert!(!root.join("new").exists());
    assert!(!root.join("cache/graph/report").exists());
    assert!(!root.join(".rusty/report").exists());
}
