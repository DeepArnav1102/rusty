//! Integration tests for the Rusty knowledge-graph integration.
//!
//! These tests drive the installed `rusty` binary via `env!("CARGO_BIN_EXE_rusty")`
//! and assert graph state through the `kg` library. Graph-specific tests are
//! gated on the `knowledge-graph` feature; under `--no-default-features` a
//! small VCS-only test still runs.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::TempDir;

const RUSTY: &str = env!("CARGO_BIN_EXE_rusty");
const STORE_DIR: &str = ".rusty/kg";

fn run_rusty(repo: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(RUSTY);
    cmd.current_dir(repo);
    cmd.args(args);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

fn run_rusty_output(repo: &Path, args: &[&str]) -> std::process::Output {
    run_rusty(repo, args).output().expect("failed to run rusty")
}

fn run_rusty_output_with_env(
    repo: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> std::process::Output {
    let mut cmd = run_rusty(repo, args);
    for (key, value) in env {
        cmd.env(key, value);
    }
    cmd.output().expect("failed to run rusty")
}

fn assert_rusty_ok(repo: &Path, args: &[&str], label: &str) {
    let out = run_rusty_output(repo, args);
    assert!(
        out.status.success(),
        "{label} failed (exit {}):\nstdout: {}\nstderr: {}",
        out.status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".to_string()),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn assert_rusty_err_output(out: &std::process::Output, label: &str) {
    assert!(
        !out.status.success(),
        "{label} unexpectedly succeeded (exit {:?}):\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn write_file(repo: &Path, rel: &str, content: &str) {
    let full = repo.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut f = fs::File::create(&full).unwrap();
    f.write_all(content.as_bytes()).unwrap();
}

fn init_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    assert_rusty_ok(dir.path(), &["init"], "rusty init");
    dir
}

fn add_file(repo: &Path, rel: &str) {
    assert_rusty_ok(repo, &["add", rel], &format!("rusty add {rel}"));
}

fn commit(repo: &Path, msg: &str) {
    assert_rusty_ok(
        repo,
        &["commit", "--message", msg],
        &format!("rusty commit {msg}"),
    );
}

fn branch(repo: &Path, name: &str) {
    assert_rusty_ok(repo, &["branch", name], &format!("rusty branch {name}"));
}

fn checkout(repo: &Path, branch: &str) {
    assert_rusty_ok(
        repo,
        &["checkout", branch],
        &format!("rusty checkout {branch}"),
    );
}

/// Writes `.rusty/config` with an optional `kg` object.
fn set_kg_config(repo: &Path, kg: Option<&str>) {
    let config = match kg {
        Some(kg_json) => format!("{{\n    \"remotes\": {{}},\n    \"kg\": {kg_json}\n}}\n"),
        None => "{\n    \"remotes\": {}\n}\n".to_string(),
    };
    fs::write(repo.join(".rusty").join("config"), config).unwrap();
}

// ---------------------------------------------------------------------------
// VCS-only test that runs without the knowledge-graph feature. Verifies that
// init/add/commit/checkout work and that `.rusty/kg` is not created.
#[cfg(not(feature = "knowledge-graph"))]
#[test]
fn vcs_commands_work_without_graph() {
    let repo = init_repo();
    write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
    add_file(repo.path(), "src/lib.rs");
    commit(repo.path(), "initial");

    branch(repo.path(), "feature");
    checkout(repo.path(), "feature");
    write_file(repo.path(), "src/lib.rs", "pub fn save(x: u32) {}\n");
    add_file(repo.path(), "src/lib.rs");
    commit(repo.path(), "feature change");
    checkout(repo.path(), "main");

    // VCS commands succeeded; graph store should not exist without the feature.
    assert!(!repo.path().join(STORE_DIR).is_dir());
}

// ---------------------------------------------------------------------------
// Without the feature, every `rusty graph` subcommand degrades to a clear
// "unavailable" error instead of panicking or silently doing nothing.
#[cfg(not(feature = "knowledge-graph"))]
#[test]
fn graph_commands_report_unavailable_without_feature() {
    let repo = init_repo();

    // `status` is informational: it reports the missing feature on stdout and
    // succeeds. Every mutating/querying subcommand fails with the same message.
    let status = run_rusty_output(repo.path(), &["graph", "status"]);
    assert!(
        status.status.success(),
        "graph status should succeed without the feature"
    );
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("unavailable in this build"),
        "graph status should report the feature as unavailable"
    );

    let cases: &[&[&str]] = &[
        &["graph", "init"],
        &["graph", "index"],
        &["graph", "update", "src/lib.rs"],
        &["graph", "remove", "src/lib.rs"],
        &["graph", "hook"],
        &["graph", "query", "overview"],
        &["graph", "export"],
    ];

    for args in cases {
        let out = run_rusty_output(repo.path(), args);
        assert_rusty_err_output(&out, &format!("rusty {}", args.join(" ")));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("unavailable in this build"),
            "`rusty {}` should report the feature as unavailable, got: {stderr}",
            args.join(" ")
        );
    }
}

// ---------------------------------------------------------------------------
// Graph-backed tests. Require the `knowledge-graph` feature.
#[cfg(feature = "knowledge-graph")]
mod graph_tests {
    use super::*;
    use std::path::PathBuf;

    use kg::{Engine, EngineConfig, status_kg_repository_with_store};

    /// The graph store is active at `.rusty/kg`.
    fn graph_active(repo: &Path) {
        match status_kg_repository_with_store(repo, Some(Path::new(STORE_DIR))) {
            Ok(kg::StatusOutcome::Active { kg_dir, .. }) => {
                assert!(kg_dir.join("manifest.json").is_file());
                assert!(kg_dir.join("graph.redb").is_file());
            }
            other => panic!("expected active graph, got {other:?}"),
        }
    }

    /// Returns the `last_commit` recorded by the graph, if any.
    fn last_commit(repo: &Path) -> Option<String> {
        let engine = Engine::open_with_config(
            repo,
            EngineConfig {
                store_dir: PathBuf::from(STORE_DIR),
                ..EngineConfig::default()
            },
        )
        .unwrap();
        engine.store().last_commit().unwrap()
    }

    /// True when the graph contains a node with the given name in the given file.
    fn graph_has_symbol(repo: &Path, file: &str, name: &str) -> bool {
        let engine = Engine::open_with_config(
            repo,
            EngineConfig {
                store_dir: PathBuf::from(STORE_DIR),
                ..EngineConfig::default()
            },
        )
        .unwrap();
        engine.graph().find_nodes_by_file(file).iter().any(|index| {
            engine
                .graph()
                .get_node(*index)
                .is_some_and(|n| n.name() == name)
        })
    }

    #[test]
    fn init_creates_store_when_feature_enabled() {
        let repo = super::init_repo();
        graph_active(repo.path());
    }

    #[test]
    fn init_respects_no_graph_flag() {
        let dir = TempDir::new().unwrap();
        assert_rusty_ok(dir.path(), &["--no-graph", "init"], "init --no-graph");
        assert!(
            !dir.path().join(STORE_DIR).exists(),
            "--no-graph init must not create the store"
        );
    }

    #[test]
    fn init_honors_store_dir_env() {
        let dir = TempDir::new().unwrap();
        let out = run_rusty_output_with_env(
            dir.path(),
            &["init"],
            &[("RUSTY_KG_STORE_DIR", ".rusty/alt")],
        );
        assert!(
            out.status.success(),
            "init failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            dir.path()
                .join(".rusty")
                .join("alt")
                .join("graph.redb")
                .is_file()
        );
        assert!(!dir.path().join(STORE_DIR).exists());
    }

    #[test]
    fn commit_indexes_changed_files_and_records_last_commit() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        graph_active(repo.path());
        let lc = last_commit(repo.path()).expect("last_commit recorded");
        assert!(!lc.is_empty());
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "save"));
        assert!(graph_has_symbol(repo.path(), "src/main.rs", "run"));
    }

    #[test]
    fn second_commit_updates_only_changed_file() {
        let repo = super::init_repo();
        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\n",
        );
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        let first = last_commit(repo.path()).unwrap();

        // Change only main.rs; lib.rs must remain unchanged.
        write_file(
            repo.path(),
            "src/main.rs",
            "pub fn run() { save(); extra(); }\n",
        );
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "change main");

        let second = last_commit(repo.path()).unwrap();
        assert_ne!(first, second);
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "save"));
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "load"));
        assert!(graph_has_symbol(repo.path(), "src/main.rs", "run"));
    }

    #[test]
    fn checkout_moves_graph_to_target_tree() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/a.rs", "pub fn alpha() {}\n");
        add_file(repo.path(), "src/a.rs");
        commit(repo.path(), "initial");

        branch(repo.path(), "feature");
        checkout(repo.path(), "feature");
        write_file(
            repo.path(),
            "src/a.rs",
            "pub fn alpha() {}\npub fn gamma() {}\n",
        );
        write_file(repo.path(), "src/b.rs", "pub fn beta() {}\n");
        add_file(repo.path(), "src/a.rs");
        add_file(repo.path(), "src/b.rs");
        commit(repo.path(), "feature commit");
        checkout(repo.path(), "main");

        // On main: alpha present, beta and gamma absent.
        assert!(graph_has_symbol(repo.path(), "src/a.rs", "alpha"));
        assert!(!graph_has_symbol(repo.path(), "src/a.rs", "gamma"));
        assert!(!graph_has_symbol(repo.path(), "src/b.rs", "beta"));
    }

    #[test]
    fn merge_warn_reports_semantic_conflict_and_proceeds() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        branch(repo.path(), "feature");
        checkout(repo.path(), "feature");
        write_file(
            repo.path(),
            "src/main.rs",
            "pub fn run() { save(); extra(); }\n",
        );
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "feature changes caller");
        checkout(repo.path(), "main");

        write_file(repo.path(), "src/lib.rs", "pub fn save(x: u32) {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "main changes save");

        let out = run_rusty_output(repo.path(), &["merge", "feature"]);
        assert!(out.status.success(), "merge should proceed in warn mode");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("semantic conflict") || stderr.contains("caller-impact"),
            "expected a semantic warning, got: {stderr}"
        );
        assert!(
            repo.path().join(".rusty").join("MERGE_HEAD").is_file(),
            "MERGE_HEAD should exist after warn merge"
        );

        // Graph contains both sides' symbols after the post-merge sync.
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "save"));
        assert!(graph_has_symbol(repo.path(), "src/main.rs", "run"));

        assert_rusty_ok(repo.path(), &["merge", "--abort"], "rusty merge --abort");
        assert!(
            !repo.path().join(".rusty").join("MERGE_HEAD").is_file(),
            "MERGE_HEAD removed after abort"
        );
        // Graph rebuilt to HEAD: save() without x: u32 still present.
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "save"));
    }

    #[test]
    fn merge_strict_blocks_before_mutation() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        branch(repo.path(), "feature");
        checkout(repo.path(), "feature");
        write_file(
            repo.path(),
            "src/main.rs",
            "pub fn run() { save(); extra(); }\n",
        );
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "feature changes caller");
        checkout(repo.path(), "main");

        write_file(repo.path(), "src/lib.rs", "pub fn save(x: u32) {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "main changes save");

        set_kg_config(
            repo.path(),
            Some(r#"{"semantic_check":"strict","semantic_check_threshold":"high"}"#),
        );

        let out = run_rusty_output(repo.path(), &["merge", "feature"]);
        assert_rusty_err_output(&out, "strict merge");
        assert!(
            !repo.path().join(".rusty").join("MERGE_HEAD").is_file(),
            "strict merge must not write MERGE_HEAD"
        );
        assert_eq!(
            fs::read_to_string(repo.path().join("src").join("lib.rs")).unwrap(),
            "pub fn save(x: u32) {}\n",
            "working tree unchanged after blocked merge"
        );
    }

    #[test]
    fn merge_off_skips_check() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        branch(repo.path(), "feature");
        checkout(repo.path(), "feature");
        write_file(
            repo.path(),
            "src/main.rs",
            "pub fn run() { save(); extra(); }\n",
        );
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "feature changes caller");
        checkout(repo.path(), "main");

        write_file(repo.path(), "src/lib.rs", "pub fn save(x: u32) {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "main changes save");

        set_kg_config(repo.path(), Some(r#"{"semantic_check":"off"}"#));

        let out = run_rusty_output(repo.path(), &["merge", "feature"]);
        assert!(out.status.success(), "merge should proceed with check off");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !stderr.contains("semantic conflict"),
            "no semantic warning expected with check off, got: {stderr}"
        );
        assert!(
            repo.path().join(".rusty").join("MERGE_HEAD").is_file(),
            "MERGE_HEAD should exist after off merge"
        );
    }

    #[test]
    fn no_graph_flag_skips_commit_update() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");
        let first = last_commit(repo.path()).expect("initial last_commit");

        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\n",
        );
        add_file(repo.path(), "src/lib.rs");
        assert_rusty_ok(
            repo.path(),
            &["--no-graph", "commit", "--message", "no graph"],
            "commit --no-graph",
        );

        assert_eq!(
            last_commit(repo.path()),
            Some(first),
            "--no-graph must leave the graph cursor unchanged"
        );
        assert!(!graph_has_symbol(repo.path(), "src/lib.rs", "load"));
    }

    #[test]
    fn rusty_kg_env_disables_graph_updates() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");
        let first = last_commit(repo.path()).expect("initial last_commit");

        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\n",
        );
        add_file(repo.path(), "src/lib.rs");
        let out = run_rusty_output_with_env(
            repo.path(),
            &["commit", "--message", "env disabled"],
            &[("RUSTY_KG", "0")],
        );
        assert!(
            out.status.success(),
            "commit failed with RUSTY_KG=0: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        assert_eq!(last_commit(repo.path()), Some(first));
        assert!(!graph_has_symbol(repo.path(), "src/lib.rs", "load"));
    }

    #[test]
    fn merge_semantic_check_flag_overrides_config() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        branch(repo.path(), "feature");
        checkout(repo.path(), "feature");
        write_file(
            repo.path(),
            "src/main.rs",
            "pub fn run() { save(); extra(); }\n",
        );
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "feature changes caller");
        checkout(repo.path(), "main");

        write_file(repo.path(), "src/lib.rs", "pub fn save(x: u32) {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "main changes save");

        // Config says off, but the CLI flag must win and block the merge.
        set_kg_config(repo.path(), Some(r#"{"semantic_check":"off"}"#));
        let out = run_rusty_output(
            repo.path(),
            &["merge", "feature", "--semantic-check", "strict"],
        );
        assert_rusty_err_output(&out, "merge --semantic-check strict");
        assert!(
            !repo.path().join(".rusty").join("MERGE_HEAD").is_file(),
            "CLI strict override must block before mutation"
        );
    }

    #[test]
    fn graph_failure_does_not_block_commit() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");

        // Make the store unusable: the database path is now a directory.
        let graph = repo.path().join(STORE_DIR).join("graph.redb");
        fs::remove_file(&graph).unwrap();
        fs::create_dir(&graph).unwrap();

        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\n",
        );
        add_file(repo.path(), "src/lib.rs");
        let out = run_rusty_output(repo.path(), &["commit", "--message", "broken graph"]);
        assert!(
            out.status.success(),
            "commit must survive a graph failure: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("knowledge graph"),
            "expected a graph warning, got: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn graph_index_full_rebuild_succeeds() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");

        assert_rusty_ok(repo.path(), &["graph", "index"], "rusty graph index");
        graph_active(repo.path());
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "save"));
    }

    #[test]
    fn graph_status_stats_reports_counts() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");

        let out = run_rusty_output(repo.path(), &["graph", "status", "--stats"]);
        assert!(
            out.status.success(),
            "graph status --stats failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("knowledge graph: active"),
            "expected active status, got: {stdout}"
        );
        assert!(
            stdout.contains("nodes") && stdout.contains("edges"),
            "expected node/edge counts, got: {stdout}"
        );
    }

    #[test]
    fn graph_update_and_remove_change_graph() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");
        assert!(!graph_has_symbol(repo.path(), "src/lib.rs", "load"));

        // Update picks up a newly added symbol without a commit.
        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\n",
        );
        assert_rusty_ok(
            repo.path(),
            &["graph", "update", "src/lib.rs"],
            "rusty graph update",
        );
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "load"));

        // Forced update works even when the content hash is unchanged.
        assert_rusty_ok(
            repo.path(),
            &["graph", "update", "--force", "src/lib.rs"],
            "rusty graph update --force",
        );

        // Removal drops the file's symbols.
        assert_rusty_ok(
            repo.path(),
            &["graph", "remove", "src/main.rs"],
            "rusty graph remove",
        );
        assert!(!graph_has_symbol(repo.path(), "src/main.rs", "run"));
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "save"));
    }

    #[test]
    fn graph_query_subcommands_succeed() {
        let repo = super::init_repo();
        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() { save(); }\n",
        );
        write_file(repo.path(), "src/main.rs", "pub fn run() { save(); }\n");
        add_file(repo.path(), "src/lib.rs");
        add_file(repo.path(), "src/main.rs");
        commit(repo.path(), "initial");

        let overview = run_rusty_output(repo.path(), &["graph", "query", "overview"]);
        assert!(
            overview.status.success(),
            "graph query overview failed: {}",
            String::from_utf8_lossy(&overview.stderr)
        );
        assert!(String::from_utf8_lossy(&overview.stdout).contains("Repository overview"));

        let neighborhood =
            run_rusty_output(repo.path(), &["graph", "query", "neighborhood", "save"]);
        assert!(
            neighborhood.status.success(),
            "graph query neighborhood failed: {}",
            String::from_utf8_lossy(&neighborhood.stderr)
        );
        assert!(String::from_utf8_lossy(&neighborhood.stdout).contains("save"));

        let impact = run_rusty_output(repo.path(), &["graph", "query", "impact", "save"]);
        assert!(
            impact.status.success(),
            "graph query impact failed: {}",
            String::from_utf8_lossy(&impact.stderr)
        );
        assert!(String::from_utf8_lossy(&impact.stdout).contains("IMPACT"));

        let callchain = run_rusty_output(
            repo.path(),
            &[
                "graph",
                "query",
                "callchain",
                "--from",
                "load",
                "--to",
                "save",
            ],
        );
        assert!(
            callchain.status.success(),
            "graph query callchain failed: {}",
            String::from_utf8_lossy(&callchain.stderr)
        );
        assert!(String::from_utf8_lossy(&callchain.stdout).contains("CALLCHAIN"));
    }

    #[test]
    fn graph_query_unknown_symbol_fails() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");

        let out = run_rusty_output(
            repo.path(),
            &["graph", "query", "neighborhood", "does_not_exist"],
        );
        assert_rusty_err_output(&out, "graph query unknown symbol");
    }

    #[test]
    fn graph_export_formats_succeed() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");

        let json = run_rusty_output(repo.path(), &["graph", "export"]);
        assert!(
            json.status.success(),
            "graph export failed: {}",
            String::from_utf8_lossy(&json.stderr)
        );
        let json_stdout = String::from_utf8_lossy(&json.stdout);
        assert!(
            json_stdout.trim_start().starts_with('{'),
            "default export should be JSON, got: {json_stdout}"
        );
        assert!(json_stdout.contains("save"));

        let dot = run_rusty_output(repo.path(), &["graph", "export", "--format", "dot"]);
        assert!(dot.status.success(), "graph export --format dot failed");
        assert!(String::from_utf8_lossy(&dot.stdout).contains("digraph"));

        let markdown = run_rusty_output(repo.path(), &["graph", "export", "--format", "markdown"]);
        assert!(
            markdown.status.success(),
            "graph export --format markdown failed"
        );
        assert!(String::from_utf8_lossy(&markdown.stdout).contains("Graph export"));
    }

    #[test]
    fn graph_hook_syncs_skipped_commit() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");
        let first = last_commit(repo.path()).expect("initial last_commit");

        // Commit without updating the graph, then recover with `graph hook`.
        write_file(repo.path(), "src/new.rs", "pub fn fresh() {}\n");
        add_file(repo.path(), "src/new.rs");
        assert_rusty_ok(
            repo.path(),
            &["--no-graph", "commit", "--message", "skipped graph"],
            "--no-graph commit",
        );
        assert!(!graph_has_symbol(repo.path(), "src/new.rs", "fresh"));

        let out = run_rusty_output(repo.path(), &["graph", "hook"]);
        assert!(
            out.status.success(),
            "graph hook failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            graph_has_symbol(repo.path(), "src/new.rs", "fresh"),
            "graph hook must index the skipped commit"
        );
        assert_ne!(
            last_commit(repo.path()),
            Some(first),
            "graph hook must advance the last_commit cursor"
        );
    }

    #[test]
    fn graph_hook_explicit_files_and_stdin() {
        let repo = super::init_repo();
        write_file(repo.path(), "src/lib.rs", "pub fn save() {}\n");
        add_file(repo.path(), "src/lib.rs");
        commit(repo.path(), "initial");

        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\n",
        );
        assert_rusty_ok(
            repo.path(),
            &["graph", "hook", "--file", "src/lib.rs"],
            "rusty graph hook --file",
        );
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "load"));

        write_file(
            repo.path(),
            "src/lib.rs",
            "pub fn save() {}\npub fn load() {}\npub fn extra() {}\n",
        );
        let mut child = run_rusty(repo.path(), &["graph", "hook", "--stdin"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("spawn graph hook --stdin");
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"src/lib.rs\n")
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "graph hook --stdin failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(graph_has_symbol(repo.path(), "src/lib.rs", "extra"));
    }
}
