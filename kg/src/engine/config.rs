//! Engine construction options.
//!
//! The default layout is unchanged from Phase 5: `.kg/graph.redb` inside the
//! repository root. A host application such as Rusty can move the store under
//! its own metadata directory without forking the engine.

use std::path::{Path, PathBuf};

/// Default directory, relative to the repository root, holding engine metadata.
pub const DEFAULT_STORE_DIR: &str = ".kg";

/// Default database file name inside the store directory.
pub const DEFAULT_GRAPH_FILE: &str = "graph.redb";

/// Default number of files parsed and written per atomic batch during a full
/// rebuild. Smaller chunks bound peak temporary memory; the final graph is
/// identical for every positive chunk size.
pub const DEFAULT_REBUILD_CHUNK_SIZE: usize = 64;

/// Options supplied when opening an [`crate::engine::Engine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    /// Store directory. Relative paths are resolved against the repository
    /// root; absolute paths are used as-is.
    pub store_dir: PathBuf,
    /// Database file name inside `store_dir`.
    pub graph_file: PathBuf,
    /// Override the repository name embedded in symbol URIs. When `None`, the
    /// name recorded in the store is reused, or derived from the directory.
    pub repo_name: Option<String>,
    /// Honor `.gitignore`, `.git/info/exclude`, `.ignore`, and every custom
    /// ignore filename during full-repository discovery.
    pub use_ignore: bool,
    /// Custom ignore filenames in addition to the standard VCS files. Defaults
    /// to `.kgignore`; a host application can add its own name, such as
    /// `.rustyignore`.
    pub ignore_filenames: Vec<String>,
    /// Maximum files processed per atomic batch during a full rebuild.
    /// Must be greater than zero; zero is treated as one.
    pub rebuild_chunk_size: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            store_dir: PathBuf::from(DEFAULT_STORE_DIR),
            graph_file: PathBuf::from(DEFAULT_GRAPH_FILE),
            repo_name: None,
            use_ignore: true,
            ignore_filenames: vec![".kgignore".to_string()],
            rebuild_chunk_size: DEFAULT_REBUILD_CHUNK_SIZE,
        }
    }
}

impl EngineConfig {
    /// Resolve the store directory against a repository root.
    pub fn resolve_store_dir(&self, repo_root: &Path) -> PathBuf {
        if self.store_dir.is_absolute() {
            self.store_dir.clone()
        } else {
            repo_root.join(&self.store_dir)
        }
    }

    /// Resolve the full database path against a repository root.
    pub fn resolve_graph_path(&self, repo_root: &Path) -> PathBuf {
        self.resolve_store_dir(repo_root).join(&self.graph_file)
    }
}
