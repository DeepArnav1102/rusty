use crate::cli::RmArgs;
use crate::index::Index;
use crate::merge::MergeState;
use crate::objects;
use crate::path_check::safe_join;
use crate::repository::{relative_path, snapshot};
use crate::state::{Repository, lock, transaction::Transaction, worktree};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

pub fn remove(repo: &Repository, args: RmArgs) -> Result<()> {
    let p = &repo.rusty_dir;
    let _guard = lock::begin(p, lock::Mutation::Stage)?;
    let mut index = Index::load(p)?;
    let selected = select(repo, &args, &index)?;
    if selected.is_empty() {
        return Ok(());
    }
    let head = if args.force {
        None
    } else {
        repo.head_commit()?.map(|id| snapshot(p, &id)).transpose()?
    };
    let mut tx = Transaction::new(p, if args.cached { "rm --cached" } else { "rm" });
    for path in &selected {
        let file = safe_join(&repo.root, path)?;
        let entry = &index.entries[path];
        let kind = worktree::file_type(&file)?;
        let present = kind.is_some_and(|t| t.is_file());
        if !args.force {
            // Keep accepting already missing paths for --cached. With a
            // working file, don't drop a third version held only in the index.
            let staged = head.as_ref().and_then(|h| h.get(path)) != Some(entry);
            ensure!(
                !staged
                    || (args.cached
                        && (kind.is_none() || (present && entry.matches_disk(&file)?))),
                "Cannot remove '{path}': staged changes would be lost. Use -f to force."
            );
            if !args.cached && present {
                ensure!(
                    entry.matches_disk(&file)?,
                    "Cannot remove '{path}': local changes would be lost. Use -f to force."
                );
                // Don't delete the last good copy of a corrupt committed blob.
                objects::verify(p, "blobs", &entry.blob_hash)?;
            }
        }
        if !args.cached {
            ensure!(
                !kind.is_some_and(|t| t.is_dir()),
                "Expected a tracked file: {path}"
            );
            if present {
                tx.remove_tracked(path, (!args.force).then_some(entry));
            }
        }
        index.remove(path);
    }
    let merge = MergeState::load(p)?;
    if !args.dry_run {
        if args.cached && merge.is_none() {
            index.save(p)?;
        } else {
            if let Some(mut state) = merge {
                state.conflicts.retain(|c| !selected.contains(&c.path));
                tx.json("MERGE_STATE", &state)?;
            }
            tx.index(&index)?;
            tx.commit()?;
        }
    }
    for path in selected {
        let action = if args.dry_run { "Would remove" } else { "rm" };
        println!("{action} '{path}'");
    }
    Ok(())
}

/// Only index entries can be removed, even with `-rf`. Resolve every
/// argument before mutating anything so overlapping paths are harmless.
fn select(repo: &Repository, args: &RmArgs, index: &Index) -> Result<BTreeSet<String>> {
    let mut selected = BTreeSet::new();
    for raw in &args.paths {
        ensure!(!raw.is_empty(), "Empty pathspec");
        let path = relative_path(repo, raw)?;
        if index.contains(&path) {
            selected.insert(path);
            continue;
        }
        let mut matches = index.descendants(&path).peekable();
        if matches.peek().is_none() {
            ensure!(args.ignore_unmatch, "pathspec '{raw}' is not tracked");
            continue;
        }
        ensure!(
            args.recursive,
            "Refusing to remove directory '{raw}' without -r"
        );
        selected.extend(matches.cloned());
    }
    Ok(selected)
}
