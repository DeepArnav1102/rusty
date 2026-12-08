//! Shared change-set primitives for commit, checkout, and merge.
//!
//! Rusty compares content hashes, so a rename is a deletion plus an addition.
//! That is exactly what the graph needs: remove the old subgraph and index the
//! new path.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

use crate::tree::load_tree_files;

/// Paths that differ between two trees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeDiff {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
}

impl TreeDiff {
    /// Union of old and new paths, sorted and deduplicated.
    pub fn touched_paths(&self) -> Vec<String> {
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

/// Diff two committed trees.
pub fn diff_trees(repo_path: &Path, old_tree: Option<&str>, new_tree: &str) -> Result<TreeDiff> {
    let new_files = load_tree_files(repo_path, new_tree)?;
    let old_files = match old_tree {
        Some(tree) => load_tree_files(repo_path, tree)?,
        None => BTreeMap::new(),
    };

    let mut diff = TreeDiff::default();

    for (path, old_hash) in &old_files {
        match new_files.get(path) {
            None => diff.deleted.push(path.clone()),
            Some(new_hash) if new_hash != old_hash => diff.modified.push(path.clone()),
            Some(_) => {}
        }
    }

    for path in new_files.keys() {
        if !old_files.contains_key(path) {
            diff.added.push(path.clone());
        }
    }

    diff.added.sort();
    diff.modified.sort();
    diff.deleted.sort();
    Ok(diff)
}

/// Pick the best diff base for the next hook.
///
/// Prefer the commit the graph actually indexed (`last_commit`) over the
/// operation's natural parent. A failed hook does not advance the cursor, so
/// the next operation catches up instead of leaving a permanent hole.
#[cfg(feature = "knowledge-graph")]
pub fn graph_base_tree(
    engine: &kg::Engine,
    repo_path: &Path,
    fallback: Option<&str>,
) -> Option<String> {
    if let Ok(Some(commit)) = engine.store().last_commit()
        && let Ok(commit) = crate::commit::get_commit(repo_path, &commit)
    {
        return Some(commit.tree);
    }
    fallback.map(str::to_string)
}

/// Convert a `TreeDiff` into structured `kg::FileChange` items backed by
/// committed blob contents from `new_tree` (never reading the working tree).
#[cfg(feature = "knowledge-graph")]
pub fn build_hook_changes(
    engine: &kg::Engine,
    repo_path: &Path,
    diff: &TreeDiff,
    new_tree: &str,
) -> Result<Vec<kg::FileChange>> {
    let new_files = load_tree_files(repo_path, new_tree)?;
    let mut changes = Vec::with_capacity(
        diff.added.len() + diff.modified.len() + diff.deleted.len(),
    );

    for path in &diff.deleted {
        changes.push(kg::FileChange::deleted(path));
    }

    for path in &diff.added {
        if !engine.supports_path(path) {
            changes.push(kg::FileChange::added_with_content(path, ""));
            continue;
        }
        let blob_hash = new_files
            .get(path)
            .ok_or_else(|| anyhow::anyhow!("missing blob for added path '{path}' in tree {new_tree}"))?;
        let bytes = crate::state::worktree::read_blob(repo_path, blob_hash)?;
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        changes.push(kg::FileChange::added_with_content(path, content));
    }

    for path in &diff.modified {
        if !engine.supports_path(path) {
            changes.push(kg::FileChange::modified(path));
            continue;
        }
        let blob_hash = new_files
            .get(path)
            .ok_or_else(|| anyhow::anyhow!("missing blob for modified path '{path}' in tree {new_tree}"))?;
        let bytes = crate::state::worktree::read_blob(repo_path, blob_hash)?;
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        changes.push(kg::FileChange::modified_with_content(path, content));
    }

    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Tree, TreeEntry};
    use sha2::{Digest, Sha256};
    use std::fs;
    use tempfile::tempdir;

    fn write_tree(repo_path: &Path, files: &[(&str, &str)]) -> String {
        let entries = files
            .iter()
            .map(|(name, hash)| TreeEntry {
                name: (*name).to_string(),
                object_hash: (*hash).to_string(),
                object_type: "blob".to_string(),
            })
            .collect();
        let data = serde_json::to_vec(&Tree { entries }).unwrap();
        let hash = hex::encode(Sha256::digest(&data));
        fs::create_dir_all(repo_path.join("objects").join("trees")).unwrap();
        fs::write(repo_path.join("objects").join("trees").join(&hash), data).unwrap();
        hash
    }

    #[test]
    fn empty_to_tree_adds_everything() {
        let dir = tempdir().unwrap();
        let tree = write_tree(dir.path(), &[("a.rs", "a"), ("b.rs", "b")]);

        let diff = diff_trees(dir.path(), None, &tree).unwrap();

        assert_eq!(diff.added, vec!["a.rs".to_string(), "b.rs".to_string()]);
        assert!(diff.modified.is_empty());
        assert!(diff.deleted.is_empty());
    }

    #[test]
    fn tree_to_empty_deletes_everything() {
        let dir = tempdir().unwrap();
        let old = write_tree(dir.path(), &[("a.rs", "a")]);
        let new = write_tree(dir.path(), &[]);

        let diff = diff_trees(dir.path(), Some(&old), &new).unwrap();

        assert_eq!(diff.deleted, vec!["a.rs".to_string()]);
        assert!(diff.added.is_empty());
        assert!(diff.modified.is_empty());
    }

    #[test]
    fn add_modify_delete_and_identical() {
        let dir = tempdir().unwrap();
        let old = write_tree(
            dir.path(),
            &[("kept.rs", "k"), ("changed.rs", "old"), ("deleted.rs", "d")],
        );
        let new = write_tree(
            dir.path(),
            &[("kept.rs", "k"), ("changed.rs", "new"), ("added.rs", "a")],
        );

        let diff = diff_trees(dir.path(), Some(&old), &new).unwrap();

        assert_eq!(diff.added, vec!["added.rs".to_string()]);
        assert_eq!(diff.modified, vec!["changed.rs".to_string()]);
        assert_eq!(diff.deleted, vec!["deleted.rs".to_string()]);
        assert_eq!(
            diff.touched_paths(),
            vec![
                "added.rs".to_string(),
                "changed.rs".to_string(),
                "deleted.rs".to_string()
            ]
        );

        let same = diff_trees(dir.path(), Some(&new), &new).unwrap();
        assert!(same.is_empty());
        assert!(same.touched_paths().is_empty());
    }

    #[test]
    fn diff_is_sorted_and_deduplicated() {
        let dir = tempdir().unwrap();
        let old = write_tree(dir.path(), &[("z.rs", "1"), ("a.rs", "2")]);
        let new = write_tree(dir.path(), &[("z.rs", "3"), ("a.rs", "4")]);

        let diff = diff_trees(dir.path(), Some(&old), &new).unwrap();

        assert_eq!(diff.modified, vec!["a.rs".to_string(), "z.rs".to_string()]);
        assert_eq!(diff.touched_paths(), diff.modified);
    }
}
