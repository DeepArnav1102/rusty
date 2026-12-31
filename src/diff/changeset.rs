//! Resolving the two sides of a diff and computing the set of changed paths.
//!
//! A "side" is a commit-ish (hash/branch/HEAD), the staging index, or the
//! working tree. Each side maps repository-relative paths to hashes and modes. Only
//! changed files or rename candidates need their contents materialized.

use std::fs::File;
use std::io::Read;
use std::ops::Deref;
use std::path::Path;

use anyhow::{Context, Result, bail};
use memmap2::Mmap;

use crate::index::{Index, IndexEntry, executable};
use crate::repository::Files;
use crate::state::revision::resolve_revision;
use crate::state::worktree::blob_path;
use crate::tree::load_tree_entries;

/// Blobs at or above this size are memory-mapped instead of read into a fresh
/// buffer. Mapping avoids a second buffer while checking the digest.
const MMAP_THRESHOLD: u64 = 256 * 1024;

/// Owned access to file content: either a read-only memory map or an owned
/// buffer (used for small blobs and mutable worktree files).
pub enum BlobSource {
    Mapped(Mmap),
    Owned(Vec<u8>),
}

impl BlobSource {
    pub fn as_slice(&self) -> &[u8] {
        self
    }
}

impl Deref for BlobSource {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            BlobSource::Mapped(map) => map,
            BlobSource::Owned(bytes) => bytes,
        }
    }
}

impl std::fmt::Debug for BlobSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BlobSource({} bytes)", self.len())
    }
}

/// Read a blob from the object store, memory-mapping large blobs.
pub fn read_blob_source(repo_path: &Path, blob_hash: &str) -> Result<BlobSource> {
    let path = blob_path(repo_path, blob_hash)?;
    let mut file = File::open(&path)
        .with_context(|| format!("Missing or unreadable blob object {blob_hash}"))?;
    let len = file.metadata()?.len();

    // SAFETY: referenced objects are immutable and mapped read-only.
    let source = if len >= MMAP_THRESHOLD
        && let Ok(map) = unsafe { Mmap::map(&file) }
    {
        BlobSource::Mapped(map)
    } else {
        let mut bytes = Vec::with_capacity(len as usize);
        file.read_to_end(&mut bytes)?;
        BlobSource::Owned(bytes)
    };
    anyhow::ensure!(
        crate::objects::hash_bytes(&source) == blob_hash,
        "Corrupt blob object {blob_hash}"
    );
    Ok(source)
}

/// One side of a diff: tracked file entries plus byte access.
#[derive(Debug, Clone)]
pub enum Side {
    /// A committed tree.
    Tree {
        #[allow(dead_code)]
        tree_hash: String,
        files: Files,
    },
    /// The staging index.
    Index {
        files: Files,
    },
    Worktree {
        files: Files,
    },
}

impl Side {
    fn files(&self) -> &Files {
        match self {
            Side::Tree { files, .. } | Side::Index { files } | Side::Worktree { files } => files,
        }
    }

    /// Expected content hash for `path`, including worktree discoveries.
    pub fn blob_hash(&self, path: &str) -> Option<&str> {
        self.files().get(path).map(|e| e.blob_hash.as_str())
    }

    pub fn executable(&self, path: &str) -> Option<bool> {
        self.files().get(path).map(|e| e.executable)
    }

    /// Read byte content for `path`, memory-mapping object-store blobs when
    /// large. Detect edits between discovery and lazy worktree reads.
    pub fn source(&self, repo_path: &Path, path: &str) -> Result<BlobSource> {
        match self {
            Side::Tree { files, .. } | Side::Index { files } => {
                let entry = files
                    .get(path)
                    .with_context(|| format!("path '{path}' not present on side"))?;
                read_blob_source(repo_path, &entry.blob_hash)
            }
            Side::Worktree { files } => {
                let expected = files
                    .get(path)
                    .with_context(|| format!("path '{path}' not present on side"))?;
                let root = repo_path.parent().context("missing worktree root")?;
                let disk_path = crate::path_check::safe_join(root, path)?;
                let bytes = std::fs::read(&disk_path)?;
                anyhow::ensure!(
                    crate::objects::hash_bytes(&bytes) == expected.blob_hash
                        && executable(&disk_path.metadata()?)
                            .is_none_or(|x| x == expected.executable),
                    "worktree file '{path}' changed during diff; retry"
                );
                Ok(BlobSource::Owned(bytes))
            }
        }
    }
}

/// A parsed spec for one side of a diff.
#[derive(Debug, Clone)]
pub enum TreeSpec {
    /// A concrete tree hash.
    #[allow(dead_code)]
    Tree(String),
    /// An empty tree, used for root commits and unborn HEAD.
    Empty,
    /// The staging index.
    Index,
    /// The working tree.
    Worktree,
    /// Resolve lazily to a commit's tree (HEAD / branch / commit hash).
    Commit(String),
}

/// Resolve a user-supplied spec into a `TreeSpec`.
///
/// Only diff-specific keywords are parsed here. All other expressions go
/// unchanged to the shared revision resolver, including remote branches.
pub fn resolve_spec(spec: &str) -> Result<TreeSpec> {
    let s = spec.trim();
    if s.is_empty() {
        bail!("empty diff spec");
    }
    match s {
        "index" => Ok(TreeSpec::Index),
        "worktree" => Ok(TreeSpec::Worktree),
        "@empty" => Ok(TreeSpec::Empty),
        _ if s.starts_with("tree:") => {
            let hash = &s[5..];
            crate::path_check::validate_object_hash(hash)?;
            Ok(TreeSpec::Tree(hash.to_owned()))
        }
        _ => Ok(TreeSpec::Commit(s.to_owned())),
    }
}

/// Load a `Side` from a `TreeSpec`, resolving commits to their trees.
pub fn load_side(
    repo_path: &Path,
    spec: &TreeSpec,
    include: &impl Fn(&str) -> bool,
) -> Result<Side> {
    match spec {
        TreeSpec::Tree(tree_hash) => {
            let files = load_tree_entries(repo_path, tree_hash)?;
            Ok(Side::Tree {
                tree_hash: tree_hash.clone(),
                files,
            })
        }
        TreeSpec::Empty => Ok(Side::Tree {
            tree_hash: "empty".to_string(),
            files: Files::new(),
        }),
        TreeSpec::Index => Ok(Side::Index {
            files: Index::load(repo_path)?.entries,
        }),
        TreeSpec::Worktree => {
            let repo_root = repo_path
                .parent()
                .context("working tree root is the repository root")?;
            let files = walk_worktree(repo_path, repo_root, include)?;
            Ok(Side::Worktree { files })
        }
        TreeSpec::Commit(spec) => {
            let commit = resolve_revision(repo_path, spec)?.commit;
            let files = load_tree_entries(repo_path, &commit.tree)?;
            Ok(Side::Tree {
                tree_hash: commit.tree,
                files,
            })
        }
    }
}

/// Discover untracked files as status does. Probe tracked paths separately
/// because discovery can prune an entire ignored directory.
fn walk_worktree(repo: &Path, root: &Path, include: &impl Fn(&str) -> bool) -> Result<Files> {
    use crate::ignore::{IgnoreConfig, IgnoreEngine};
    let mut ignore = IgnoreEngine::load(root, &IgnoreConfig::load(repo));
    let mut paths = std::collections::BTreeSet::from_iter(ignore.discover(root)?);
    let index = Index::load(repo)?;
    paths.extend(index.entries.keys().cloned());
    if let Some(head) = crate::repository::get_head_commit(repo)? {
        let tree = crate::commit::get_commit(repo, &head)?.tree;
        paths.extend(load_tree_entries(repo, &tree)?.into_keys());
    }
    let mut files = Files::new();
    for rel in paths.into_iter().filter(|p| include(p)) {
        let path = crate::path_check::safe_join(root, &rel)?;
        match path.metadata() {
            Ok(meta) if meta.is_file() => {
                let executable = executable(&meta)
                    .unwrap_or_else(|| index.entries.get(&rel).is_some_and(|e| e.executable));
                files.insert(
                    rel,
                    IndexEntry {
                        blob_hash: crate::objects::hash_file(&path)?,
                        executable,
                    },
                );
            }
            Ok(_) => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(files)
}

/// Changed paths between two sides: added, modified, deleted.
#[derive(Debug, Clone, Default)]
pub struct ChangedPaths {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
}

impl ChangedPaths {
    pub fn touched(&self) -> Vec<String> {
        let mut all: Vec<String> = self
            .added
            .iter()
            .chain(&self.modified)
            .chain(&self.deleted)
            .cloned()
            .collect();
        all.sort();
        all.dedup();
        all
    }
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.deleted.is_empty()
    }
}

/// Compare any two sides by path, blob hash and executable bit.
pub fn diff_object_sides(old: &Side, new: &Side, include: &impl Fn(&str) -> bool) -> ChangedPaths {
    let old_map = old.files();
    let new_map = new.files();

    let mut changed = ChangedPaths::default();
    for (path, old_entry) in old_map {
        if !include(path) {
            continue;
        }
        match new_map.get(path) {
            None => changed.deleted.push(path.clone()),
            Some(new_entry) if new_entry != old_entry => changed.modified.push(path.clone()),
            Some(_) => {}
        }
    }
    for path in new_map.keys() {
        if include(path) && !old_map.contains_key(path) {
            changed.added.push(path.clone());
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_spec_forms() {
        assert!(matches!(resolve_spec("HEAD").unwrap(), TreeSpec::Commit(s) if s == "HEAD"));
        assert!(matches!(resolve_spec("index").unwrap(), TreeSpec::Index));
        assert!(matches!(
            resolve_spec("worktree").unwrap(),
            TreeSpec::Worktree
        ));
        let h = "a".repeat(64);
        assert!(matches!(resolve_spec(&h).unwrap(), TreeSpec::Commit(s) if s == h));
        assert!(matches!(
            resolve_spec("main").unwrap(),
            TreeSpec::Commit(s) if s == "main"
        ));
    }

    #[test]
    fn changed_paths_touched_sorted_deduped() {
        let p = ChangedPaths {
            added: vec!["z.rs".into(), "a.rs".into()],
            modified: vec!["m.rs".into()],
            ..Default::default()
        };
        let touched = p.touched();
        assert_eq!(
            touched,
            vec!["a.rs".to_string(), "m.rs".to_string(), "z.rs".to_string()]
        );
    }
}
