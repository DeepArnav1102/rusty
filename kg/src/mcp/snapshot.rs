//! Manifest validation, store resolution, and the mtime/size snapshot cache.
//!
//! The MCP server never holds `graph.redb` open between calls. Tool calls use
//! [`Snapshot::with_query`], which stats the file, opens the store read-only
//! under the shared lock, and runs store-backed queries without materializing
//! the full graph. The cached metadata reuses the snapshot state token when
//! `(mtime, len)` is unchanged. [`Snapshot::snapshot`] remains available for
//! callers that explicitly want a cached full in-memory graph.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use thiserror::Error;

use crate::engine::EngineError;
use crate::engine::lock::StoreLock;
use crate::graph::MemoryGraph;
use crate::persistence::SCHEMA_VERSION;
use crate::query::{QueryConfig, QueryEngine};
use crate::storage::{GraphStore, StorageError};

pub const MANIFEST_FILE_NAME: &str = "manifest.json";
pub const MANIFEST_MAGIC: &str = "KG_STORE";
pub const GRAPH_FILE_NAME: &str = "graph.redb";

/// Number of open attempts made when a writer holds the database.
const BUSY_RETRIES: usize = 5;
const BUSY_RETRY_DELAY: Duration = Duration::from_millis(50);

/// A cached graph plus the file identity that produced it.
pub struct CachedGraph {
    pub graph: MemoryGraph,
    pub repo_name: String,
    pub state: String,
    pub stale: bool,
    modified: SystemTime,
    len: u64,
}

impl std::fmt::Debug for CachedGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedGraph")
            .field("nodes", &self.graph.node_count())
            .field("repo_name", &self.repo_name)
            .field("modified", &self.modified)
            .field("len", &self.len)
            .finish()
    }
}

/// Lightweight metadata cache used by lazy store-backed MCP queries.
#[derive(Debug, Clone)]
struct CachedMeta {
    repo_name: String,
    state: String,
    stale: bool,
    modified: SystemTime,
    len: u64,
}

/// Startup and per-call failures.
#[derive(Debug, Error)]
pub enum SnapshotError {
    /// The repository, manifest, or graph is missing or invalid.
    #[error("{0}")]
    Startup(String),

    /// The store exists but could not be read for a tool call.
    #[error("{0}")]
    Load(String),

    /// A writer currently holds the database lock.
    #[error("knowledge graph store is busy; retry the tool call")]
    Busy,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    magic: String,
    schema_version: u16,
}

/// Read-only view over one repository's store.
#[derive(Debug)]
pub struct Snapshot {
    repo_root: PathBuf,
    store_dir: PathBuf,
    graph_path: PathBuf,
    cached: Option<CachedGraph>,
    meta: Option<CachedMeta>,
}

impl Snapshot {
    /// Validate the repository, manifest, and graph file without opening the
    /// database.
    pub fn new(
        repo_path: impl AsRef<Path>,
        store_dir: impl AsRef<Path>,
    ) -> Result<Self, SnapshotError> {
        let repo_root = fs::canonicalize(repo_path.as_ref()).map_err(|error| {
            SnapshotError::Startup(format!(
                "repository path does not exist: {}: {error}",
                repo_path.as_ref().display()
            ))
        })?;
        if !repo_root.is_dir() {
            return Err(SnapshotError::Startup(format!(
                "repository path is not a directory: {}",
                repo_root.display()
            )));
        }

        let store_dir = if store_dir.as_ref().is_absolute() {
            store_dir.as_ref().to_path_buf()
        } else {
            repo_root.join(store_dir.as_ref())
        };

        let manifest_path = store_dir.join(MANIFEST_FILE_NAME);
        let manifest_text = fs::read_to_string(&manifest_path).map_err(|error| {
            SnapshotError::Startup(format!(
                "knowledge graph manifest is missing at {}: {error}",
                manifest_path.display()
            ))
        })?;
        let manifest: ManifestFile = serde_json::from_str(&manifest_text).map_err(|error| {
            SnapshotError::Startup(format!(
                "invalid manifest at {}: {error}",
                manifest_path.display()
            ))
        })?;
        if manifest.magic != MANIFEST_MAGIC {
            return Err(SnapshotError::Startup(format!(
                "invalid knowledge graph magic at {}: expected '{MANIFEST_MAGIC}', found '{}'",
                manifest_path.display(),
                manifest.magic
            )));
        }
        if manifest.schema_version < SCHEMA_VERSION {
            return Err(SnapshotError::Startup(format!(
                "knowledge graph manifest at {} uses older schema version {} (expected {SCHEMA_VERSION}); run 'rusty graph index' to rebuild",
                manifest_path.display(),
                manifest.schema_version
            )));
        }
        if manifest.schema_version > SCHEMA_VERSION {
            return Err(SnapshotError::Startup(format!(
                "knowledge graph manifest at {} uses newer schema version {} (supported {SCHEMA_VERSION}); upgrade rusty/kg",
                manifest_path.display(),
                manifest.schema_version
            )));
        }

        let graph_path = store_dir.join(GRAPH_FILE_NAME);
        if !graph_path.is_file() {
            return Err(SnapshotError::Startup(format!(
                "knowledge graph store is missing at {}; run 'kg index' first",
                graph_path.display()
            )));
        }

        Ok(Self {
            repo_root,
            store_dir,
            graph_path,
            cached: None,
            meta: None,
        })
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    pub fn store_dir(&self) -> &Path {
        &self.store_dir
    }

    pub fn graph_path(&self) -> &Path {
        &self.graph_path
    }

    /// Drop the cached graph so the store handle is definitely closed.
    pub fn clear_cache(&mut self) {
        self.cached = None;
        self.meta = None;
    }

    /// Run a read-only query against a store-backed [`QueryEngine`] without
    /// materializing the full in-memory graph.
    ///
    /// The closure receives the engine, repository name, snapshot state token,
    /// and stale flag. The store is opened read-only under the shared lock and
    /// closed immediately after the closure returns.
    pub fn with_query<T>(
        &mut self,
        run: impl FnOnce(&QueryEngine<'_>, &str, &str, bool) -> T,
    ) -> Result<T, SnapshotError> {
        let metadata = fs::metadata(&self.graph_path).map_err(|error| {
            SnapshotError::Load(format!(
                "cannot inspect store at {}: {error}",
                self.graph_path.display()
            ))
        })?;
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let len = metadata.len();
        let cached = self
            .meta
            .as_ref()
            .filter(|meta| meta.modified == modified && meta.len == len)
            .map(|meta| (meta.repo_name.clone(), meta.state.clone(), meta.stale));

        let mut attempt = 0;
        loop {
            let _lock = match StoreLock::try_acquire_shared(&self.store_dir) {
                Ok(lock) => lock,
                Err(EngineError::StoreBusy { .. }) if attempt < BUSY_RETRIES => {
                    attempt += 1;
                    std::thread::sleep(BUSY_RETRY_DELAY);
                    continue;
                }
                Err(EngineError::StoreBusy { .. }) => return Err(SnapshotError::Busy),
                Err(error) => {
                    return Err(SnapshotError::Load(format!(
                        "failed to lock store at {}: {error}",
                        self.store_dir.display()
                    )));
                }
            };

            match GraphStore::open_existing(&self.graph_path) {
                Ok(store) => {
                    let (repo_name, state, stale) = match cached.clone() {
                        Some(meta) => meta,
                        None => {
                            let repo_name = store
                                .repo_name()
                                .map_err(|error| {
                                    SnapshotError::Load(format!(
                                        "failed to read repository name: {error}"
                                    ))
                                })?
                                .unwrap_or_else(|| {
                                    self.repo_root
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .unwrap_or("unknown")
                                        .to_string()
                                });
                            let stale = store.is_stale().unwrap_or(false)
                                || self.store_dir.join("STALE").is_file();
                            let state = format!(
                                "{:x}-{len}",
                                modified
                                    .duration_since(SystemTime::UNIX_EPOCH)
                                    .map(|duration| duration.as_nanos())
                                    .unwrap_or(0)
                            );
                            (repo_name, state, stale)
                        }
                    };
                    let config = QueryConfig {
                        repo_name: Some(repo_name.clone()),
                        ..QueryConfig::default()
                    };
                    let engine =
                        QueryEngine::from_store(&store, repo_name.clone(), config);
                    let result = run(&engine, &repo_name, &state, stale);
                    drop(engine);
                    drop(store);
                    self.meta = Some(CachedMeta {
                        repo_name,
                        state,
                        stale,
                        modified,
                        len,
                    });
                    return Ok(result);
                }
                Err(error) if is_busy(&error) && attempt < BUSY_RETRIES => {
                    attempt += 1;
                    std::thread::sleep(BUSY_RETRY_DELAY);
                }
                Err(error) if is_busy(&error) => return Err(SnapshotError::Busy),
                Err(error) => {
                    return Err(SnapshotError::Load(format!(
                        "failed to open store at {}: {error}",
                        self.graph_path.display()
                    )));
                }
            }
        }
    }

    /// Return the cached graph, reloading it when the file identity changed.
    pub fn snapshot(&mut self) -> Result<&CachedGraph, SnapshotError> {
        let metadata = fs::metadata(&self.graph_path).map_err(|error| {
            SnapshotError::Load(format!(
                "cannot inspect store at {}: {error}",
                self.graph_path.display()
            ))
        })?;
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let len = metadata.len();

        let fresh = self
            .cached
            .as_ref()
            .is_some_and(|cached| cached.modified == modified && cached.len == len);

        if !fresh {
            let cached = self.load(modified, len)?;
            self.cached = Some(cached);
        }

        Ok(self.cached.as_ref().expect("cache was populated above"))
    }

    fn load(&self, modified: SystemTime, len: u64) -> Result<CachedGraph, SnapshotError> {
        let mut attempt = 0;
        loop {
            let _lock = match StoreLock::try_acquire_shared(&self.store_dir) {
                Ok(lock) => lock,
                Err(EngineError::StoreBusy { .. }) if attempt < BUSY_RETRIES => {
                    attempt += 1;
                    std::thread::sleep(BUSY_RETRY_DELAY);
                    continue;
                }
                Err(EngineError::StoreBusy { .. }) => return Err(SnapshotError::Busy),
                Err(error) => {
                    return Err(SnapshotError::Load(format!(
                        "failed to lock store at {}: {error}",
                        self.store_dir.display()
                    )));
                }
            };

            match GraphStore::open_existing(&self.graph_path) {
                Ok(store) => {
                    let graph = store.load_graph().map_err(|error| {
                        SnapshotError::Load(format!("failed to load graph: {error}"))
                    })?;
                    let repo_name = store
                        .repo_name()
                        .map_err(|error| {
                            SnapshotError::Load(format!("failed to read repository name: {error}"))
                        })?
                        .unwrap_or_else(|| {
                            self.repo_root
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("unknown")
                                .to_string()
                        });
                    let stale = store.is_stale().unwrap_or(false)
                        || self.store_dir.join("STALE").is_file();
                    drop(store);
                    // Re-read metadata after closing redb because opening/closing redb on
                    // Windows can update graph.redb's mtime even when no writes occurred.
                    let (modified, len) = fs::metadata(&self.graph_path)
                        .map(|meta| (meta.modified().unwrap_or(modified), meta.len()))
                        .unwrap_or((modified, len));
                    let state = format!(
                        "{:x}-{len}",
                        modified
                            .duration_since(SystemTime::UNIX_EPOCH)
                            .map(|duration| duration.as_nanos())
                            .unwrap_or(0)
                    );
                    return Ok(CachedGraph {
                        graph,
                        repo_name,
                        state,
                        stale,
                        modified,
                        len,
                    });
                }
                Err(error) if is_busy(&error) && attempt < BUSY_RETRIES => {
                    attempt += 1;
                    std::thread::sleep(BUSY_RETRY_DELAY);
                }
                Err(error) if is_busy(&error) => return Err(SnapshotError::Busy),
                Err(error) => {
                    return Err(SnapshotError::Load(format!(
                        "failed to open store at {}: {error}",
                        self.graph_path.display()
                    )));
                }
            }
        }
    }
}

fn is_busy(error: &StorageError) -> bool {
    matches!(
        error,
        StorageError::Open(inner)
            if matches!(inner.as_ref(), redb::DatabaseError::DatabaseAlreadyOpen)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CodeEntityNode;
    use crate::model::{NodeKind, SourceSpan, SymbolUri};
    use crate::storage::WriteBatch;
    use tempfile::tempdir;

    fn write_store(repo: &Path) -> PathBuf {
        let store_dir = repo.join(".kg");
        fs::create_dir_all(&store_dir).unwrap();
        fs::write(
            store_dir.join(MANIFEST_FILE_NAME),
            format!(
                r#"{{"magic":"KG_STORE","schema_version":{SCHEMA_VERSION},"generator":"test"}}"#
            ),
        )
        .unwrap();

        let path = store_dir.join(GRAPH_FILE_NAME);
        let store = GraphStore::open(&path).unwrap();
        let uri = SymbolUri::new("repo", "src/lib.rs", None, "load", "fn").unwrap();
        let node = CodeEntityNode::try_new(
            uri,
            "load",
            NodeKind::Function,
            "src/lib.rs",
            "rust",
            SourceSpan::new(1, 0, 1, 10, 0, 10).unwrap(),
        )
        .unwrap();
        let mut batch = WriteBatch::new();
        batch.put_node(node);
        store.write_batch(&batch).unwrap();
        store.set_repo_name("demo").unwrap();
        drop(store);
        path
    }

    #[test]
    fn rejects_missing_repository() {
        let directory = tempdir().unwrap();
        let error = Snapshot::new(directory.path().join("missing"), ".kg").unwrap_err();
        assert!(matches!(error, SnapshotError::Startup(_)));
    }

    #[test]
    fn rejects_missing_manifest_without_creating_store() {
        let directory = tempdir().unwrap();
        let error = Snapshot::new(directory.path(), ".kg").unwrap_err();
        assert!(matches!(error, SnapshotError::Startup(_)));
        assert!(!directory.path().join(".kg").exists());
    }

    #[test]
    fn rejects_missing_graph_file() {
        let directory = tempdir().unwrap();
        let store_dir = directory.path().join(".kg");
        fs::create_dir_all(&store_dir).unwrap();
        fs::write(
            store_dir.join(MANIFEST_FILE_NAME),
            format!(r#"{{"magic":"KG_STORE","schema_version":{SCHEMA_VERSION}}}"#),
        )
        .unwrap();

        let error = Snapshot::new(directory.path(), ".kg").unwrap_err();
        assert!(matches!(error, SnapshotError::Startup(_)));
    }

    #[test]
    fn loads_graph_and_repo_name() {
        let directory = tempdir().unwrap();
        write_store(directory.path());

        let mut snapshot = Snapshot::new(directory.path(), ".kg").unwrap();
        let cached = snapshot.snapshot().unwrap();
        assert_eq!(cached.graph.node_count(), 1);
        assert_eq!(cached.repo_name, "demo");
    }

    #[test]
    fn reuses_cache_until_file_identity_changes() {
        let directory = tempdir().unwrap();
        let path = write_store(directory.path());

        let mut snapshot = Snapshot::new(directory.path(), ".kg").unwrap();
        let first = snapshot.snapshot().unwrap().graph.node_count();
        assert_eq!(first, 1);

        // Rewriting with a different length must invalidate the cache.
        let store = GraphStore::open(&path).unwrap();
        let uri = SymbolUri::new("repo", "src/lib.rs", None, "extra", "fn").unwrap();
        let node = CodeEntityNode::try_new(
            uri,
            "extra",
            NodeKind::Function,
            "src/lib.rs",
            "rust",
            SourceSpan::new(2, 0, 2, 10, 0, 10).unwrap(),
        )
        .unwrap();
        let mut batch = WriteBatch::new();
        batch.put_node(node);
        store.write_batch(&batch).unwrap();
        drop(store);

        let second = snapshot.snapshot().unwrap().graph.node_count();
        assert_eq!(second, 2);
    }

    #[test]
    fn snapshot_respects_exclusive_lock_and_allows_shared_readers() {
        let directory = tempdir().unwrap();
        let _path = write_store(directory.path());
        let store_dir = directory.path().join(".kg");

        let exclusive = StoreLock::acquire(&store_dir).unwrap();
        let mut snapshot = Snapshot::new(directory.path(), ".kg").unwrap();
        let err = snapshot.snapshot().unwrap_err();
        assert!(matches!(err, SnapshotError::Busy));
        drop(exclusive);

        let shared = StoreLock::acquire_shared(&store_dir).unwrap();
        let cached = snapshot.snapshot().unwrap();
        assert_eq!(cached.repo_name, "demo");
        drop(shared);
    }

    #[test]
    fn with_query_runs_store_backed_queries_without_full_graph_snapshot() {
        let directory = tempdir().unwrap();
        write_store(directory.path());
        let mut snapshot = Snapshot::new(directory.path(), ".kg").unwrap();
        let first = snapshot
            .with_query(|engine, repo_name, state, stale| {
                assert!(engine.is_store_backed());
                assert_eq!(repo_name, "demo");
                assert!(!state.is_empty());
                assert!(!stale);
                engine
                    .overview(crate::query::OverviewOptions::default())
                    .unwrap()
            })
            .unwrap();
        assert_eq!(first.repo_name, "demo");
        assert_eq!(first.nodes, 1);
        assert!(snapshot.cached.is_none());

        let second_state = snapshot
            .with_query(|_, _, state, _| state.to_string())
            .unwrap();
        let first_state = snapshot.meta.as_ref().unwrap().state.clone();
        assert_eq!(second_state, first_state);
    }
}
