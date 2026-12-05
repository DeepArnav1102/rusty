//! In-process knowledge-graph integration.
//!
//! The graph is derived state stored under `.rusty/kg`. It is maintained by the
//! VCS lifecycle hooks and queried from the TUI, never by spawning the `kg`
//! binary. With `--no-default-features` the `knowledge-graph` feature is off and
//! every entry point degrades to a clear "unavailable" message.
//!
//! This module starts with configuration and the explicit `rusty graph`
//! diagnostics; the commit/checkout/merge hooks and TUI views build on it.

pub mod config;

#[cfg(feature = "knowledge-graph")]
mod changes;
#[cfg(feature = "knowledge-graph")]
mod hooks;
#[cfg(feature = "knowledge-graph")]
mod merge;
#[cfg(feature = "knowledge-graph")]
mod symbols;

pub use config::KgConfig;

#[cfg(feature = "knowledge-graph")]
pub use hooks::{on_checkout, on_commit, on_init};
#[cfg(feature = "knowledge-graph")]
pub use merge::{merge_precheck, on_merge_abort, on_merge_applied};

use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Paths the merge wrote or deleted, for the post-merge hook.
///
/// `result_files` are the clean merged paths, `conflict_paths` are the paths
/// left with conflict markers, and any `ours_files` entry missing from both was
/// deleted by the merge.
pub fn changed_paths(
    ours_files: &BTreeMap<String, String>,
    result_files: &BTreeMap<String, String>,
    conflict_paths: &[String],
) -> Vec<String> {
    let result: BTreeSet<String> = result_files
        .keys()
        .cloned()
        .chain(conflict_paths.iter().cloned())
        .collect();

    let mut changed = result.clone();
    for path in ours_files.keys() {
        if !result.contains(path) {
            changed.insert(path.clone());
        }
    }

    changed.into_iter().collect()
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_init(_repo_root: &Path, _config: &KgConfig) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_commit(_repo_path: &Path, _commit_hash: &str, _config: &KgConfig) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_checkout(
    _repo_path: &Path,
    _old_head: Option<&str>,
    _target_hash: &str,
    _config: &KgConfig,
) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn merge_precheck(
    _repo_path: &Path,
    _base_hash: &str,
    _ours_hash: &str,
    _theirs_hash: &str,
    _config: &KgConfig,
    _allow_missing_graph: bool,
) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_merge_applied(
    _repo_path: &Path,
    _commit: Option<&str>,
    _changed: &[String],
    _config: &KgConfig,
) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_merge_abort(_repo_path: &Path, _head_hash: &str, _config: &KgConfig) -> Result<()> {
    Ok(())
}

#[cfg(feature = "knowledge-graph")]
fn repo_root(repo_path: &Path) -> &Path {
    repo_path.parent().unwrap_or(repo_path)
}

/// Print the store state for the current repository.
pub fn run_status(repo_path: &Path) -> Result<()> {
    let config = KgConfig::load(repo_path);
    if !config.enabled {
        println!("knowledge graph: disabled by .rusty/config");
        return Ok(());
    }

    #[cfg(feature = "knowledge-graph")]
    {
        match kg::status_kg_repository_with_store(repo_root(repo_path), Some(&config.store_dir))? {
            kg::StatusOutcome::NotInitialized { .. } => {
                println!("knowledge graph: not initialized (run `rusty graph index`)");
            }
            kg::StatusOutcome::Active { kg_dir, manifest } => {
                println!(
                    "knowledge graph: active at {} (schema version {})",
                    kg_dir.display(),
                    manifest.schema_version
                );
            }
        }
    }

    #[cfg(not(feature = "knowledge-graph"))]
    {
        println!(
            "knowledge graph: unavailable in this build \
             (compiled without the `knowledge-graph` feature)"
        );
    }

    Ok(())
}

/// Rebuild the graph from the current working tree.
#[cfg(feature = "knowledge-graph")]
pub fn run_index(repo_path: &Path) -> Result<()> {
    use anyhow::bail;

    let config = KgConfig::load(repo_path);
    if !config.enabled {
        bail!("knowledge graph is disabled by .rusty/config");
    }

    let root = repo_root(repo_path);
    kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
    let mut engine = kg::Engine::open_with_config(root, config.engine_config())?;
    let report = engine.index_repository()?;
    println!(
        "Indexed {} file(s), removed {}: {} nodes, {} edges, {} calls linked, {} imports linked",
        report.files_indexed,
        report.files_removed,
        report.nodes_written,
        report.edges_written,
        report.resolved_calls,
        report.imports_linked
    );

    Ok(())
}

/// `rusty graph index` is unavailable when the feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn run_index(_repo_path: &Path) -> Result<()> {
    anyhow::bail!(
        "knowledge graph is unavailable in this build \
         (compiled without the `knowledge-graph` feature)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(path, hash)| ((*path).to_string(), (*hash).to_string()))
            .collect()
    }

    #[test]
    fn changed_paths_include_clean_conflict_and_deleted() {
        let ours = files(&[("kept.rs", "1"), ("deleted.rs", "2"), ("conflict.rs", "3")]);
        let result = files(&[("kept.rs", "1"), ("added.rs", "4")]);

        let changed = changed_paths(&ours, &result, &["conflict.rs".to_string()]);

        assert_eq!(
            changed,
            vec![
                "added.rs".to_string(),
                "conflict.rs".to_string(),
                "deleted.rs".to_string(),
                "kept.rs".to_string()
            ]
        );
    }

    #[test]
    fn changed_paths_are_sorted_and_deduplicated() {
        let ours = files(&[("a.rs", "1")]);
        let result = files(&[("a.rs", "1"), ("b.rs", "2")]);

        let changed = changed_paths(&ours, &result, &["b.rs".to_string()]);

        assert_eq!(changed, vec!["a.rs".to_string(), "b.rs".to_string()]);
    }

    #[test]
    fn precheck_is_skipped_when_disabled() {
        let config = KgConfig {
            enabled: false,
            ..KgConfig::default()
        };
        merge_precheck(
            Path::new("/does/not/exist"),
            "base",
            "ours",
            "theirs",
            &config,
            false,
        )
        .unwrap();
    }

    #[test]
    fn precheck_is_skipped_when_off() {
        let config = KgConfig {
            semantic_check: config::SemanticCheck::Off,
            ..KgConfig::default()
        };
        merge_precheck(
            Path::new("/does/not/exist"),
            "base",
            "ours",
            "theirs",
            &config,
            false,
        )
        .unwrap();
    }
}
