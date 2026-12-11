//! Whole-repository indexing.
//!
//! Rebuilds the graph from the files currently on disk, then commits it as one
//! replacement batch. Used to bootstrap the graph before incremental hooks take
//! over, and as the recovery path when the store is missing or stale.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

use crate::graph::MemoryGraph;
use crate::parser::LanguageRegistry;
use crate::resolver::Linker;
use crate::storage::{GraphStore, WriteBatch};

use super::enrich::{EnrichmentReport, ModuleIndex, link_imports, link_return_types};
use super::error::EngineError;
use super::invalidator::file_hash_key;
use super::{all_graph_edges, hash_source, read_source, set_repo_meta};

/// Directories that never contain source to index.
const SKIPPED_DIRECTORIES: &[&str] = &[
    ".git",
    ".kg",
    ".rusty",
    ".hg",
    ".svn",
    "target",
    "node_modules",
    "dist",
    "build",
    "vendor",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".idea",
    ".vscode",
];

/// Options controlling full-repository file discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryOptions {
    /// Honor `.gitignore`, `.git/info/exclude`, `.ignore`, and `.kgignore`.
    pub use_ignore: bool,
    /// Additional repository-relative directories to prune (for example a
    /// custom engine store directory).
    pub extra_skipped_paths: Vec<String>,
    /// Custom ignore filenames in addition to the standard VCS files. Defaults
    /// to `.kgignore`; a host application can add its own name, such as
    /// `.rustyignore`.
    pub ignore_filenames: Vec<String>,
}

impl Default for DiscoveryOptions {
    fn default() -> Self {
        Self {
            use_ignore: true,
            extra_skipped_paths: Vec::new(),
            ignore_filenames: vec![".kgignore".to_string()],
        }
    }
}

/// Summary of one full index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndexReport {
    /// Files parsed and written.
    pub files_indexed: usize,
    /// Previously indexed files that no longer exist on disk.
    pub files_removed: usize,
    /// Nodes written by the replacement batch.
    pub nodes_written: usize,
    /// Edges written by the replacement batch.
    pub edges_written: usize,
    /// Call sites linked across the repository.
    pub resolved_calls: usize,
    /// Call sites that stayed unresolved.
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

/// List supported source files under `repo_root`, sorted for determinism.
///
/// Symlinks are not followed. Hidden engine/VCS metadata and common build
/// output directories are pruned. `.gitignore`, `.git/info/exclude`, `.ignore`,
/// and `.kgignore` are honored.
pub fn discover_source_files(
    repo_root: &Path,
    registry: &LanguageRegistry,
) -> Result<Vec<String>, EngineError> {
    discover_source_files_with_options(repo_root, registry, &DiscoveryOptions::default())
}

/// List supported source files with explicit discovery options.
pub fn discover_source_files_with_options(
    repo_root: &Path,
    registry: &LanguageRegistry,
    options: &DiscoveryOptions,
) -> Result<Vec<String>, EngineError> {
    let mut files = Vec::new();
    let root = repo_root.to_path_buf();
    let extra_skipped: Vec<PathBuf> = options
        .extra_skipped_paths
        .iter()
        .map(|path| root.join(path))
        .collect();

    let mut builder = WalkBuilder::new(repo_root);
    builder
        .follow_links(false)
        .hidden(false)
        .parents(false)
        .require_git(false)
        .git_ignore(options.use_ignore)
        .git_global(false)
        .git_exclude(options.use_ignore)
        .ignore(options.use_ignore);
    if options.use_ignore {
        for filename in &options.ignore_filenames {
            builder.add_custom_ignore_filename(filename.as_str());
        }
    }

    let extra_skipped_for_filter = extra_skipped.clone();
    let root_for_filter = repo_root.to_path_buf();
    builder
        .filter_entry(move |entry| !is_skipped(entry, &root_for_filter, &extra_skipped_for_filter));

    for entry in builder.build() {
        let entry = entry.map_err(|source| EngineError::InspectFile {
            path: repo_root.display().to_string(),
            source: std::io::Error::other(source.to_string()),
        })?;
        if !entry
            .file_type()
            .is_some_and(|file_type| file_type.is_file())
        {
            continue;
        }

        let relative =
            entry
                .path()
                .strip_prefix(repo_root)
                .map_err(|_| EngineError::InvalidPath {
                    path: entry.path().display().to_string(),
                    reason: "file is outside the repository root".to_string(),
                })?;
        let Some(relative) = relative.to_str() else {
            return Err(EngineError::InvalidPath {
                path: entry.path().display().to_string(),
                reason: "path is not valid UTF-8".to_string(),
            });
        };
        let relative = relative.replace('\\', "/");

        if registry.adapter_for_path(&relative).is_none() {
            continue;
        }
        if !files.contains(&relative) {
            files.push(relative);
        }
    }

    files.sort();
    Ok(files)
}

fn is_skipped(entry: &ignore::DirEntry, repo_root: &Path, extra_skipped: &[PathBuf]) -> bool {
    if entry.depth() == 0 {
        return false;
    }
    let Some(file_type) = entry.file_type() else {
        return false;
    };
    if !file_type.is_dir() {
        return false;
    }

    let path = entry.path();
    if extra_skipped
        .iter()
        .any(|skipped| path == skipped || path.starts_with(skipped))
    {
        return true;
    }

    let relative = path.strip_prefix(repo_root).unwrap_or(path);
    relative
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SKIPPED_DIRECTORIES.contains(&name))
}

/// Shared ignore-rule evaluator for both full discovery and incremental hooks.
pub(crate) struct IgnoreMatcher {
    repo_root: PathBuf,
    use_ignore: bool,
    ignore_filenames: Vec<String>,
    extra_skipped: Vec<String>,
}

impl IgnoreMatcher {
    pub(crate) fn new(
        repo_root: PathBuf,
        use_ignore: bool,
        ignore_filenames: Vec<String>,
        extra_skipped: Vec<String>,
    ) -> Self {
        Self {
            repo_root,
            use_ignore,
            ignore_filenames,
            extra_skipped,
        }
    }

    pub(crate) fn is_ignored(&self, relative: &str) -> bool {
        let normalized = relative.replace('\\', "/");
        if self.extra_skipped.iter().any(|skipped| {
            normalized == *skipped || normalized.starts_with(&format!("{skipped}/"))
        }) {
            return true;
        }

        let rel_path = Path::new(&normalized);
        if rel_path.components().any(|component| {
            component
                .as_os_str()
                .to_str()
                .is_some_and(|name| SKIPPED_DIRECTORIES.contains(&name))
        }) {
            return true;
        }

        if !self.use_ignore {
            return false;
        }

        let mut builder = ignore::gitignore::GitignoreBuilder::new(&self.repo_root);
        let mut dirs = vec![self.repo_root.clone()];
        if let Some(parent) = rel_path.parent() {
            let mut cur = self.repo_root.clone();
            for comp in parent.components() {
                cur.push(comp);
                dirs.push(cur.clone());
            }
        }

        for dir in &dirs {
            for name in [".gitignore", ".ignore"]
                .into_iter()
                .chain(self.ignore_filenames.iter().map(String::as_str))
            {
                let ignore_file = dir.join(name);
                if ignore_file.is_file() {
                    let _ = builder.add(&ignore_file);
                }
            }
        }

        for exclude in [
            self.repo_root.join(".git").join("info").join("exclude"),
            self.repo_root.join(".rusty").join("info").join("exclude"),
        ] {
            if exclude.is_file() {
                let _ = builder.add(&exclude);
            }
        }

        let Ok(matcher) = builder.build() else {
            return false;
        };
        matcher
            .matched_path_or_any_parents(self.repo_root.join(rel_path), false)
            .is_ignore()
    }
}

/// Replace the stored graph with a fresh index of `repo_root`.
pub(crate) fn rebuild(
    graph: &mut MemoryGraph,
    store: &GraphStore,
    registry: &LanguageRegistry,
    linker: &Linker,
    repo_root: &Path,
    repo_name: &str,
    options: &DiscoveryOptions,
) -> Result<IndexReport, EngineError> {
    let files = discover_source_files_with_options(repo_root, registry, options)?;
    let mut fresh = MemoryGraph::new();
    let mut extractions = Vec::with_capacity(files.len());
    let mut hashes = BTreeMap::new();

    for file_path in &files {
        let full = repo_root.join(file_path);
        let source = read_source(&full, file_path)?;
        let adapter =
            registry
                .adapter_for_path(file_path)
                .ok_or_else(|| EngineError::UnsupportedFile {
                    path: file_path.clone(),
                })?;
        let extraction = adapter.parse_file(repo_name, file_path, &source)?;

        for node in &extraction.nodes {
            fresh.add_node(node.clone())?;
        }
        for edge in &extraction.local_edges {
            fresh.add_edge(edge.clone())?;
        }

        hashes.insert(file_path.clone(), hash_source(&source));
        extractions.push((file_path.clone(), extraction));
    }

    let resolution = linker.link_extractions(&mut fresh, &extractions)?;

    let module_index = ModuleIndex::build(files.iter().cloned());
    let mut enrichment = EnrichmentReport::default();
    for (file_path, extraction) in &extractions {
        enrichment.merge(link_imports(
            &mut fresh,
            repo_name,
            &module_index,
            file_path,
            &extraction.imports,
        )?);
    }
    for file_path in &files {
        enrichment.returns_linked += link_return_types(&mut fresh, file_path)?;
    }

    let old_files: Vec<String> = graph
        .graph()
        .node_weights()
        .map(|node| node.file_path().to_string())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    let nodes: Vec<_> = fresh.graph().node_weights().cloned().collect();
    let edges = all_graph_edges(&fresh)?;

    let mut batch = WriteBatch::new();
    for file_path in &old_files {
        batch.remove_file(file_path.clone());
    }
    for node in &nodes {
        batch.put_node(node.clone());
    }
    for edge in &edges {
        batch.put_edge(edge.clone());
    }
    for (file_path, hash) in &hashes {
        batch.set_meta(file_hash_key(file_path), hash.clone());
    }
    for file_path in &old_files {
        if !hashes.contains_key(file_path) {
            batch.remove_meta(file_hash_key(file_path));
        }
    }
    set_repo_meta(&mut batch, repo_name);

    let write = store.write_batch(&batch)?;
    *graph = fresh;

    Ok(IndexReport {
        files_indexed: hashes.len(),
        files_removed: old_files
            .iter()
            .filter(|path| !hashes.contains_key(*path))
            .count(),
        nodes_written: nodes.len(),
        edges_written: edges.len(),
        resolved_calls: resolution.resolved_count(),
        unresolved_calls: resolution.unresolved_count(),
        imports_linked: enrichment.imports_linked,
        unresolved_imports: enrichment.unresolved_imports,
        returns_linked: enrichment.returns_linked,
        write,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(root: &Path, path: &str, contents: &str) {
        let full = root.join(path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(full, contents).unwrap();
    }

    fn engine() -> (tempfile::TempDir, crate::engine::Engine) {
        let directory = tempdir().unwrap();
        write(
            directory.path(),
            "src/lib.rs",
            "pub fn load() -> u32 { 1 }\n\npub fn save(value: u32) -> u32 { value }\n",
        );
        write(
            directory.path(),
            "src/main.rs",
            "use crate::lib::load;\n\nfn main() { let _ = load(); }\n",
        );
        write(
            directory.path(),
            "web/app.tsx",
            "export function App() { return null; }\n",
        );
        write(directory.path(), "README.md", "# not source\n");
        write(directory.path(), ".git/config", "ignored\n");
        let engine = crate::engine::Engine::open(directory.path()).unwrap();
        (directory, engine)
    }

    #[test]
    fn test_discover_source_files_filters_and_sorts() {
        let (directory, _engine) = engine();
        let registry = LanguageRegistry::new().unwrap();
        let files = discover_source_files(directory.path(), &registry).unwrap();

        assert_eq!(
            files,
            vec!["src/lib.rs", "src/main.rs", "web/app.tsx"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_index_repository_builds_graph_and_cross_file_calls() {
        let (_directory, mut engine) = engine();
        let report = engine.index_repository().unwrap();

        assert_eq!(report.files_indexed, 3);
        assert_eq!(report.files_removed, 0);
        assert!(report.resolved_calls >= 1);
        assert!(engine.graph().node_count() >= 6);
        assert!(engine.graph().edge_count() >= 3);
        assert_eq!(engine.store().verify().unwrap().files, 3);
        assert_eq!(
            engine.store().repo_name().unwrap().as_deref(),
            Some(engine.repo_name())
        );
    }

    #[test]
    fn test_reindex_removes_deleted_files_and_stale_hashes() {
        let (directory, mut engine) = engine();
        engine.index_repository().unwrap();
        std::fs::remove_file(directory.path().join("web/app.tsx")).unwrap();

        let report = engine.index_repository().unwrap();

        assert_eq!(report.files_indexed, 2);
        assert_eq!(report.files_removed, 1);
        assert_eq!(engine.stored_hash("web/app.tsx").unwrap(), None);
        assert!(engine.graph().find_nodes_by_file("web/app.tsx").is_empty());
        assert_eq!(engine.store().verify().unwrap().files, 2);
    }

    #[test]
    fn test_reindex_is_deterministic() {
        let (_directory, mut engine) = engine();
        let first = engine.index_repository().unwrap();
        let first_graph = engine.graph().clone();
        let second = engine.index_repository().unwrap();

        assert_eq!(first.files_indexed, second.files_indexed);
        assert_eq!(first.nodes_written, second.nodes_written);
        assert_eq!(first.edges_written, second.edges_written);
        assert_eq!(first_graph.node_count(), engine.graph().node_count());
        assert_eq!(first_graph.edge_count(), engine.graph().edge_count());
    }

    #[test]
    fn test_reindex_preserves_store_on_parse_path_failure() {
        let (_directory, mut engine) = engine();
        engine.index_repository().unwrap();
        let before = engine.store().verify().unwrap();

        // A file outside the repository is rejected before any write.
        let error = engine.update_file("../escape.rs").unwrap_err();
        assert!(matches!(error, EngineError::InvalidPath { .. }));
        assert_eq!(engine.store().verify().unwrap(), before);
    }

    #[test]
    fn test_index_report_is_default_when_nothing_changes() {
        let directory = tempdir().unwrap();
        let mut engine = crate::engine::Engine::open(directory.path()).unwrap();
        let report = engine.index_repository().unwrap();

        assert_eq!(
            report,
            IndexReport {
                files_indexed: 0,
                files_removed: 0,
                nodes_written: 0,
                edges_written: 0,
                resolved_calls: 0,
                unresolved_calls: 0,
                imports_linked: 0,
                unresolved_imports: 0,
                returns_linked: 0,
                write: Default::default(),
            }
        );
    }

    #[test]
    fn test_skipped_directories_are_not_indexed() {
        let directory = tempdir().unwrap();
        write(directory.path(), "target/generated.rs", "fn generated() {}");
        write(
            directory.path(),
            "node_modules/pkg/index.ts",
            "export const x = 1;",
        );
        write(directory.path(), "src/lib.rs", "pub fn real() {}");
        let registry = LanguageRegistry::new().unwrap();

        let files = discover_source_files(directory.path(), &registry).unwrap();
        assert_eq!(files, vec!["src/lib.rs".to_string()]);
    }

    #[test]
    fn test_empty_source_file_produces_file_node() {
        let directory = tempdir().unwrap();
        write(directory.path(), "src/empty.rs", "");
        let mut engine = crate::engine::Engine::open(directory.path()).unwrap();

        let report = engine.index_repository().unwrap();

        assert_eq!(report.files_indexed, 1);
        assert_eq!(engine.graph().node_count(), 1);
        assert_eq!(engine.graph().find_nodes_by_file("src/empty.rs").len(), 1);
    }

    #[test]
    fn test_discovery_respects_gitignore_and_kgignore() {
        let directory = tempdir().unwrap();
        write(directory.path(), ".gitignore", "src/ignored.rs\n");
        write(directory.path(), ".kgignore", "src/custom.rs\n");
        write(directory.path(), "src/kept.rs", "pub fn kept() {}");
        write(directory.path(), "src/ignored.rs", "pub fn ignored() {}");
        write(directory.path(), "src/custom.rs", "pub fn custom() {}");
        let registry = LanguageRegistry::new().unwrap();

        let files = discover_source_files(directory.path(), &registry).unwrap();
        assert_eq!(files, vec!["src/kept.rs".to_string()]);

        let options = DiscoveryOptions {
            use_ignore: false,
            ..DiscoveryOptions::default()
        };
        let files =
            discover_source_files_with_options(directory.path(), &registry, &options).unwrap();
        assert_eq!(
            files,
            vec![
                "src/custom.rs".to_string(),
                "src/ignored.rs".to_string(),
                "src/kept.rs".to_string()
            ]
        );
    }

    #[test]
    fn test_discovery_honors_custom_ignore_filename() {
        let directory = tempdir().unwrap();
        write(directory.path(), ".rustyignore", "src/runtime.rs\n");
        write(directory.path(), ".kgignore", "src/kg.rs\n");
        write(directory.path(), "src/kept.rs", "pub fn kept() {}");
        write(directory.path(), "src/runtime.rs", "pub fn runtime() {}");
        write(directory.path(), "src/kg.rs", "pub fn kg_only() {}");
        let registry = LanguageRegistry::new().unwrap();

        // Default discovery knows only `.kgignore`.
        let files = discover_source_files(directory.path(), &registry).unwrap();
        assert_eq!(
            files,
            vec!["src/kept.rs".to_string(), "src/runtime.rs".to_string()]
        );

        // A host can add its own ignore filename.
        let options = DiscoveryOptions {
            ignore_filenames: vec![".kgignore".to_string(), ".rustyignore".to_string()],
            ..DiscoveryOptions::default()
        };
        let files =
            discover_source_files_with_options(directory.path(), &registry, &options).unwrap();
        assert_eq!(files, vec!["src/kept.rs".to_string()]);
    }

    #[test]
    fn test_discovery_prunes_extra_store_paths() {
        let directory = tempdir().unwrap();
        write(directory.path(), "src/lib.rs", "pub fn real() {}");
        write(
            directory.path(),
            "custom-store/graph.rs",
            "pub fn stale() {}",
        );
        let registry = LanguageRegistry::new().unwrap();
        let options = DiscoveryOptions {
            extra_skipped_paths: vec!["custom-store".to_string()],
            ..DiscoveryOptions::default()
        };

        let files =
            discover_source_files_with_options(directory.path(), &registry, &options).unwrap();

        assert_eq!(files, vec!["src/lib.rs".to_string()]);
    }

    #[test]
    fn test_index_repository_links_imports_and_counts_unresolved() {
        use crate::model::{EdgeKind, SymbolUri};

        let directory = tempdir().unwrap();
        write(
            directory.path(),
            "src/lib.rs",
            "pub fn load() -> u32 { 1 }\n",
        );
        write(
            directory.path(),
            "src/main.rs",
            "use crate::lib::load;\nuse external_crate::Thing;\n\nfn main() { let _ = load(); }\n",
        );
        let mut engine = crate::engine::Engine::open(directory.path()).unwrap();
        let report = engine.index_repository().unwrap();

        assert!(report.imports_linked >= 1);
        assert!(report.unresolved_imports >= 1);

        let main_uri = SymbolUri::for_file(engine.repo_name(), "src/main.rs").unwrap();
        let lib_uri = SymbolUri::for_file(engine.repo_name(), "src/lib.rs").unwrap();
        let main_index = engine.graph().get_node_index(&main_uri).unwrap();
        assert!(
            engine
                .graph()
                .outgoing_edges(main_index)
                .any(|(node, edge)| { node.uri() == &lib_uri && edge.kind() == EdgeKind::Imports })
        );
    }

    #[test]
    fn test_index_repository_links_unique_local_return_types() {
        use crate::model::EdgeKind;

        let directory = tempdir().unwrap();
        write(
            directory.path(),
            "src/lib.rs",
            "pub struct Item;\n\npub fn load() -> Item { Item }\n",
        );
        let mut engine = crate::engine::Engine::open(directory.path()).unwrap();
        let report = engine.index_repository().unwrap();

        assert!(report.returns_linked >= 1);
        let load = engine
            .graph()
            .find_nodes_by_name("load")
            .iter()
            .copied()
            .find_map(|index| engine.graph().get_node(index).cloned())
            .unwrap();
        let item = engine
            .graph()
            .find_nodes_by_name("Item")
            .iter()
            .copied()
            .find_map(|index| engine.graph().get_node(index).cloned())
            .unwrap();
        let load_index = engine.graph().get_node_index(load.uri()).unwrap();
        assert!(
            engine
                .graph()
                .outgoing_edges(load_index)
                .any(|(node, edge)| {
                    node.uri() == item.uri() && edge.kind() == EdgeKind::ReturnsType
                })
        );
    }
}
