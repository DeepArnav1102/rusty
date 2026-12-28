use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;

use crate::commit::get_commit;
use crate::index::Index;
use crate::objects;
use crate::path_check::{safe_join, validate_worktree_path};
use crate::repository::get_head_commit;
use crate::state::transaction::Transaction;
use crate::tree::load_tree_files;

pub fn rm_cached(path: &str, repo_path: &Path) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Stage)?;
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;

    let relative_path = crate::ignore::repo_relative(&repo_root, path)?;
    validate_worktree_path(&relative_path)?;

    let mut index = Index::load(repo_path)?;
    if !index.contains(&relative_path) {
        bail!("pathspec '{}' is not tracked", path);
    }

    // Remove from index only.
    // The actual working-tree file remains untouched.
    index.remove(&relative_path);
    index.save(repo_path)?;

    println!("rm '{}'", relative_path);

    Ok(())
}

/// Remove a file or every tracked entry under a directory from the index only.
/// Working-tree files are never touched.
pub fn rm_cached_recursive(path: &str, repo_path: &Path) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Stage)?;
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;
    let relative = crate::ignore::repo_relative(&repo_root, path)?;
    validate_worktree_path(&relative)?;

    let mut index = Index::load(repo_path)?;
    let prefix = format!("{}/", relative);
    let mut to_remove: Vec<String> = index
        .entries
        .keys()
        .filter(|entry| *entry == &relative || entry.starts_with(&prefix))
        .cloned()
        .collect();

    if to_remove.is_empty() {
        bail!("pathspec '{}' is not tracked", path);
    }

    to_remove.sort();
    for entry in to_remove {
        index.remove(&entry);
        println!("rm '{}'", entry);
    }

    index.save(repo_path)?;
    Ok(())
}

/// Remove tracked file(s) from both the staging index and the working tree.
pub fn rm_worktree(path: &str, repo_path: &Path, recursive: bool, force: bool) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;
    let relative = crate::ignore::repo_relative(&repo_root, path)?;
    validate_worktree_path(&relative)?;

    let mut index = Index::load(repo_path)?;
    let targets: Vec<String> = if recursive {
        let prefix = format!("{}/", relative);
        let mut matched: Vec<String> = index
            .entries
            .keys()
            .filter(|entry| *entry == &relative || entry.starts_with(&prefix))
            .cloned()
            .collect();
        matched.sort();
        matched
    } else {
        if !index.contains(&relative) {
            bail!("pathspec '{}' is not tracked", path);
        }
        vec![relative]
    };

    if targets.is_empty() {
        bail!("pathspec '{}' is not tracked", path);
    }

    let head_files = match get_head_commit(repo_path)? {
        Some(hash) => load_tree_files(repo_path, &get_commit(repo_path, &hash)?.tree)?,
        None => Default::default(),
    };

    if !force {
        for rel in &targets {
            let staged_hash = &index.entries[rel].blob_hash;
            if head_files.get(rel) != Some(staged_hash) {
                bail!(
                    "'{}' has changes staged in the index (use -f to force removal)",
                    rel
                );
            }
            let disk_path = safe_join(&repo_root, rel)?;
            match fs::symlink_metadata(&disk_path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    bail!("Refusing to remove symlink '{}'", rel);
                }
                Ok(meta) if meta.is_file() => {
                    if objects::hash_file(&disk_path)? != *staged_hash {
                        bail!(
                            "'{}' has local modifications (use -f to force removal)",
                            rel
                        );
                    }
                }
                Ok(_) => bail!("'{}' is not a regular file", rel),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    let mut tx = Transaction::new(repo_path, "rm");
    for rel in &targets {
        index.remove(rel);
        let disk_path = safe_join(&repo_root, rel)?;
        if matches!(fs::symlink_metadata(&disk_path), Ok(meta) if meta.is_file()) {
            tx.file(rel, None);
        }
    }
    tx.index(&index)?;
    tx.commit()?;

    for rel in targets {
        println!("rm '{}'", rel);
    }
    Ok(())
}
