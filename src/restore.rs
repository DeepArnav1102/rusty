use crate::{cli::RestoreArgs, prompt::Version};
use crate::{
    index::Index,
    objects,
    path_check::safe_join,
    repository::{self, relative_path, resolve, snapshot, write_lock},
    state::{Repository, transaction::Transaction},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub fn restore(repo: &Repository, args: RestoreArgs) -> Result<()> {
    apply(repo, args, false)
}

/// Path checkout overlays the working tree only, regardless of the source.
pub fn checkout_paths(repo: &Repository, source: Option<String>, paths: Vec<String>) -> Result<()> {
    apply(
        repo,
        RestoreArgs {
            source,
            paths,
            ..Default::default()
        },
        true,
    )
}

fn apply(repo: &Repository, args: RestoreArgs, overlay: bool) -> Result<()> {
    let p = &repo.rusty_dir;
    let RestoreArgs {
        source,
        staged,
        worktree,
        paths,
        ours,
        theirs,
        patch,
    } = args;
    let disk = worktree || !staged;
    let _lock = if overlay {
        write_lock(p)?
    } else {
        crate::state::lock::begin(p, crate::state::lock::Mutation::Restore)?
    };
    ensure!(
        !(patch && staged && disk),
        "Select one patch destination at a time"
    );
    let mut index = Index::load(p)?;
    let mut sides = None;
    let from = if ours || theirs {
        let merge = crate::merge::MergeState::load(p)?.context("No conflict in progress")?;
        let pending = crate::cherry_pick::Pending::load(p)?;
        sides = Some(
            merge
                .conflicts
                .into_iter()
                .map(|c| c.path)
                .collect::<BTreeSet<_>>(),
        );
        if ours && let Some(index) = pending.as_ref().and_then(|s| s.accumulated.as_ref()) {
            index.validate()?;
            index.entries.clone()
        } else if ours {
            snapshot(p, &resolve(p, "HEAD")?)?
        } else if let Some(state) = crate::rebase::RebaseState::load(p)? {
            state.incoming(p)?
        } else if let Some(pending) = pending
            && pending.action() == "revert"
        {
            crate::commit::get_commit(p, &pending.target)?
                .parents
                .get(pending.mainline.unwrap_or(1).saturating_sub(1))
                .map(|parent| snapshot(p, parent))
                .transpose()?
                .unwrap_or_default()
        } else {
            snapshot(p, &merge.merge_head)?
        }
    } else if let Some(rev) = source {
        snapshot(p, &resolve(p, &rev)?)?
    } else if staged {
        repository::get_head_commit(p)?
            .map(|id| snapshot(p, &id))
            .transpose()?
            .unwrap_or_default()
    } else {
        index.entries.clone()
    };
    let mut all: BTreeSet<_> = from.keys().cloned().collect();
    if !overlay {
        all.extend(index.entries.keys().cloned());
    }
    if let Some(paths) = sides {
        all = paths;
    }
    let mut selected = BTreeSet::new();
    for raw in paths {
        ensure!(!raw.is_empty(), "Empty pathspec");
        let path = relative_path(repo, &raw)?;
        let matches: Vec<_> = all
            .iter()
            .filter(|s| path.is_empty() || **s == path || s.starts_with(&format!("{path}/")))
            .cloned()
            .collect();
        ensure!(!matches.is_empty(), "Path not tracked: {raw}");
        selected.extend(matches);
    }
    let mut tx = Transaction::new(p, if overlay { "checkout" } else { "restore" });
    let mut selections = crate::prompt::Selections::new();
    for path in selected {
        let mut blob = from.get(&path);
        if let Some(id) = blob {
            objects::verify(p, "blobs", &id.blob_hash)?;
        }
        let chosen;
        if patch {
            let old = if staged {
                Version::stored(p, index.entries.get(&path))?
            } else {
                let old = Version::disk(&safe_join(&repo.root, &path)?, false)?;
                tx.expect_file(&path, old.as_ref().map(Version::entry));
                old
            };
            let before = old.as_ref().map(Version::entry);
            let version = crate::prompt::select(
                &format!("Restore {path}"),
                old,
                Version::stored(p, blob)?,
                true,
            )?;
            chosen = version.as_ref().map(Version::entry);
            if chosen == before {
                continue;
            }
            selections.push(version)?;
            blob = chosen.as_ref();
        }
        if disk {
            let file = safe_join(&repo.root, &path)?;
            if !index.contains(&path) {
                let command = if overlay { "checkout" } else { "restore" };
                ensure!(
                    !file.try_exists()?,
                    "Cannot {command}: untracked path '{path}' would be overwritten"
                );
                tx.expect_file(&path, None);
            }
            tx.file(&path, blob);
        }
        if staged {
            if let Some(id) = blob {
                index.entries.insert(path, id.clone());
            } else {
                index.remove(&path);
            }
        }
    }
    if staged {
        tx.index(&index)?;
    }
    selections.publish(p)?;
    tx.commit()
}
