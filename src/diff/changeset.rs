//! Resolving the two sides of a diff and computing the set of changed paths.
//!
//! A "side" is a commit-ish (hash/branch/HEAD), the staging index, or the
//! working tree. Each side maps repository-relative paths to blob hashes; the
//! working tree side also retains byte content so line diffs can run without
//! re-reading files.

use std::collections::BTreeMap;
use std::fs::File;
use std::ops::Deref;
use std::path::Path;

use anyhow::{Context, Result, bail};
use memmap2::Mmap;

use crate::commit::get_commit;
use crate::repository::get_head_commit;
use crate::state::worktree::{blob_path, read_blob};
use crate::tree::load_tree_files;

/// Blobs at or above this size are memory-mapped instead of read into a fresh
/// buffer. Mapping avoids an extra copy and lets the OS page in only the parts
/// of large files that the diff touches.
const MMAP_THRESHOLD: u64 = 256 * 1024;

/// Owned access to file content: either a read-only memory map or an owned
/// buffer (used for small blobs and worktree files that are already in memory).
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
    let file = File::open(&path)
        .with_context(|| format!("Missing or unreadable blob object {blob_hash}"))?;
    let len = file.metadata()?.len();

    if len >= MMAP_THRESHOLD {
        // SAFETY: blobs are content-addressed and immutable while referenced, and
        // the mapping is read-only. If mapping fails we fall back to a plain read.
        if let Ok(map) = unsafe { Mmap::map(&file) } {
            return Ok(BlobSource::Mapped(map));
        }
    }

    Ok(BlobSource::Owned(read_blob(repo_path, blob_hash)?))
}

/// One side of a diff: a mapping of path -> blob hash, plus byte access.
#[derive(Debug, Clone)]
pub enum Side {
    /// A committed tree.
    Tree {
        #[allow(dead_code)]
        tree_hash: String,
        files: BTreeMap<String, String>,
    },
    /// The staging index.
    Index { files: BTreeMap<String, String> },
    /// The working tree: path -> (blob hash if already objectised, bytes).
    Worktree {
        files: BTreeMap<String, (String, Vec<u8>)>,
    },
}

impl Side {
    /// Repository-relative paths on this side, sorted.
    #[allow(dead_code)]
    pub fn paths(&self) -> Vec<String> {
        match self {
            Side::Tree { files, .. } => files.keys().cloned().collect(),
            Side::Index { files } => files.keys().cloned().collect(),
            Side::Worktree { files } => files.keys().cloned().collect(),
        }
    }

    /// Blob hash for `path`, if this side tracks it as an object.
    pub fn blob_hash(&self, path: &str) -> Option<&str> {
        match self {
            Side::Tree { files, .. } => files.get(path).map(|s| s.as_str()),
            Side::Index { files } => files.get(path).map(|s| s.as_str()),
            Side::Worktree { files } => files.get(path).map(|(h, _)| h.as_str()),
        }
    }

    /// Read byte content for `path`, memory-mapping object-store blobs when
    /// large. Worktree content is already in memory and is cloned.
    pub fn source(&self, repo_path: &Path, path: &str) -> Result<BlobSource> {
        match self {
            Side::Tree { files, .. } | Side::Index { files } => {
                let hash = files
                    .get(path)
                    .with_context(|| format!("path '{path}' not present on side"))?;
                read_blob_source(repo_path, hash)
            }
            Side::Worktree { files } => {
                let (_, bytes) = files
                    .get(path)
                    .with_context(|| format!("path '{path}' not present on side"))?;
                Ok(BlobSource::Owned(bytes.clone()))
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
    /// The staging index.
    Index,
    /// The working tree.
    Worktree,
    /// Resolve lazily to a commit's tree (HEAD / branch / commit hash).
    Commit(String),
}

/// Resolve a user-supplied spec into a `TreeSpec`.
///
/// Supported forms: `HEAD`, a branch name, a commit/tree hash, `index`,
/// `worktree`, or empty (caller picks a default).
pub fn resolve_spec(spec: &str) -> Result<TreeSpec> {
    let s = spec.trim();
    if s.is_empty() {
        bail!("empty diff spec");
    }
    match s {
        "HEAD" => Ok(TreeSpec::Commit("HEAD".to_string())),
        "index" => Ok(TreeSpec::Index),
        "worktree" => Ok(TreeSpec::Worktree),
        other => {
            // Branch names live under refs/heads/. Try that first for
            // non-hash-looking input, otherwise treat as a raw object hash.
            if is_object_hash(other) {
                Ok(TreeSpec::Commit(other.to_string()))
            } else {
                Ok(TreeSpec::Commit(format!("refs/heads/{other}")))
            }
        }
    }
}

fn is_object_hash(s: &str) -> bool {
    let s = s.trim();
    (s.len() == 40 || s.len() == 64) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Load a `Side` from a `TreeSpec`, resolving commits to their trees.
pub fn load_side(repo_path: &Path, spec: &TreeSpec) -> Result<Side> {
    match spec {
        TreeSpec::Tree(tree_hash) => {
            let files = load_tree_files(repo_path, tree_hash)?;
            Ok(Side::Tree {
                tree_hash: tree_hash.clone(),
                files,
            })
        }
        TreeSpec::Index => {
            let index = crate::index::Index::load(repo_path)?;
            let files: BTreeMap<String, String> = index
                .entries
                .iter()
                .map(|(p, e)| (p.clone(), e.blob_hash.clone()))
                .collect();
            Ok(Side::Index { files })
        }
        TreeSpec::Worktree => {
            let repo_root = repo_path
                .parent()
                .context("working tree root is the repository root")?;
            let files = walk_worktree(repo_root)?;
            Ok(Side::Worktree { files })
        }
        TreeSpec::Commit(spec) => {
            let commit_hash = resolve_commit(repo_path, spec)?;
            let commit = get_commit(repo_path, &commit_hash)?;
            let files = load_tree_files(repo_path, &commit.tree)?;
            Ok(Side::Tree {
                tree_hash: commit.tree,
                files,
            })
        }
    }
}

/// Walk the working tree, returning repo-relative path -> (sha256 hash, bytes).
/// Skips the `.rusty` directory and symlinks/special files.
fn walk_worktree(repo_root: &Path) -> Result<BTreeMap<String, (String, Vec<u8>)>> {
    let mut files: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    collect_dir(repo_root, "", &mut files)?;
    Ok(files)
}

fn collect_dir(
    dir: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, (String, Vec<u8>)>,
) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".rusty" || name == ".git" {
                continue;
            }
            let child_prefix = if prefix.is_empty() {
                name
            } else {
                format!("{}/{}", prefix, name)
            };
            collect_dir(&path, &child_prefix, files)?;
        } else if file_type.is_file() {
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{}/{}", prefix, name)
            };
            let bytes = std::fs::read(&path)?;
            let hash = crate::objects::hash_bytes(&bytes);
            files.insert(rel, (hash, bytes));
        }
    }
    Ok(())
}

/// Resolve a commit-ish (HEAD / branch / hash) to a commit object hash.
fn resolve_commit(repo_path: &Path, spec: &str) -> Result<String> {
    if spec == "HEAD" {
        return get_head_commit(repo_path)?.context("HEAD is unborn; nothing to diff against");
    }
    // Try a branch ref first.
    let branch_path = repo_path.join(spec);
    if branch_path.is_file() {
        let hash = std::fs::read_to_string(&branch_path)?;
        let hash = hash.trim().to_string();
        if !hash.is_empty() {
            return Ok(hash);
        }
    }
    // Otherwise treat as a raw object hash (commit or tree).
    Ok(spec.to_string())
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

/// Compare two object-backed sides (tree or index) by path and blob hash.
pub fn diff_object_sides(old: &Side, new: &Side) -> ChangedPaths {
    let old_map = side_files(old);
    let new_map = side_files(new);

    let mut changed = ChangedPaths::default();
    for (path, old_hash) in &old_map {
        match new_map.get(path) {
            None => changed.deleted.push(path.clone()),
            Some(new_hash) if new_hash != old_hash => changed.modified.push(path.clone()),
            Some(_) => {}
        }
    }
    for path in new_map.keys() {
        if !old_map.contains_key(path) {
            changed.added.push(path.clone());
        }
    }
    changed.added.sort();
    changed.modified.sort();
    changed.deleted.sort();
    changed
}

/// Compare the working tree side against an object-backed side by hashing
/// worktree files and comparing hashes.
#[allow(dead_code)]
pub fn diff_worktree_vs_object(worktree: &Side, object: &Side) -> ChangedPaths {
    let Side::Worktree { files } = worktree else {
        panic!("diff_worktree_vs_object requires a Worktree side");
    };
    let object_map = side_files(object);

    let mut changed = ChangedPaths::default();
    for (path, (hash, _bytes)) in files {
        match object_map.get(path) {
            None => changed.added.push(path.clone()),
            Some(object_hash) if object_hash != hash => changed.modified.push(path.clone()),
            Some(_) => {}
        }
    }
    for path in object_map.keys() {
        if !files.contains_key(path) {
            changed.deleted.push(path.clone());
        }
    }
    changed.added.sort();
    changed.modified.sort();
    changed.deleted.sort();
    changed
}

fn side_files(side: &Side) -> BTreeMap<String, String> {
    match side {
        Side::Tree { files, .. } => files.clone(),
        Side::Index { files } => files.clone(),
        Side::Worktree { files } => files
            .iter()
            .map(|(p, (h, _))| (p.clone(), h.clone()))
            .collect(),
    }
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
            TreeSpec::Commit(s) if s == "refs/heads/main"
        ));
    }

    #[test]
    fn changed_paths_touched_sorted_deduped() {
        let mut p = ChangedPaths::default();
        p.added = vec!["z.rs".into(), "a.rs".into()];
        p.modified = vec!["m.rs".into()];
        let touched = p.touched();
        assert_eq!(
            touched,
            vec!["a.rs".to_string(), "m.rs".to_string(), "z.rs".to_string()]
        );
    }
}
