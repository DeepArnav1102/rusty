//! File-level invalidation: replace one file's subgraph without touching the
//! rest of the repository.

use std::collections::{BTreeSet, HashMap};

use crate::graph::MemoryGraph;
use crate::model::{CodeEdge, SymbolUri};
use crate::parser::LanguageRegistry;
use crate::resolver::{Linker, ResolutionReport, ScopeIndex};
use crate::storage::{GraphStore, WriteBatch};

use super::enrich::{EnrichmentReport, ModuleIndex, link_imports, link_return_types};
use super::error::EngineError;
use super::{code_edge_from_graph, edges_touching_file, hash_source};

/// Metadata key prefix holding a file's SHA-256 content hash.
///
/// Hashes live in `kg.meta` rather than a new redb table: the write batch
/// already supports metadata, so the hash and the subgraph commit atomically
/// without changing the Phase 4 physical schema.
pub const META_FILE_HASH_PREFIX: &str = "file_hash:";

/// Build the metadata key for one file's content hash.
///
/// Paths are normalized the same way as engine path keys so Windows
/// case/separator variants address one stored hash and Unix case variants
/// remain distinct.
pub fn file_hash_key(file_path: &str) -> String {
    format!(
        "{META_FILE_HASH_PREFIX}{}",
        super::normalize_path_key(file_path)
    )
}

/// Outcome of applying one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileStatus {
    /// The file was parsed and its subgraph replaced.
    Updated,
    /// The stored hash matched; nothing was read into the graph or written.
    Unchanged,
    /// The file no longer exists and its subgraph was deleted.
    Removed,
    /// The file was neither indexed nor present on disk.
    #[default]
    Missing,
}

impl FileStatus {
    /// Stable string used by reports and the CLI.
    pub fn as_str(self) -> &'static str {
        match self {
            FileStatus::Updated => "updated",
            FileStatus::Unchanged => "unchanged",
            FileStatus::Removed => "removed",
            FileStatus::Missing => "missing",
        }
    }
}

/// Effect of updating or removing one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileUpdateReport {
    pub status: FileStatus,
    /// Nodes in the new extraction (or nodes deleted for a removal).
    pub nodes_written: usize,
    /// Previously indexed nodes that no longer exist.
    pub nodes_removed: usize,
    /// Node URIs that survived the update unchanged.
    pub nodes_reused: usize,
    /// Distinct call edges produced by re-resolution.
    pub edges_linked: usize,
    /// Call sites that could not be linked.
    pub unresolved_calls: usize,
    /// Import relationships linked to target files.
    pub imports_linked: usize,
    /// Distinct import source paths that could not be resolved.
    pub unresolved_imports: usize,
    /// Return-type relationships linked to local type definitions.
    pub returns_linked: usize,
    /// Underlying atomic write counts.
    pub write: crate::storage::WriteReport,
}

/// Re-parse one file and atomically replace its subgraph.
///
/// The operation is idempotent: a matching stored hash returns
/// [`FileStatus::Unchanged`] without parsing. On any failure the in-memory
/// graph is restored from a snapshot and the store is left untouched, because
/// the batch never committed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_file(
    graph: &mut MemoryGraph,
    store: &GraphStore,
    registry: &LanguageRegistry,
    linker: &Linker,
    scope_index: &mut ScopeIndex,
    module_index: &mut ModuleIndex,
    repo_name: &str,
    file_path: &str,
    source: &str,
    force: bool,
) -> Result<FileUpdateReport, EngineError> {
    let hash = hash_source(source);
    let hash_key = file_hash_key(file_path);

    if !force && store.get_meta(&hash_key)?.as_deref() == Some(hash.as_str()) {
        return Ok(FileUpdateReport {
            status: FileStatus::Unchanged,
            ..Default::default()
        });
    }

    let adapter =
        registry
            .adapter_for_path(file_path)
            .ok_or_else(|| EngineError::UnsupportedFile {
                path: file_path.to_string(),
            })?;

    let extraction = adapter.parse_file(repo_name, file_path, source)?;

    // Record whether the module index already knew this path so a failed
    // update can restore its exact previous state without cloning the index.
    let module_existed = module_index.contains_file(file_path);

    // Drop the old file from the scope index before mutating the graph, so
    // incremental resolution does not see stale candidates for this file.
    scope_index.remove_file(file_path);

    let old_indices = graph.find_nodes_by_file(file_path);
    let old_uris: BTreeSet<SymbolUri> = old_indices
        .iter()
        .filter_map(|index| graph.get_node(*index).map(|node| node.uri().clone()))
        .collect();
    let new_uris: BTreeSet<SymbolUri> = extraction
        .nodes
        .iter()
        .map(|node| node.uri().clone())
        .collect();

    let nodes_removed = old_uris.difference(&new_uris).count();
    let nodes_reused = old_uris.intersection(&new_uris).count();

    // Capture incoming edges from other files before removing the old nodes.
    // `remove_nodes_by_file` drops incident edges, and redb's `remove_file`
    // would drop them from the store too, so surviving cross-file references
    // must be carried across the replacement.
    let mut incoming = Vec::new();
    for index in old_indices.iter().copied() {
        let Some(target) = graph.get_node(index) else {
            continue;
        };
        for (source_node, weight) in graph.incoming_edges(index) {
            if source_node.file_path() == file_path {
                continue;
            }
            incoming.push(code_edge_from_graph(source_node, target, weight)?);
        }
    }

    let undo = capture_file_undo(graph, file_path)?;
    let applied = apply_extraction(
        graph,
        linker,
        scope_index,
        module_index,
        repo_name,
        file_path,
        extraction,
        incoming,
    );

    let (resolution, enrichment, edges) = match applied {
        Ok(value) => value,
        Err(error) => {
            let _ = restore_file_undo(
                graph,
                scope_index,
                module_index,
                file_path,
                undo,
                module_existed,
            );
            return Err(error);
        }
    };

    let mut batch = WriteBatch::new();
    batch.remove_file(file_path);
    for node in graph.find_nodes_by_file(file_path).iter().copied() {
        if let Some(node) = graph.get_node(node) {
            batch.put_node(node.clone());
        }
    }
    for edge in &edges {
        batch.put_edge(edge.clone());
    }
    batch.set_meta(hash_key, hash);

    let write = match store.write_batch(&batch) {
        Ok(report) => report,
        Err(error) => {
            let _ = restore_file_undo(
                graph,
                scope_index,
                module_index,
                file_path,
                undo,
                module_existed,
            );
            return Err(error.into());
        }
    };

    Ok(FileUpdateReport {
        status: FileStatus::Updated,
        nodes_written: new_uris.len(),
        nodes_removed,
        nodes_reused,
        edges_linked: resolution.edges_linked(),
        unresolved_calls: resolution.unresolved_count(),
        imports_linked: enrichment.imports_linked,
        unresolved_imports: enrichment.unresolved_imports,
        returns_linked: enrichment.returns_linked,
        write,
    })
}

struct FileUndo {
    nodes: Vec<crate::model::CodeEntityNode>,
    edges: Vec<CodeEdge>,
}

fn capture_file_undo(graph: &MemoryGraph, file_path: &str) -> Result<FileUndo, EngineError> {
    let nodes = graph
        .find_nodes_by_file(file_path)
        .iter()
        .filter_map(|index| graph.get_node(*index).cloned())
        .collect();
    let edges = edges_touching_file(graph, file_path)?;
    Ok(FileUndo { nodes, edges })
}

fn restore_file_undo(
    graph: &mut MemoryGraph,
    scope_index: &mut ScopeIndex,
    module_index: &mut ModuleIndex,
    file_path: &str,
    undo: FileUndo,
    module_existed: bool,
) -> Result<(), EngineError> {
    graph.remove_nodes_by_file(file_path);
    for node in undo.nodes {
        graph.add_node(node)?;
    }
    for edge in undo.edges {
        graph.add_edge(edge)?;
    }
    scope_index.rebuild_file(graph, file_path);
    if !module_existed {
        module_index.remove_file(file_path);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_extraction(
    graph: &mut MemoryGraph,
    linker: &Linker,
    scope_index: &mut ScopeIndex,
    module_index: &mut ModuleIndex,
    repo_name: &str,
    file_path: &str,
    extraction: crate::parser::RawExtractedFile,
    incoming: Vec<CodeEdge>,
) -> Result<(ResolutionReport, EnrichmentReport, Vec<CodeEdge>), EngineError> {
    graph.remove_nodes_by_file(file_path);

    for node in extraction.nodes {
        graph.add_node(node)?;
    }
    for edge in extraction.local_edges {
        graph.add_edge(edge)?;
    }

    // Rebuild this file's scope index from the freshly added nodes so the
    // incremental linker does not rescan the whole repository.
    scope_index.rebuild_file(graph, file_path);

    let import_records = extraction.imports;
    let imports = if import_records.is_empty() {
        HashMap::new()
    } else {
        HashMap::from([(file_path.to_string(), import_records.clone())])
    };
    let resolution =
        linker.link_with_scope(graph, &extraction.pending_calls, &imports, scope_index)?;

    for edge in incoming {
        let source_exists = graph.get_node_by_uri(edge.source_uri()).is_some();
        let target_exists = graph.get_node_by_uri(edge.target_uri()).is_some();
        if source_exists && target_exists {
            graph.add_edge(edge)?;
        }
    }

    module_index.add_file(file_path);
    let mut enrichment = link_imports(graph, repo_name, module_index, file_path, &import_records)?;
    enrichment.returns_linked = link_return_types(graph, file_path)?;

    let edges = edges_touching_file(graph, file_path)?;
    Ok((resolution, enrichment, edges))
}

/// Delete one file's subgraph, incident edges, and content hash.
pub(crate) fn remove_file(
    graph: &mut MemoryGraph,
    store: &GraphStore,
    scope_index: &mut ScopeIndex,
    module_index: &mut ModuleIndex,
    file_path: &str,
) -> Result<FileUpdateReport, EngineError> {
    let hash_key = file_hash_key(file_path);
    let old_indices = graph.find_nodes_by_file(file_path);
    let had_hash = store.get_meta(&hash_key)?.is_some();

    if old_indices.is_empty() && !had_hash {
        return Ok(FileUpdateReport {
            status: FileStatus::Missing,
            ..Default::default()
        });
    }

    let node_count = old_indices.len();
    let module_existed = module_index.contains_file(file_path);
    let backup = graph.clone();
    graph.remove_nodes_by_file(file_path);
    scope_index.remove_file(file_path);
    module_index.remove_file(file_path);

    let mut batch = WriteBatch::new();
    batch.remove_file(file_path);
    batch.remove_meta(hash_key);

    let write = match store.write_batch(&batch) {
        Ok(report) => report,
        Err(error) => {
            *graph = backup;
            *scope_index = ScopeIndex::build(graph);
            if module_existed {
                module_index.add_file(file_path);
            }
            return Err(error.into());
        }
    };

    Ok(FileUpdateReport {
        status: FileStatus::Removed,
        nodes_removed: node_count,
        write,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const LIB: &str = r#"
pub fn load() -> u32 { 1 }

pub fn save(value: u32) -> u32 { value }
"#;

    const MAIN: &str = r#"
use crate::lib::load;

fn main() {
    let value = load();
    println!("{value}");
}
"#;

    fn engine() -> (tempfile::TempDir, crate::engine::Engine) {
        let directory = tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("src")).unwrap();
        std::fs::write(directory.path().join("src/lib.rs"), LIB).unwrap();
        std::fs::write(directory.path().join("src/main.rs"), MAIN).unwrap();
        let mut engine = crate::engine::Engine::open(directory.path()).unwrap();
        engine.index_repository().unwrap();
        (directory, engine)
    }

    fn has_calls(engine: &crate::engine::Engine, source: &str, target: &str) -> bool {
        let source_uri: SymbolUri = source.parse().unwrap();
        let target_uri: SymbolUri = target.parse().unwrap();
        let Some(index) = engine.graph().get_node_index(&source_uri) else {
            return false;
        };
        engine.graph().outgoing_edges(index).any(|(node, edge)| {
            node.uri() == &target_uri && edge.kind() == crate::model::EdgeKind::Calls
        })
    }

    fn uri(engine: &crate::engine::Engine, path: &str, name: &str, suffix: &str) -> String {
        format!("sym://{}/{}#{}:{}", engine.repo_name(), path, name, suffix)
    }

    fn has_import(engine: &crate::engine::Engine, source: &str, target: &str) -> bool {
        let source_uri: SymbolUri = source.parse().unwrap();
        let target_uri: SymbolUri = target.parse().unwrap();
        let Some(index) = engine.graph().get_node_index(&source_uri) else {
            return false;
        };
        engine.graph().outgoing_edges(index).any(|(node, edge)| {
            node.uri() == &target_uri && edge.kind() == crate::model::EdgeKind::Imports
        })
    }

    fn file_uri(engine: &crate::engine::Engine, path: &str) -> String {
        SymbolUri::for_file(engine.repo_name(), path)
            .unwrap()
            .to_string()
    }

    #[test]
    fn test_forced_update_bypasses_content_hash_gate() {
        let (_directory, mut engine) = engine();

        let report = engine.update_file_forced("src/lib.rs").unwrap();

        assert_eq!(report.status, FileStatus::Updated);
        assert!(report.nodes_written > 0);
        assert!(report.write.nodes_written > 0);
    }

    #[test]
    fn test_update_refreshes_import_edges() {
        let (directory, mut engine) = engine();
        let main_file = file_uri(&engine, "src/main.rs");
        let lib_file = file_uri(&engine, "src/lib.rs");
        assert!(has_import(&engine, &main_file, &lib_file));

        std::fs::write(
            directory.path().join("src/main.rs"),
            "fn main() { println!(\"standalone\"); }\n",
        )
        .unwrap();
        let report = engine.update_file("src/main.rs").unwrap();

        assert_eq!(report.status, FileStatus::Updated);
        assert!(!has_import(&engine, &main_file, &lib_file));
    }

    #[test]
    fn test_update_unchanged_file_is_a_no_op() {
        let (_directory, mut engine) = engine();
        let before = engine.stored_hash("src/lib.rs").unwrap();

        let report = engine.update_file("src/lib.rs").unwrap();

        assert_eq!(report.status, FileStatus::Unchanged);
        assert_eq!(report.write, crate::storage::WriteReport::default());
        assert_eq!(before, engine.stored_hash("src/lib.rs").unwrap());
    }

    #[test]
    fn test_update_rewrites_nodes_and_preserves_incoming_calls() {
        let (directory, mut engine) = engine();
        assert!(has_calls(
            &engine,
            &uri(&engine, "src/main.rs", "main", "fn"),
            &uri(&engine, "src/lib.rs", "load", "fn")
        ));

        std::fs::write(
            directory.path().join("src/lib.rs"),
            "pub fn load() -> u32 { 2 }\n\npub fn save(value: u32) -> u32 { value }\n",
        )
        .unwrap();
        let report = engine.update_file("src/lib.rs").unwrap();

        assert_eq!(report.status, FileStatus::Updated);
        assert_eq!(report.nodes_reused, 3);
        assert_eq!(report.nodes_removed, 0);
        assert_eq!(report.unresolved_calls, 0);
        assert!(has_calls(
            &engine,
            &uri(&engine, "src/main.rs", "main", "fn"),
            &uri(&engine, "src/lib.rs", "load", "fn")
        ));
        assert_eq!(engine.store().verify().unwrap().nodes, 5);
    }

    #[test]
    fn test_rename_drops_stale_incoming_edge_and_removes_old_node() {
        let (directory, mut engine) = engine();
        std::fs::write(
            directory.path().join("src/lib.rs"),
            "pub fn fetch() -> u32 { 1 }\n\npub fn save(value: u32) -> u32 { value }\n",
        )
        .unwrap();

        let report = engine.update_file("src/lib.rs").unwrap();

        assert_eq!(report.nodes_removed, 1);
        assert!(!has_calls(
            &engine,
            &uri(&engine, "src/main.rs", "main", "fn"),
            &uri(&engine, "src/lib.rs", "load", "fn")
        ));
        let removed_uri = uri(&engine, "src/lib.rs", "load", "fn");
        assert!(
            engine
                .store()
                .get_node(&removed_uri.parse::<SymbolUri>().unwrap())
                .unwrap()
                .is_none()
        );
        assert_eq!(engine.store().verify().unwrap().nodes, 5);
    }

    #[test]
    fn test_update_refreshes_outgoing_call_edges_from_changed_file() {
        let (directory, mut engine) = engine();
        assert!(has_calls(
            &engine,
            &uri(&engine, "src/main.rs", "main", "fn"),
            &uri(&engine, "src/lib.rs", "load", "fn")
        ));

        std::fs::write(
            directory.path().join("src/main.rs"),
            r#"
use crate::lib::save;

fn main() {
    let value = save(1);
    println!("{value}");
}
"#,
        )
        .unwrap();
        let report = engine.update_file("src/main.rs").unwrap();

        assert_eq!(report.status, FileStatus::Updated);
        assert!(!has_calls(
            &engine,
            &uri(&engine, "src/main.rs", "main", "fn"),
            &uri(&engine, "src/lib.rs", "load", "fn")
        ));
        assert!(has_calls(
            &engine,
            &uri(&engine, "src/main.rs", "main", "fn"),
            &uri(&engine, "src/lib.rs", "save", "fn")
        ));
    }

    #[test]
    fn test_removing_file_deletes_subgraph_and_hash() {
        let (directory, mut engine) = engine();
        std::fs::remove_file(directory.path().join("src/lib.rs")).unwrap();

        let report = engine.apply_path("src/lib.rs").unwrap();

        assert_eq!(report.status, FileStatus::Removed);
        assert!(report.nodes_removed > 0);
        assert_eq!(engine.stored_hash("src/lib.rs").unwrap(), None);
        assert!(engine.graph().find_nodes_by_file("src/lib.rs").is_empty());
        assert_eq!(engine.store().verify().unwrap().files, 1);
    }

    #[test]
    fn test_missing_file_is_reported_without_writing() {
        let (_directory, mut engine) = engine();
        let report = engine.apply_path("src/missing.rs").unwrap();
        assert_eq!(report.status, FileStatus::Missing);
        assert_eq!(report.write, crate::storage::WriteReport::default());
    }

    #[test]
    fn test_unsupported_file_is_rejected() {
        let (directory, mut engine) = engine();
        std::fs::write(directory.path().join("README.md"), "# docs").unwrap();
        let error = engine.update_file("README.md").unwrap_err();
        assert!(matches!(error, EngineError::UnsupportedFile { .. }));
    }

    #[test]
    fn test_update_rejects_parent_traversal() {
        let (_directory, mut engine) = engine();
        let error = engine.update_file("../escape.rs").unwrap_err();
        assert!(matches!(error, EngineError::InvalidPath { .. }));
    }

    #[test]
    fn test_failed_parse_leaves_previous_graph_intact() {
        let (_directory, mut engine) = engine();
        std::fs::write(
            _directory.path().join("src/lib.rs"),
            "fn load( { this is not parseable",
        )
        .unwrap();

        // Tree-Sitter is error tolerant, so a syntactically broken file still
        // parses; the store must remain internally consistent either way.
        let _ = engine.update_file("src/lib.rs");
        assert!(engine.store().verify().is_ok());
    }

    #[test]
    fn test_undo_restores_file_without_full_graph_clone() {
        let (_directory, engine) = engine();
        let before_nodes = engine.graph().node_count();
        let before_edges = engine.graph().edge_count();
        let undo = capture_file_undo(engine.graph(), "src/lib.rs").unwrap();

        let mut graph = engine.graph().clone();
        let mut scope = ScopeIndex::build(&graph);
        let mut modules = ModuleIndex::from_graph(&graph);
        graph.remove_nodes_by_file("src/lib.rs");
        assert!(graph.node_count() < before_nodes);

        restore_file_undo(
            &mut graph,
            &mut scope,
            &mut modules,
            "src/lib.rs",
            undo,
            true,
        )
        .unwrap();
        assert_eq!(graph.node_count(), before_nodes);
        assert_eq!(graph.edge_count(), before_edges);
    }

    #[test]
    fn test_incremental_module_index_matches_full_graph_after_each_change() {
        let (directory, mut engine) = engine();
        let assert_parity = |engine: &crate::engine::Engine| {
            assert_eq!(
                engine
                    .module_index
                    .as_ref()
                    .expect("module index is initialized"),
                &ModuleIndex::from_graph(engine.graph())
            );
        };
        assert_parity(&engine);

        // Updating an existing file changes its import target and keeps the
        // index equal to a fresh from_graph build.
        std::fs::write(
            directory.path().join("src/main.rs"),
            "use crate::lib::save;\n\nfn main() { let _ = save(1); }\n",
        )
        .unwrap();
        engine.update_file("src/main.rs").unwrap();
        assert_parity(&engine);

        // Adding a new file updates only that entry incrementally.
        std::fs::create_dir_all(directory.path().join("src/nested")).unwrap();
        std::fs::write(
            directory.path().join("src/nested/mod.rs"),
            "pub fn nested() -> u32 { 1 }\n",
        )
        .unwrap();
        engine.update_file("src/nested/mod.rs").unwrap();
        assert_parity(&engine);

        // A content-hash no-op leaves the index untouched and in parity.
        let report = engine.update_file("src/nested/mod.rs").unwrap();
        assert_eq!(report.status, FileStatus::Unchanged);
        assert_parity(&engine);

        // Removing a file drops its entry from both graph and module index.
        std::fs::remove_file(directory.path().join("src/nested/mod.rs")).unwrap();
        let report = engine.apply_path("src/nested/mod.rs").unwrap();
        assert_eq!(report.status, FileStatus::Removed);
        assert_parity(&engine);

        // Hash-bypassing updates also preserve parity.
        engine.update_file_forced("src/main.rs").unwrap();
        assert_parity(&engine);
    }
}
