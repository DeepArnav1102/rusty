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
mod symbols;

pub use config::KgConfig;

#[cfg(feature = "knowledge-graph")]
pub use hooks::{on_checkout, on_commit, on_init};

use anyhow::Result;
use std::path::Path;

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
