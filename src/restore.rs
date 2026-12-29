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
        let id = if ours {
            resolve(p, "HEAD")?
        } else if let Some(state) = crate::rebase::RebaseState::load(p)? {
            state.current_commit.context("No current commit")?
        } else if let Some(pending) = crate::cherry_pick::Pending::load(p)?
            && pending.action() == "revert"
        {
            crate::commit::get_commit(p, &pending.target)?
                .parents
                .into_iter()
                .next()
                .unwrap_or_default()
        } else {
            merge.merge_head
        };
        sides = Some(
            merge
                .conflicts
                .into_iter()
                .map(|c| c.path)
                .collect::<BTreeSet<_>>(),
        );
        if id.is_empty() {
            Default::default()
        } else {
            snapshot(p, &id)?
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
            chosen = crate::prompt::select(
                p,
                &format!("Restore {path}"),
                old,
                Version::stored(p, blob)?,
                true,
                false,
            )?;
            if chosen == before {
                continue;
            }
            blob = chosen.as_ref();
        }
        if disk {
            let file = safe_join(&repo.root, &path)?;
            if !index.contains(&path) {
                ensure!(!file.try_exists()?, "Would overwrite {path}");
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
    tx.commit()
}
