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

pub use config::{CliOverrides, SemanticCheck, requested_config, set_cli_overrides};

#[cfg(feature = "knowledge-graph")]
pub use hooks::{on_checkout, on_commit, on_init, on_reset};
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
pub fn on_init(_repo_root: &Path, _config: &config::KgConfig) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_commit(_repo_path: &Path, _commit_hash: &str, _config: &config::KgConfig) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_checkout(
    _repo_path: &Path,
    _old_head: Option<&str>,
    _target_hash: &str,
    _config: &config::KgConfig,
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
    _config: &config::KgConfig,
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
    _config: &config::KgConfig,
) -> Result<()> {
    Ok(())
}

/// No-op when the `knowledge-graph` feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
pub fn on_merge_abort(
    _repo_path: &Path,
    _head_hash: &str,
    _config: &config::KgConfig,
) -> Result<()> {
    Ok(())
}

#[cfg(feature = "knowledge-graph")]
fn repo_root(repo_path: &Path) -> &Path {
    repo_path.parent().unwrap_or(repo_path)
}

/// Print the store state for the current repository.
pub fn run_status(repo_path: &Path, stats: bool) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        println!("knowledge graph: disabled (CLI, environment, or .rusty/config)");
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
                if stats {
                    let engine =
                        kg::Engine::open_readonly(repo_root(repo_path), config.engine_config())?;
                    print_graph_stats(&engine);
                }
            }
        }
    }

    #[cfg(not(feature = "knowledge-graph"))]
    {
        let _ = stats;
        println!(
            "knowledge graph: unavailable in this build \
             (compiled without the `knowledge-graph` feature)"
        );
    }

    Ok(())
}

/// Create or reopen the graph store without creating a VCS repository.
#[cfg(feature = "knowledge-graph")]
pub fn run_graph_init(repo_path: &Path) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }

    match kg::init_kg_repository_with_store(repo_root(repo_path), Some(&config.store_dir))? {
        kg::InitOutcome::Created { kg_dir, .. } => {
            println!("Initialized knowledge graph at {}", kg_dir.display());
        }
        kg::InitOutcome::AlreadyInitialized { kg_dir, .. } => {
            println!(
                "Knowledge graph already initialized at {}",
                kg_dir.display()
            );
        }
    }

    Ok(())
}

/// Rebuild the graph from the current working tree.
#[cfg(feature = "knowledge-graph")]
pub fn run_index(repo_path: &Path, no_ignore: bool) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }

    let root = repo_root(repo_path);
    kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
    let mut engine_config = config.engine_config();
    engine_config.use_ignore = !no_ignore;
    let mut engine = kg::Engine::open_with_config(root, engine_config)?;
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

/// Incrementally update one or more files (`kg update` equivalent).
#[cfg(feature = "knowledge-graph")]
pub fn run_update(repo_path: &Path, files: &[String], force: bool) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }

    let root = repo_root(repo_path);
    kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
    let mut engine = kg::Engine::open_with_config(root, config.engine_config())?;
    let cwd = std::env::current_dir()?;

    for file in files {
        let path = cwd.join(file);
        let report = if force {
            engine.update_file_forced(&path)?
        } else {
            engine.update_file(&path)?
        };
        println!(
            "{}: {} ({} nodes written, {} nodes removed, {} edges linked, {} imports linked)",
            file,
            report.status.as_str(),
            report.nodes_written,
            report.nodes_removed,
            report.edges_linked,
            report.imports_linked
        );
    }

    Ok(())
}

/// Remove one or more files from the graph (`kg remove` equivalent).
#[cfg(feature = "knowledge-graph")]
pub fn run_remove(repo_path: &Path, files: &[String]) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }

    let root = repo_root(repo_path);
    kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
    let mut engine = kg::Engine::open_with_config(root, config.engine_config())?;
    let cwd = std::env::current_dir()?;

    for file in files {
        let path = cwd.join(file);
        let report = engine.remove_file(&path)?;
        println!(
            "{}: {} ({} nodes removed)",
            file,
            report.status.as_str(),
            report.nodes_removed
        );
    }

    Ok(())
}

/// Apply an incremental hook update manually (`kg hook` equivalent).
///
/// With no `--file`/`--stdin`, the graph is synchronized to `--commit` (or
/// `HEAD`) by diffing against the graph's `last_commit` cursor or the commit's
/// first parent. This is the manual recovery path for a skipped hook.
#[cfg(feature = "knowledge-graph")]
pub fn run_hook(
    repo_path: &Path,
    commit: Option<&str>,
    files: &[String],
    stdin: bool,
) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }

    let root = repo_root(repo_path);
    kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
    let mut engine = kg::Engine::open_with_config(root, config.engine_config())?;

    let commit_hash = match commit {
        Some(commit) => Some(commit.to_string()),
        None => crate::repository::get_head_commit(repo_path)?,
    };

    let mut request = kg::HookRequest::new(kg::VcsKind::Rusty, kg::HookEvent::Manual);
    request.commit = commit_hash.clone();

    if !files.is_empty() {
        let cwd = std::env::current_dir()?;
        let mut normalized = Vec::with_capacity(files.len());
        for file in files {
            normalized.push(kg::normalize_relative_path(root, &cwd.join(file))?);
        }
        request.files = normalized;
    } else if stdin {
        request.read_stdin = true;
    } else {
        let Some(hash) = commit_hash.as_deref() else {
            anyhow::bail!("no commits to hook; pass --commit, --file, or --stdin");
        };
        let target = crate::commit::get_commit(repo_path, hash)?;
        let natural_base = target
            .parents
            .first()
            .and_then(|parent| crate::commit::get_commit(repo_path, parent).ok())
            .map(|parent| parent.tree);

        let cursor = engine.store().last_commit().ok().flatten();
        let cursor_is_usable = match cursor.as_deref() {
            Some(cursor) => crate::merge::is_ancestor(repo_path, cursor, hash).unwrap_or(false),
            None => false,
        };
        let base = if cursor_is_usable {
            changes::graph_base_tree(&engine, repo_path, natural_base.as_deref())
        } else {
            natural_base
        };

        let diff = changes::diff_trees(repo_path, base.as_deref(), &target.tree)?;
        if diff.is_empty() {
            if let Some(hash) = commit_hash.as_deref() {
                engine.store().set_last_commit(hash)?;
            }
            println!(
                "Hook manual (rusty) applied 0 file(s): 0 updated, 0 unchanged, 0 removed, 0 missing, 0 skipped, 0 failed"
            );
            if let Some(hash) = commit_hash {
                println!("Last indexed commit: {hash}");
            }
            return Ok(());
        }
        request.files = diff.touched_paths();
    }

    let report = engine.run_hook(&request)?;
    for failure in &report.failures {
        eprintln!(
            "warning: failed to update {}: {}",
            failure.path, failure.message
        );
    }
    println!(
        "Hook {} ({}) applied {} file(s): {} updated, {} unchanged, {} removed, {} missing, {} skipped, {} failed",
        report.event,
        report.vcs,
        report.files_seen,
        report.updated,
        report.unchanged,
        report.removed,
        report.missing,
        report.skipped,
        report.failures.len()
    );
    if let Some(commit) = &report.commit {
        println!("Last indexed commit: {commit}");
    }

    if !report.failures.is_empty() {
        anyhow::bail!("{} hook file(s) failed to update", report.failures.len());
    }

    Ok(())
}

/// Run one read-only query (`kg query` equivalent).
#[cfg(feature = "knowledge-graph")]
pub fn run_query(repo_path: &Path, command: crate::cli::GraphQueryCommands) -> Result<()> {
    use crate::cli::GraphQueryCommands;

    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }
    let engine = open_existing_engine(repo_path, &config)?;
    let query = engine.query();

    match command {
        GraphQueryCommands::Neighborhood {
            symbol,
            depth,
            direction,
            edges,
            max_nodes,
            format,
            pick,
            all,
        } => {
            if pick.is_some() && all {
                anyhow::bail!("--pick and --all are mutually exclusive");
            }
            let opts = kg::NeighborhoodOptions {
                max_depth: depth,
                direction: traversal_direction(direction),
                edge_kinds: parse_edge_kinds(&edges)?,
                max_nodes,
            };
            let target = pick.as_deref().unwrap_or(&symbol);
            let report = if all {
                query.neighborhood_all(target, opts)
            } else {
                query.neighborhood(target, opts)
            }
            .map_err(query_error)?;
            print_query_output(
                kg::QueryOutput::Neighborhood(&report),
                output_format(format, kg::OutputFormat::Compact),
                kg::RenderOptions {
                    max_nodes,
                    ..Default::default()
                },
            );
        }
        GraphQueryCommands::Impact {
            symbol,
            depth,
            max_nodes,
            include_structural,
            format,
            pick,
            all,
        } => {
            if pick.is_some() && all {
                anyhow::bail!("--pick and --all are mutually exclusive");
            }
            let opts = kg::BlastRadiusOptions {
                max_depth: depth.unwrap_or(config.max_impact_depth),
                max_nodes: max_nodes.unwrap_or(config.max_impact_nodes),
                include_structural,
            };
            let render_max_nodes = opts.max_nodes;
            let target = pick.as_deref().unwrap_or(&symbol);
            let report = if all {
                query.blast_radius_all(target, opts)
            } else {
                query.blast_radius(target, opts)
            }
            .map_err(query_error)?;
            print_query_output(
                kg::QueryOutput::Impact(&report),
                output_format(format, kg::OutputFormat::Compact),
                kg::RenderOptions {
                    max_nodes: render_max_nodes,
                    ..Default::default()
                },
            );
        }
        GraphQueryCommands::Overview {
            max_modules,
            format,
        } => {
            let report = query
                .overview(kg::OverviewOptions { max_modules })
                .map_err(query_error)?;
            print_query_output(
                kg::QueryOutput::Overview(&report),
                output_format(format, kg::OutputFormat::Markdown),
                kg::RenderOptions {
                    max_nodes: max_modules,
                    ..Default::default()
                },
            );
        }
        GraphQueryCommands::Callchain {
            from,
            to,
            max_depth,
            max_paths,
            format,
        } => {
            let report = query
                .callchain(
                    &from,
                    &to,
                    kg::CallchainOptions {
                        max_depth,
                        max_paths,
                    },
                )
                .map_err(query_error)?;
            print_query_output(
                kg::QueryOutput::Callchain(&report),
                output_format(format, kg::OutputFormat::Compact),
                kg::RenderOptions::default(),
            );
        }
    }

    Ok(())
}

/// Export the whole graph (`kg export` equivalent).
#[cfg(feature = "knowledge-graph")]
pub fn run_export(
    repo_path: &Path,
    format: Option<crate::cli::GraphFormat>,
    edges: &[String],
    max_nodes: Option<usize>,
    max_edges: Option<usize>,
) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }
    let engine = open_existing_engine(repo_path, &config)?;
    let report = engine.query().export(kg::ExportOptions {
        edge_kinds: parse_edge_kinds(edges)?,
        max_nodes: max_nodes.unwrap_or(usize::MAX),
        max_edges: max_edges.unwrap_or(usize::MAX),
    });

    print_query_output(
        kg::QueryOutput::Export(&report),
        output_format(format, kg::OutputFormat::Json),
        kg::RenderOptions {
            max_bytes: usize::MAX,
            ..Default::default()
        },
    );

    Ok(())
}

/// Run the read-only MCP server on stdio (`kg mcp` equivalent).
#[cfg(feature = "knowledge-graph")]
pub fn run_mcp(
    repo_path: &Path,
    max_nodes: usize,
    format: crate::cli::GraphMcpFormat,
) -> Result<()> {
    let config = requested_config(repo_path);
    if !config.enabled {
        anyhow::bail!("knowledge graph is disabled (CLI, environment, or .rusty/config)");
    }

    let config = kg::McpConfig {
        repo_path: repo_root(repo_path).to_path_buf(),
        store_dir: config.store_dir,
        max_nodes,
        default_format: mcp_format(format),
    };
    kg::mcp::run_stdio(config)?;
    Ok(())
}

#[cfg(feature = "knowledge-graph")]
fn open_existing_engine(repo_path: &Path, config: &config::KgConfig) -> Result<kg::Engine> {
    let root = repo_root(repo_path);
    match kg::status_kg_repository_with_store(root, Some(&config.store_dir))? {
        kg::StatusOutcome::NotInitialized { .. } => {
            anyhow::bail!("knowledge graph is not initialized (run `rusty graph index`)")
        }
        kg::StatusOutcome::Active { .. } => {
            Ok(kg::Engine::open_with_config(root, config.engine_config())?)
        }
    }
}

#[cfg(feature = "knowledge-graph")]
fn print_graph_stats(engine: &kg::Engine) {
    let stats = engine.graph().stats();
    let stale = engine.store().is_stale().unwrap_or(false);
    let last_commit = engine.store().last_commit().ok().flatten();
    println!(
        "Graph at {}: {} nodes, {} edges, {} files (status: {}, last_commit: {})",
        engine.store_path().display(),
        stats.total_nodes,
        stats.total_edges,
        stats.total_files,
        if stale { "stale" } else { "synced" },
        last_commit.as_deref().unwrap_or("<none>")
    );
    let mut node_kinds: Vec<_> = stats.nodes_by_kind.iter().collect();
    node_kinds.sort_by(|left, right| left.0.cmp(right.0));
    for (kind, count) in node_kinds {
        println!("  node {kind}: {count}");
    }
    let mut edge_kinds: Vec<_> = stats.edges_by_kind.iter().collect();
    edge_kinds.sort_by(|left, right| left.0.cmp(right.0));
    for (kind, count) in edge_kinds {
        println!("  edge {kind}: {count}");
    }
}

#[cfg(feature = "knowledge-graph")]
fn output_format(
    format: Option<crate::cli::GraphFormat>,
    default: kg::OutputFormat,
) -> kg::OutputFormat {
    use crate::cli::GraphFormat;

    match format {
        Some(GraphFormat::Compact) => kg::OutputFormat::Compact,
        Some(GraphFormat::Json) => kg::OutputFormat::Json,
        Some(GraphFormat::Mermaid) => kg::OutputFormat::Mermaid,
        Some(GraphFormat::Dot) => kg::OutputFormat::Dot,
        Some(GraphFormat::Markdown) => kg::OutputFormat::Markdown,
        None => default,
    }
}

#[cfg(feature = "knowledge-graph")]
fn mcp_format(format: crate::cli::GraphMcpFormat) -> kg::OutputFormat {
    match format {
        crate::cli::GraphMcpFormat::Compact => kg::OutputFormat::Compact,
        crate::cli::GraphMcpFormat::Json => kg::OutputFormat::Json,
    }
}

#[cfg(feature = "knowledge-graph")]
fn traversal_direction(direction: crate::cli::GraphDirection) -> kg::TraversalDirection {
    match direction {
        crate::cli::GraphDirection::Both => kg::TraversalDirection::Both,
        crate::cli::GraphDirection::Callers => kg::TraversalDirection::Incoming,
        crate::cli::GraphDirection::Callees => kg::TraversalDirection::Outgoing,
    }
}

#[cfg(feature = "knowledge-graph")]
fn parse_edge_kinds(values: &[String]) -> Result<Option<Vec<kg::EdgeKind>>> {
    if values.is_empty() {
        return Ok(None);
    }

    let mut kinds = Vec::with_capacity(values.len());
    for value in values {
        let normalized = value.trim().replace('-', "_").to_ascii_uppercase();
        let kind = kg::EdgeKind::from_wire_str(&normalized)
            .ok_or_else(|| anyhow::anyhow!("unknown edge kind '{value}'"))?;
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    Ok(Some(kinds))
}

#[cfg(feature = "knowledge-graph")]
fn query_error(error: kg::QueryError) -> anyhow::Error {
    match error {
        kg::QueryError::AmbiguousSymbol { query, candidates } => {
            let mut message = format!("`{query}` matches {} symbols:\n", candidates.len());
            for candidate in candidates {
                message.push_str(&format!(
                    "  {}   {}:{}\n",
                    candidate.uri, candidate.file_path, candidate.start_line
                ));
            }
            message.push_str("Use --pick <uri> or a qualified name.");
            anyhow::anyhow!(message)
        }
        kg::QueryError::UnknownSymbol { query, suggestions } => {
            let mut message = format!("no symbol matched '{query}'");
            if !suggestions.is_empty() {
                message.push_str("\nDid you mean:");
                for suggestion in suggestions {
                    message.push_str(&format!("\n  {suggestion}"));
                }
            }
            anyhow::anyhow!(message)
        }
        other => anyhow::anyhow!(other),
    }
}

#[cfg(feature = "knowledge-graph")]
fn print_query_output(
    output: kg::QueryOutput<'_>,
    format: kg::OutputFormat,
    opts: kg::RenderOptions,
) {
    let text = output.render(format, opts);
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
}

/// `rusty graph` is unavailable when the feature is compiled out.
#[cfg(not(feature = "knowledge-graph"))]
fn unavailable() -> anyhow::Error {
    anyhow::anyhow!(
        "knowledge graph is unavailable in this build \
         (compiled without the `knowledge-graph` feature)"
    )
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_graph_init(_repo_path: &Path) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_index(_repo_path: &Path, _no_ignore: bool) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_update(_repo_path: &Path, _files: &[String], _force: bool) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_remove(_repo_path: &Path, _files: &[String]) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_hook(
    _repo_path: &Path,
    _commit: Option<&str>,
    _files: &[String],
    _stdin: bool,
) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_query(_repo_path: &Path, _command: crate::cli::GraphQueryCommands) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_export(
    _repo_path: &Path,
    _format: Option<crate::cli::GraphFormat>,
    _edges: &[String],
    _max_nodes: Option<usize>,
    _max_edges: Option<usize>,
) -> Result<()> {
    Err(unavailable())
}

#[cfg(not(feature = "knowledge-graph"))]
pub fn run_mcp(
    _repo_path: &Path,
    _max_nodes: usize,
    _format: crate::cli::GraphMcpFormat,
) -> Result<()> {
    Err(unavailable())
}

#[cfg(test)]
mod tests {
    use super::config::KgConfig;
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
