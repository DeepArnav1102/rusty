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

/// Diff two already-loaded tree maps.
pub fn diff_tree_maps(
    old_files: &BTreeMap<String, String>,
    new_files: &BTreeMap<String, String>,
) -> TreeDiff {
    let mut diff = TreeDiff::default();

    for (path, old_hash) in old_files {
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
    diff
}

/// Diff two committed trees.
pub fn diff_trees(repo_path: &Path, old_tree: Option<&str>, new_tree: &str) -> Result<TreeDiff> {
    let new_files = load_tree_files(repo_path, new_tree)?;
    let old_files = match old_tree {
        Some(tree) => load_tree_files(repo_path, tree)?,
        None => BTreeMap::new(),
    };

    Ok(diff_tree_maps(&old_files, &new_files))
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

/// Result of converting a [`TreeDiff`] into [`kg::FileChange`] items.
#[cfg(feature = "knowledge-graph")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookChangeSet {
    pub changes: Vec<kg::FileChange>,
    pub skipped_non_utf8: Vec<String>,
}

/// Convert a `TreeDiff` into structured `kg::FileChange` items backed by
/// committed blob contents from `new_tree` (never reading the working tree).
#[cfg(all(test, feature = "knowledge-graph"))]
pub fn build_hook_changes(
    engine: &kg::Engine,
    repo_path: &Path,
    diff: &TreeDiff,
    new_tree: &str,
) -> Result<HookChangeSet> {
    let new_files = load_tree_files(repo_path, new_tree)?;
    build_hook_changes_from_files(engine, repo_path, diff, new_tree, &new_files)
}

/// Variant of [`build_hook_changes`] that reuses an already-loaded `new_files` map.
#[cfg(feature = "knowledge-graph")]
pub fn build_hook_changes_from_files(
    engine: &kg::Engine,
    repo_path: &Path,
    diff: &TreeDiff,
    new_tree: &str,
    new_files: &BTreeMap<String, String>,
) -> Result<HookChangeSet> {
    let mut changes =
        Vec::with_capacity(diff.added.len() + diff.modified.len() + diff.deleted.len());
    let mut skipped_non_utf8 = Vec::new();

    for path in &diff.deleted {
        changes.push(kg::FileChange::deleted(path));
    }

    for path in &diff.added {
        if !engine.supports_path(path) {
            changes.push(kg::FileChange::added_with_content(path, ""));
            continue;
        }
        let blob_hash = new_files.get(path).ok_or_else(|| {
            anyhow::anyhow!("missing blob for added path '{path}' in tree {new_tree}")
        })?;
        let bytes = crate::state::worktree::read_blob(repo_path, blob_hash)?;
        let Ok(content) = String::from_utf8(bytes) else {
            skipped_non_utf8.push(path.clone());
            continue;
        };
        changes.push(kg::FileChange::added_with_content(path, content));
    }

    for path in &diff.modified {
        if !engine.supports_path(path) {
            changes.push(kg::FileChange::modified(path));
            continue;
        }
        let blob_hash = new_files.get(path).ok_or_else(|| {
            anyhow::anyhow!("missing blob for modified path '{path}' in tree {new_tree}")
        })?;
        let bytes = crate::state::worktree::read_blob(repo_path, blob_hash)?;
        let Ok(content) = String::from_utf8(bytes) else {
            skipped_non_utf8.push(path.clone());
            continue;
        };
        changes.push(kg::FileChange::modified_with_content(path, content));
    }

    Ok(HookChangeSet {
        changes,
        skipped_non_utf8,
    })
}

/// Compare the engine's stored file hashes with the committed tree.
///
/// Only files the engine would index are compared; unsupported files are
/// ignored. Also verifies that the store does not contain extra indexed files
/// absent from `tree_hash`.
#[cfg(all(test, feature = "knowledge-graph"))]
pub fn verify_tree_manifest(
    engine: &kg::Engine,
    repo_path: &Path,
    tree_hash: &str,
) -> Result<bool> {
    let tree_files = load_tree_files(repo_path, tree_hash)?;
    verify_tree_manifest_from_files(engine, &tree_files)
}

/// Variant of [`verify_tree_manifest`] that reuses an already-loaded `tree_files` map.
#[cfg(feature = "knowledge-graph")]
pub fn verify_tree_manifest_from_files(
    engine: &kg::Engine,
    tree_files: &BTreeMap<String, String>,
) -> Result<bool> {
    let mut supported_count = 0usize;
    for (path, blob_hash) in tree_files {
        if !engine.supports_path(path) || engine.is_ignored(path) {
            continue;
        }
        supported_count += 1;
        match engine.stored_hash(path)? {
            Some(stored) if stored == *blob_hash => {}
            _ => return Ok(false),
        }
    }
    Ok(engine.stats()?.total_files == supported_count)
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
                object_hash: crate::objects::hash_bytes(hash.as_bytes()),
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

    #[cfg(feature = "knowledge-graph")]
    #[test]
    fn verify_tree_manifest_detects_drift_and_matches_when_synced() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        let file = dir.path().join("lib.rs");
        fs::write(&file, "pub fn one() {}\n").unwrap();
        let mut index = crate::index::Index::load(&repo_path).unwrap();
        let hash = crate::objects::hash_objects(&file, &repo_path).unwrap();
        index.add("lib.rs".to_string(), hash);
        index.save(&repo_path).unwrap();
        let commit_hash = crate::commit::create_commit(&repo_path, "initial".to_string()).unwrap();
        let commit = crate::commit::get_commit(&repo_path, &commit_hash).unwrap();

        let config = super::super::config::KgConfig::default();
        let mut engine = kg::Engine::open_with_config(dir.path(), config.engine_config()).unwrap();
        assert!(verify_tree_manifest(&engine, &repo_path, &commit.tree).unwrap());

        // Drift the store content relative to the committed tree.
        fs::write(&file, "pub fn drifted() {}\n").unwrap();
        engine.update_file("lib.rs").unwrap();
        assert!(!verify_tree_manifest(&engine, &repo_path, &commit.tree).unwrap());
    }

    #[cfg(feature = "knowledge-graph")]
    #[test]
    fn build_hook_changes_records_non_utf8_without_dropping_silently() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        let good = dir.path().join("good.rs");
        let bad = dir.path().join("bad.rs");
        fs::write(&good, "pub fn good() {}\n").unwrap();
        fs::write(&bad, [0xff, 0xfe, 0xfd]).unwrap();

        let good_hash = crate::objects::hash_objects(&good, &repo_path).unwrap();
        let bad_hash = crate::objects::hash_objects(&bad, &repo_path).unwrap();
        let tree = Tree {
            entries: vec![
                TreeEntry {
                    name: "good.rs".to_string(),
                    object_hash: good_hash,
                    object_type: "blob".to_string(),
                },
                TreeEntry {
                    name: "bad.rs".to_string(),
                    object_hash: bad_hash,
                    object_type: "blob".to_string(),
                },
            ],
        };
        let tree_data = serde_json::to_vec(&tree).unwrap();
        let tree_hash = hex::encode(Sha256::digest(&tree_data));
        fs::write(
            repo_path.join("objects").join("trees").join(&tree_hash),
            tree_data,
        )
        .unwrap();

        let diff = diff_trees(&repo_path, None, &tree_hash).unwrap();
        let config = super::super::config::KgConfig::default();
        let engine = kg::Engine::open_with_config(dir.path(), config.engine_config()).unwrap();
        let change_set = build_hook_changes(&engine, &repo_path, &diff, &tree_hash).unwrap();

        assert_eq!(change_set.skipped_non_utf8, vec!["bad.rs".to_string()]);
        assert_eq!(change_set.changes.len(), 1);
        assert_eq!(change_set.changes[0].path, "good.rs");
    }
}
