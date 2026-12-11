//! Incremental indexing engine.
//!
//! Phases 1–4 provide the pieces: Tree-Sitter parsing, two-pass symbol
//! resolution, an in-memory graph, and atomic `redb` persistence. This module
//! joins them into file-level operations:
//!
//! - [`Engine::index_repository`] rebuilds the whole graph once with
//!   ignore-aware discovery (`DiscoveryOptions`);
//! - [`Engine::update_file`] re-parses one changed file, patches its nodes and
//!   incident edges, re-links its calls and imports, and commits atomically;
//! - [`Engine::remove_file`] deletes a file's subgraph;
//! - [`Engine::run_hook`] applies the same operations to structured VCS changes.
//!
//! The engine keeps one [`MemoryGraph`] alive for the lifetime of the process
//! and mirrors it to a [`GraphStore`]. Incremental updates are therefore
//! bounded by the changed file, not by repository size. Each engine also holds
//! an advisory lock on its store, so two writers cannot race from stale
//! snapshots. The default layout is `.kg/graph.redb`; [`EngineConfig`] moves it
//! without changing call sites.

mod config;
mod enrich;
mod error;
mod indexer;
mod invalidator;
pub(crate) mod lock;
mod vcs_hook;

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::graph::{GraphEdge, MemoryGraph};
use crate::model::{CodeEdge, CodeEntityNode};
use crate::parser::LanguageRegistry;
use crate::query::{QueryConfig, QueryEngine};
use crate::resolver::{Linker, ScopeIndex};
use crate::storage::{GraphStore, META_REPO_NAME};

pub use config::{DEFAULT_GRAPH_FILE, DEFAULT_STORE_DIR, EngineConfig};
pub use enrich::EnrichmentReport;
pub use error::EngineError;
pub use indexer::{
    DiscoveryOptions, IndexReport, discover_source_files, discover_source_files_with_options,
};
pub use invalidator::{FileStatus, FileUpdateReport, META_FILE_HASH_PREFIX, file_hash_key};
pub use vcs_hook::{
    ChangeStatus, FileChange, HookEvent, HookFailure, HookReport, HookRequest, VcsKind,
    discover_changed_files, discover_changes, parse_changed_paths, parse_git_status, run_hook,
};

/// The incremental code-knowledge-graph engine.
///
/// `Engine` owns the active [`MemoryGraph`] and the [`GraphStore`] it is
/// mirrored to. It is intentionally single-writer: redb already serializes
/// writers, and one engine instance keeps the in-memory indexes coherent with
/// the last committed batch.
pub struct Engine {
    repo_root: PathBuf,
    repo_name: String,
    store: GraphStore,
    graph: MemoryGraph,
    registry: LanguageRegistry,
    linker: Linker,
    scope_index: ScopeIndex,
    config: EngineConfig,
    graph_path: PathBuf,
    /// Repository-relative store directory, when the store lives inside the
    /// repository. Used to reject indexing engine metadata.
    store_dir_relative: Option<String>,
    _lock: lock::StoreLock,
}

impl Engine {
    /// Open (or create) the graph store for a repository with default options.
    ///
    /// The repository root must exist. The database is created at
    /// `.kg/graph.redb`; `.kg` itself is created if missing, so calling
    /// `kg init` first is optional but recommended.
    pub fn open(repo_root: impl AsRef<Path>) -> Result<Self, EngineError> {
        Self::open_with_config(repo_root, EngineConfig::default())
    }

    /// Open (or create) the graph store with explicit layout options.
    ///
    /// The engine holds an advisory lock for its lifetime. A second engine on
    /// the same store fails with [`EngineError::StoreBusy`] instead of silently
    /// working from a stale in-memory snapshot.
    pub fn open_with_config(
        repo_root: impl AsRef<Path>,
        config: EngineConfig,
    ) -> Result<Self, EngineError> {
        Self::open_internal(repo_root, config, false)
    }

    /// Open the graph store with a shared read-only lock for concurrent queries,
    /// status checks, and exports.
    pub fn open_readonly(
        repo_root: impl AsRef<Path>,
        config: EngineConfig,
    ) -> Result<Self, EngineError> {
        Self::open_internal(repo_root, config, true)
    }

    fn open_internal(
        repo_root: impl AsRef<Path>,
        config: EngineConfig,
        readonly: bool,
    ) -> Result<Self, EngineError> {
        let input = repo_root.as_ref();
        let _span = tracing::info_span!("engine.open", repo = %input.display(), readonly).entered();
        let repo_root = input
            .canonicalize()
            .map_err(|source| EngineError::InspectFile {
                path: input.display().to_string(),
                source,
            })?;
        if !repo_root.is_dir() {
            return Err(EngineError::InvalidPath {
                path: repo_root.display().to_string(),
                reason: "repository root is not a directory".to_string(),
            });
        }
        if config.graph_file.as_os_str().is_empty() {
            return Err(EngineError::InvalidConfig {
                reason: "graph file name must not be empty".to_string(),
            });
        }

        let raw_store_dir = config.resolve_store_dir(&repo_root);
        let store_dir = resolve_existing_prefix(&raw_store_dir).unwrap_or(raw_store_dir);
        let store_dir_relative = store_dir
            .strip_prefix(&repo_root)
            .ok()
            .and_then(|path| path.to_str())
            .map(|path| path.replace('\\', "/"))
            .filter(|path| !path.is_empty());

        let _lock = if readonly {
            lock::StoreLock::acquire_shared(&store_dir)?
        } else {
            lock::StoreLock::acquire(&store_dir)?
        };
        let graph_path = store_dir.join(&config.graph_file);
        let store = match GraphStore::open(&graph_path) {
            Ok(store) => store,
            Err(
                crate::storage::StorageError::SchemaTooNew { .. }
                | crate::storage::StorageError::SchemaTooOld { .. }
                | crate::storage::StorageError::CorruptMetadata { .. },
            ) => {
                if readonly {
                    return Err(EngineError::StoreIncompatible {
                        reason: format!(
                            "knowledge graph store at '{}' needs a rebuild; run `rusty graph index`",
                            graph_path.display()
                        ),
                    });
                }
                let backup = rotated_backup_path(&graph_path);
                let _ = std::fs::copy(&graph_path, &backup);
                let _ = std::fs::remove_file(&graph_path);
                tracing::warn!(
                    path = %graph_path.display(),
                    backup = %backup.display(),
                    "rebuilding incompatible knowledge graph store"
                );
                let rebuilt = GraphStore::open(&graph_path)?;
                rebuilt.set_stale(true)?;
                rebuilt
            }
            Err(error) => return Err(error.into()),
        };
        let stored_repo_name = store.repo_name()?;
        if let (Some(stored), Some(requested)) = (&stored_repo_name, &config.repo_name)
            && stored != requested
        {
            return Err(EngineError::InvalidConfig {
                reason: format!(
                    "store '{}' already belongs to repository '{stored}', not '{requested}'",
                    graph_path.display()
                ),
            });
        }
        let repo_name = match stored_repo_name.or_else(|| config.repo_name.clone()) {
            Some(name) => name,
            None => derive_repo_name(&repo_root),
        };
        let graph = store.load_graph()?;
        let registry = LanguageRegistry::new()?;
        let scope_index = ScopeIndex::build(&graph);

        Ok(Self {
            repo_root,
            repo_name,
            store,
            graph,
            registry,
            linker: Linker::default(),
            scope_index,
            config,
            graph_path,
            store_dir_relative,
            _lock,
        })
    }

    /// Repository root supplied at open time.
    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    /// Repository name embedded in symbol URIs.
    pub fn repo_name(&self) -> &str {
        &self.repo_name
    }

    /// Options used to open this engine.
    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    /// Resolved store directory.
    pub fn store_dir(&self) -> PathBuf {
        self.config.resolve_store_dir(&self.repo_root)
    }

    /// Path of the backing `redb` database.
    pub fn store_path(&self) -> PathBuf {
        self.graph_path.clone()
    }

    /// Read-only access to the active graph.
    pub fn graph(&self) -> &MemoryGraph {
        &self.graph
    }

    /// Build a read-only query engine over the active graph.
    ///
    /// The returned facade enforces the Phase 6 traversal caps and uses this
    /// engine's repository name in overview output.
    pub fn query(&self) -> QueryEngine<'_> {
        QueryEngine::new(
            &self.graph,
            QueryConfig {
                repo_name: Some(self.repo_name.clone()),
                ..QueryConfig::default()
            },
        )
    }

    /// Read-only access to the persistent store.
    pub fn store(&self) -> &GraphStore {
        &self.store
    }

    /// Replace the confidence policy used for cross-file call linking.
    pub fn set_linker(&mut self, linker: Linker) {
        self.linker = linker;
    }

    /// Rebuild the whole graph from the files currently on disk.
    ///
    /// Files belonging to unsupported languages are skipped. A read, parse, or
    /// resolution failure aborts the rebuild before the store is touched, so a
    /// failed rebuild leaves the previous graph intact.
    pub fn index_repository(&mut self) -> Result<IndexReport, EngineError> {
        let _span = tracing::info_span!(
            "engine.index",
            repo = %self.repo_root.display(),
            store = %self.graph_path.display()
        )
        .entered();
        let report = indexer::rebuild(
            &mut self.graph,
            &self.store,
            &self.registry,
            &self.linker,
            &self.repo_root,
            &self.repo_name,
            &DiscoveryOptions {
                use_ignore: self.config.use_ignore,
                extra_skipped_paths: self.store_dir_relative.iter().cloned().collect::<Vec<_>>(),
                ignore_filenames: self.config.ignore_filenames.clone(),
            },
        )?;
        self.scope_index = ScopeIndex::build(&self.graph);
        Ok(report)
    }

    /// Incrementally update one file from its current contents on disk.
    ///
    /// If the stored content hash matches, the file is not re-parsed and no
    /// write occurs. If the path does not exist, it is treated as a deletion.
    pub fn apply_path(&mut self, path: impl AsRef<Path>) -> Result<FileUpdateReport, EngineError> {
        let relative = self.normalize_path(path.as_ref())?;
        let full = self.repo_root.join(&relative);

        match std::fs::metadata(&full) {
            Ok(metadata) if metadata.is_file() => self.update_file(&relative),
            Ok(_) => Err(EngineError::InvalidPath {
                path: relative,
                reason: "path is not a regular file".to_string(),
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.remove_file(&relative)
            }
            Err(source) => Err(EngineError::InspectFile {
                path: full.display().to_string(),
                source,
            }),
        }
    }

    /// Re-parse one file from caller-provided content without reading the worktree.
    pub fn update_file_content(
        &mut self,
        path: impl AsRef<Path>,
        source: &str,
    ) -> Result<FileUpdateReport, EngineError> {
        let relative = self.normalize_path(path.as_ref())?;
        let _span = tracing::info_span!("engine.update_content", file = %relative).entered();

        invalidator::update_file(
            &mut self.graph,
            &self.store,
            &self.registry,
            &self.linker,
            &mut self.scope_index,
            &self.repo_name,
            &relative,
            source,
            false,
        )
    }

    /// Re-parse one file and patch its subgraph.
    ///
    /// `path` may be absolute or relative to the repository root. Paths outside
    /// the repository, parent traversal, and engine/VCS metadata are rejected.
    pub fn update_file(&mut self, path: impl AsRef<Path>) -> Result<FileUpdateReport, EngineError> {
        self.update_file_with_options(path, false)
    }

    /// Update a file while bypassing the content-hash short circuit.
    ///
    /// Useful after changing resolver policy: the on-disk contents may be
    /// unchanged, but the derived edges must be rebuilt.
    pub fn update_file_forced(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<FileUpdateReport, EngineError> {
        self.update_file_with_options(path, true)
    }

    fn update_file_with_options(
        &mut self,
        path: impl AsRef<Path>,
        force: bool,
    ) -> Result<FileUpdateReport, EngineError> {
        let relative = self.normalize_path(path.as_ref())?;
        let _span = tracing::info_span!("engine.update", file = %relative, force).entered();
        let full = self.repo_root.join(&relative);
        self.ensure_within_repository(&full, &relative)?;
        let source = read_source(&full, &relative)?;

        invalidator::update_file(
            &mut self.graph,
            &self.store,
            &self.registry,
            &self.linker,
            &mut self.scope_index,
            &self.repo_name,
            &relative,
            &source,
            force,
        )
    }

    /// Remove a file's nodes, incident edges, and stored content hash.
    pub fn remove_file(&mut self, path: impl AsRef<Path>) -> Result<FileUpdateReport, EngineError> {
        let relative = self.normalize_path(path.as_ref())?;
        let _span = tracing::info_span!("engine.remove", file = %relative).entered();
        invalidator::remove_file(
            &mut self.graph,
            &self.store,
            &mut self.scope_index,
            &relative,
        )
    }

    /// Read the file hash stored for a file, if it has been indexed.
    pub fn stored_hash(&self, file_path: &str) -> Result<Option<String>, EngineError> {
        Ok(self.store.get_meta(&file_hash_key(file_path))?)
    }

    /// Whether a language adapter can index this path.
    pub fn supports_path(&self, file_path: &str) -> bool {
        !self.is_metadata_path(file_path) && self.registry.adapter_for_path(file_path).is_some()
    }

    /// Whether ignore rules or skipped-directory rules exclude this path.
    pub fn is_ignored(&self, file_path: &str) -> bool {
        let extra: Vec<String> = self.store_dir_relative.iter().cloned().collect();
        indexer::IgnoreMatcher::new(
            self.repo_root.clone(),
            self.config.use_ignore,
            self.config.ignore_filenames.clone(),
            extra,
        )
        .is_ignored(file_path)
    }

    /// Normalize a path and reject engine metadata locations.
    fn normalize_path(&self, path: &Path) -> Result<String, EngineError> {
        let relative = normalize_relative_path(&self.repo_root, path)?;
        if self.is_metadata_path(&relative) {
            return Err(EngineError::InvalidPath {
                path: path.display().to_string(),
                reason: "path points into engine or VCS metadata".to_string(),
            });
        }
        Ok(relative)
    }

    fn is_metadata_path(&self, relative: &str) -> bool {
        let normalized = relative.replace('\\', "/");
        #[cfg(windows)]
        let normalized = normalized.to_ascii_lowercase();
        let store_match = self.store_dir_relative.as_deref().is_some_and(|store| {
            #[cfg(windows)]
            let store = store.to_ascii_lowercase();
            normalized == store || normalized.starts_with(&format!("{store}/"))
        });
        normalized == ".git"
            || normalized.starts_with(".git/")
            || normalized == ".rusty"
            || normalized.starts_with(".rusty/")
            || store_match
    }

    /// Reject symlinks and any path that resolves outside the repository root.
    ///
    /// Discovery already sets `follow_links(false)`, but incremental updates can
    /// receive an arbitrary path from a hook or the CLI. Canonicalizing the
    /// existing file catches both a symlinked file and a symlinked parent
    /// directory. A missing path is allowed because it represents a deletion.
    fn ensure_within_repository(&self, full: &Path, relative: &str) -> Result<(), EngineError> {
        match std::fs::symlink_metadata(full) {
            Ok(metadata) if metadata.file_type().is_symlink() => Err(EngineError::InvalidPath {
                path: relative.to_string(),
                reason: "path is a symlink".to_string(),
            }),
            Ok(_) => {
                let canonical = full
                    .canonicalize()
                    .map_err(|source| EngineError::InspectFile {
                        path: full.display().to_string(),
                        source,
                    })?;
                if !canonical.starts_with(&self.repo_root) {
                    return Err(EngineError::InvalidPath {
                        path: relative.to_string(),
                        reason: "path resolves outside the repository root".to_string(),
                    });
                }
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(EngineError::InspectFile {
                path: full.display().to_string(),
                source,
            }),
        }
    }

    /// Apply a VCS hook request to the repository.
    pub fn run_hook(&mut self, request: &HookRequest) -> Result<HookReport, EngineError> {
        vcs_hook::run_hook(self, request)
    }
}

/// Convert a path into the canonical repository-relative form used by symbol
/// URIs (`src/main.rs`).
///
/// Absolute paths must resolve inside `repo_root`; relative paths are rebased
/// onto it. `.` components are dropped, `..` and roots are rejected, and
/// `.kg` / `.git` internals are refused so a hook cannot index the database or
/// VCS metadata.
pub fn normalize_relative_path(repo_root: &Path, path: &Path) -> Result<String, EngineError> {
    let relative: PathBuf = if path.is_absolute() {
        match path.strip_prefix(repo_root) {
            Ok(stripped) => stripped.to_path_buf(),
            Err(_) => {
                let canonical = path
                    .canonicalize()
                    .map_err(|source| EngineError::InspectFile {
                        path: path.display().to_string(),
                        source,
                    })?;
                canonical
                    .strip_prefix(repo_root)
                    .map_err(|_| EngineError::InvalidPath {
                        path: path.display().to_string(),
                        reason: "path is outside the repository root".to_string(),
                    })?
                    .to_path_buf()
            }
        }
    } else {
        path.to_path_buf()
    };

    let mut components = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(value) => {
                let text = value.to_str().ok_or_else(|| EngineError::InvalidPath {
                    path: path.display().to_string(),
                    reason: "path is not valid UTF-8".to_string(),
                })?;
                if text.contains('\\') {
                    return Err(EngineError::InvalidPath {
                        path: path.display().to_string(),
                        reason: "path contains a backslash".to_string(),
                    });
                }
                components.push(text.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(EngineError::InvalidPath {
                    path: path.display().to_string(),
                    reason: "path must not contain '..'".to_string(),
                });
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(EngineError::InvalidPath {
                    path: path.display().to_string(),
                    reason: "path must be relative to the repository root".to_string(),
                });
            }
        }
    }

    if components.is_empty() {
        return Err(EngineError::InvalidPath {
            path: path.display().to_string(),
            reason: "path is empty".to_string(),
        });
    }
    if matches!(components[0].as_str(), ".kg" | ".git") {
        return Err(EngineError::InvalidPath {
            path: path.display().to_string(),
            reason: "path points into engine or VCS metadata".to_string(),
        });
    }

    Ok(components.join("/"))
}

fn derive_repo_name(repo_root: &Path) -> String {
    let raw = repo_root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("repo");
    let cleaned: String = raw
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '/' | '\\' | '#' | ':') {
                '_'
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "repo".to_string()
    } else {
        cleaned.to_string()
    }
}

fn read_source(full: &Path, relative: &str) -> Result<String, EngineError> {
    std::fs::read_to_string(full).map_err(|source| {
        if source.kind() == std::io::ErrorKind::InvalidData {
            EngineError::InvalidUtf8 {
                path: relative.to_string(),
            }
        } else {
            EngineError::ReadFile {
                path: full.display().to_string(),
                source,
            }
        }
    })
}

pub(crate) fn hash_source(source: &str) -> String {
    let digest = Sha256::digest(source.as_bytes());
    let mut hash = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

fn rotated_backup_path(graph_path: &Path) -> PathBuf {
    let base = graph_path.with_extension("redb.bak");
    if !base.exists() {
        return base;
    }
    for index in 1..=99 {
        let candidate = graph_path.with_extension(format!("redb.bak.{index}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    base
}

fn resolve_existing_prefix(path: &Path) -> std::io::Result<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path.to_path_buf();
    while !current.exists() {
        let Some(name) = current.file_name() else {
            break;
        };
        if name == ".." {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "parent traversal in non-existent path suffix",
            ));
        }
        missing.push(name.to_os_string());
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }
    let mut resolved = std::fs::canonicalize(&current)?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

pub(crate) fn code_edge_from_graph(
    source: &CodeEntityNode,
    target: &CodeEntityNode,
    edge: &GraphEdge,
) -> Result<CodeEdge, EngineError> {
    let mut code_edge = CodeEdge::new(source.uri().clone(), target.uri().clone(), edge.kind())
        .with_confidence(edge.confidence().value())?;
    if let Some(span) = edge.call_site() {
        code_edge = code_edge.with_call_site(span);
    }
    Ok(code_edge)
}

pub(crate) fn all_graph_edges(graph: &MemoryGraph) -> Result<Vec<CodeEdge>, EngineError> {
    let petgraph = graph.graph();
    let mut edges = Vec::with_capacity(petgraph.edge_count());

    for edge_index in petgraph.edge_indices() {
        let Some((source_index, target_index)) = petgraph.edge_endpoints(edge_index) else {
            continue;
        };
        let (Some(source), Some(target), Some(weight)) = (
            graph.get_node(source_index),
            graph.get_node(target_index),
            graph.get_edge(edge_index),
        ) else {
            continue;
        };
        edges.push(code_edge_from_graph(source, target, weight)?);
    }

    Ok(edges)
}

/// Collect every edge that touches `file_path` in either direction.
///
/// Outgoing edges cover local containment and calls from this file. Incoming
/// edges from other files are captured so they can be re-persisted after
/// `WriteBatch::remove_file` deletes the old subgraph. Edges are keyed by
/// identity because petgraph may hold the same `(source, target, kind)` once.
pub(crate) fn edges_touching_file(
    graph: &MemoryGraph,
    file_path: &str,
) -> Result<Vec<CodeEdge>, EngineError> {
    let indices = graph.find_nodes_by_file(file_path);
    let mut edges: std::collections::BTreeMap<String, CodeEdge> = std::collections::BTreeMap::new();

    for index in indices.iter().copied() {
        let Some(node) = graph.get_node(index) else {
            continue;
        };

        for (target, weight) in graph.outgoing_edges(index) {
            let edge = code_edge_from_graph(node, target, weight)?;
            edges.insert(
                crate::storage::edge_key(edge.source_uri(), edge.target_uri(), edge.kind()),
                edge,
            );
        }

        for (source, weight) in graph.incoming_edges(index) {
            if source.file_path() == file_path {
                continue;
            }
            let edge = code_edge_from_graph(source, node, weight)?;
            edges.insert(
                crate::storage::edge_key(edge.source_uri(), edge.target_uri(), edge.kind()),
                edge,
            );
        }
    }

    Ok(edges.into_values().collect())
}

pub(crate) fn set_repo_meta(batch: &mut crate::storage::WriteBatch, repo_name: &str) {
    batch.set_meta(META_REPO_NAME, repo_name);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_hash_source_is_stable_and_content_sensitive() {
        let first = hash_source("fn main() {}");
        let second = hash_source("fn main() {}");
        let changed = hash_source("fn main() { }");

        assert_eq!(first, second);
        assert_ne!(first, changed);
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|character| character.is_ascii_hexdigit()));
    }

    #[test]
    fn test_file_hash_keys_are_namespaced() {
        assert_eq!(file_hash_key("src/a.rs"), "file_hash:src/a.rs");
        assert_eq!(META_FILE_HASH_PREFIX, "file_hash:");
    }

    #[test]
    fn test_normalize_relative_path_accepts_repo_paths() {
        let repo = tempdir().unwrap();
        let root = repo.path().canonicalize().unwrap();

        assert_eq!(
            normalize_relative_path(&root, Path::new("src/main.rs")).unwrap(),
            "src/main.rs"
        );
        assert_eq!(
            normalize_relative_path(&root, Path::new("./src/./main.rs")).unwrap(),
            "src/main.rs"
        );
        assert_eq!(
            normalize_relative_path(&root, &root.join("src/main.rs")).unwrap(),
            "src/main.rs"
        );
    }

    #[test]
    fn test_normalize_relative_path_rejects_escapes_and_metadata() {
        let repo = tempdir().unwrap();
        let root = repo.path().canonicalize().unwrap();

        assert!(normalize_relative_path(&root, Path::new("../escape.rs")).is_err());
        assert!(normalize_relative_path(&root, Path::new(".kg/graph.redb")).is_err());
        assert!(normalize_relative_path(&root, Path::new(".git/config")).is_err());
        assert!(normalize_relative_path(&root, Path::new("")).is_err());
        assert!(normalize_relative_path(&root, Path::new("/etc/passwd")).is_err());
    }

    #[test]
    fn test_repo_name_sanitizes_uri_separators() {
        assert_eq!(derive_repo_name(Path::new("/tmp/normal")), "normal");
        assert_eq!(derive_repo_name(Path::new("/tmp/a:b#c")), "a_b_c");
    }

    #[test]
    fn test_engine_open_creates_store_and_derives_name() {
        let repo = tempdir().unwrap();
        std::fs::write(repo.path().join("main.rs"), "fn main() {}").unwrap();

        let engine = Engine::open(repo.path()).unwrap();
        assert_eq!(engine.graph().node_count(), 0);
        assert!(engine.store_path().starts_with(engine.repo_root()));
        assert_eq!(engine.repo_name(), derive_repo_name(engine.repo_root()));
    }

    #[test]
    fn test_open_with_config_places_store_under_rusty() {
        let repo = tempdir().unwrap();
        let config = EngineConfig {
            store_dir: PathBuf::from(".rusty/kg"),
            ..EngineConfig::default()
        };

        let engine = Engine::open_with_config(repo.path(), config.clone()).unwrap();

        assert_eq!(engine.config(), &config);
        assert_eq!(engine.store_dir(), engine.repo_root().join(".rusty/kg"));
        assert_eq!(
            engine.store_path(),
            engine.repo_root().join(".rusty/kg/graph.redb")
        );
        assert!(engine.store_path().is_file());
    }

    #[test]
    fn test_index_repository_honors_configured_ignore_filenames() {
        let repo = tempdir().unwrap();
        std::fs::write(repo.path().join("kept.rs"), "pub fn kept() {}").unwrap();
        std::fs::write(repo.path().join("runtime.rs"), "pub fn runtime() {}").unwrap();
        std::fs::write(repo.path().join(".rustyignore"), "runtime.rs\n").unwrap();
        let config = EngineConfig {
            ignore_filenames: vec![".kgignore".to_string(), ".rustyignore".to_string()],
            ..EngineConfig::default()
        };

        let mut engine = Engine::open_with_config(repo.path(), config).unwrap();
        let report = engine.index_repository().unwrap();

        assert_eq!(report.files_indexed, 1);
        assert_eq!(engine.graph().find_nodes_by_file("runtime.rs").len(), 0);
        assert!(!engine.graph().find_nodes_by_file("kept.rs").is_empty());
    }

    #[test]
    fn test_second_engine_on_same_store_is_rejected_until_first_drops() {
        let repo = tempdir().unwrap();
        let first = Engine::open(repo.path()).unwrap();

        let error = match Engine::open(repo.path()) {
            Ok(_) => panic!("second engine should not open the same store"),
            Err(error) => error,
        };
        assert!(matches!(error, EngineError::StoreBusy { .. }));

        drop(first);
        let reopened = Engine::open(repo.path()).unwrap();
        assert_eq!(reopened.repo_name(), derive_repo_name(reopened.repo_root()));
    }

    #[test]
    fn test_open_with_mismatched_repo_name_is_rejected() {
        let repo = tempdir().unwrap();
        std::fs::write(repo.path().join("main.rs"), "fn main() {}").unwrap();
        {
            let mut engine = Engine::open(repo.path()).unwrap();
            engine.index_repository().unwrap();
        }

        let config = EngineConfig {
            repo_name: Some("other".to_string()),
            ..EngineConfig::default()
        };
        let error = match Engine::open_with_config(repo.path(), config) {
            Ok(_) => panic!("mismatched repo name should be rejected"),
            Err(error) => error,
        };
        assert!(matches!(error, EngineError::InvalidConfig { .. }));
    }

    #[test]
    fn test_engine_rejects_paths_into_configured_store() {
        let repo = tempdir().unwrap();
        let config = EngineConfig {
            store_dir: PathBuf::from(".rusty/kg"),
            ..EngineConfig::default()
        };
        let mut engine = Engine::open_with_config(repo.path(), config).unwrap();

        let error = engine
            .update_file(".rusty/kg/graph.redb")
            .expect_err("engine metadata must be rejected");
        assert!(matches!(error, EngineError::InvalidPath { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn test_update_rejects_symlinked_files_and_parents() {
        use std::os::unix::fs::symlink;

        let repo = tempdir().unwrap();
        let outside = tempdir().unwrap();
        std::fs::write(outside.path().join("secret.rs"), "fn secret() {}\n").unwrap();
        symlink(
            outside.path().join("secret.rs"),
            repo.path().join("link.rs"),
        )
        .unwrap();
        symlink(outside.path(), repo.path().join("out")).unwrap();

        let mut engine = Engine::open(repo.path()).unwrap();

        let file_error = engine.update_file("link.rs").unwrap_err();
        assert!(matches!(file_error, EngineError::InvalidPath { .. }));
        assert!(file_error.to_string().contains("symlink"));

        let parent_error = engine.update_file("out/secret.rs").unwrap_err();
        assert!(matches!(parent_error, EngineError::InvalidPath { .. }));
        assert!(
            parent_error
                .to_string()
                .contains("outside the repository root")
        );
    }

    #[test]
    fn test_is_metadata_path_handles_dot_store_dir_and_windows_case() {
        let repo = tempdir().unwrap();
        let config = EngineConfig {
            store_dir: repo.path().join(".").join(".kg-custom"),
            ..EngineConfig::default()
        };
        let engine = Engine::open_with_config(repo.path(), config).unwrap();
        assert!(engine.is_metadata_path(".kg-custom/graph.redb"));
        assert!(engine.is_metadata_path(".rusty/kg/graph.redb"));
        #[cfg(windows)]
        {
            assert!(engine.is_metadata_path(".KG-CUSTOM\\graph.redb"));
            assert!(engine.is_metadata_path(".RUSTY\\config"));
        }
    }

    #[test]
    fn test_readonly_schema_mismatch_returns_actionable_store_incompatible() {
        let repo = tempdir().unwrap();
        let engine = Engine::open(repo.path()).unwrap();
        let graph_path = engine.store_path().to_path_buf();
        engine
            .store()
            .set_meta(
                crate::storage::META_SCHEMA_VERSION,
                &(crate::storage::STORAGE_SCHEMA_VERSION + 1).to_string(),
            )
            .unwrap();
        drop(engine);

        let err = Engine::open_readonly(repo.path(), EngineConfig::default())
            .err()
            .expect("newer schema in readonly mode must fail");
        assert!(matches!(err, EngineError::StoreIncompatible { .. }));
        assert!(err.to_string().contains("rusty graph index"));

        // Write mode rebuilds and rotates backup if .bak already exists.
        let bak = graph_path.with_extension("redb.bak");
        std::fs::write(&bak, b"previous").unwrap();
        let rebuilt = Engine::open(repo.path()).unwrap();
        assert!(rebuilt.store().is_stale().unwrap());
        assert!(graph_path.with_extension("redb.bak.1").is_file());
    }
}
