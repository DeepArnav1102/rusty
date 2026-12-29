use crate::{
    commit,
    index::{Index, IndexEntry},
    merge::{MergeConflict, MergeConflictKind, MergeState},
    objects,
    repository::{Files, current_branch_ref, resolve, snapshot},
    state::{
        lock::{Mutation, begin},
        revision::resolve_revision,
        transaction::Transaction,
        worktree,
    },
    tree,
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeSet, path::Path};

pub(crate) fn parent_files(p: &Path, c: &commit::Commit) -> Result<Files> {
    c.parents
        .first()
        .map(|id| snapshot(p, id))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn changed<'a>(before: &'a Files, after: &'a Files) -> BTreeSet<&'a String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .collect()
}

fn combine(
    p: &Path,
    base: &Files,
    ours: &Files,
    theirs: &Files,
) -> Result<(Index, Vec<MergeConflict>)> {
    let mut conflicts = Vec::new();
    let mut index = Index {
        entries: ours.clone(),
    };
    for path in changed(base, theirs) {
        let old = base.get(path);
        let current = ours.get(path);
        let new = theirs.get(path);
        if current == new {
            continue;
        }
        if current == old {
            if let Some(id) = new {
                index.entries.insert(path.clone(), id.clone());
            } else {
                index.remove(path);
            }
        } else if let (Some(a), Some(b), Some(c)) = (old, current, new) {
            if let Some(entry) = b.merge_independent(a, c) {
                index.entries.insert(path.clone(), entry);
                continue;
            }
            let executable = b.merge_mode(a, c);
            let a = worktree::read_blob(p, &a.blob_hash)?;
            let b = worktree::read_blob(p, &b.blob_hash)?;
            let c = worktree::read_blob(p, &c.blob_hash)?;
            if ![&a, &b, &c].iter().any(|v| v.contains(&0))
                && let Ok(bytes) = diffy::merge_bytes(&a, &b, &c)
            {
                index.entries.insert(
                    path.clone(),
                    IndexEntry {
                        blob_hash: objects::publish(p, "blobs", &bytes)?,
                        executable,
                    },
                );
            } else {
                conflicts.push(MergeConflict {
                    path: path.clone(),
                    kind: MergeConflictKind::BothModified,
                });
            }
        } else {
            let kind = if current.is_none() {
                if let Some(entry) = new {
                    index.entries.insert(path.clone(), entry.clone());
                }
                MergeConflictKind::DeleteModify
            } else if new.is_none() {
                MergeConflictKind::ModifyDelete
            } else {
                MergeConflictKind::AddAdd
            };
            conflicts.push(MergeConflict {
                path: path.clone(),
                kind,
            });
        }
    }
    index.validate()?;
    Ok((index, conflicts))
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Pending {
    pub branch: String,
    pub head: String,
    pub target: String,
    revert: bool,
}

impl Pending {
    pub(crate) fn load(p: &Path) -> Result<Option<Self>> {
        let path = crate::path_check::safe_join(p, "REPLAY_STATE")?;
        if !path.try_exists()? {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&std::fs::read(path)?)?))
    }

    pub(crate) fn action(&self) -> &'static str {
        if self.revert { "revert" } else { "cherry-pick" }
    }
}

pub fn run(p: &Path, args: crate::cli::ReplayArgs, revert: bool) -> Result<()> {
    ensure!(!revert || !args.skip, "revert does not support --skip");
    let starting = args.revision.is_some();
    let _lock = begin(
        p,
        if starting {
            Mutation::Normal
        } else {
            Mutation::Replay
        },
    )?;
    let action = if revert { "revert" } else { "cherry-pick" };
    let head = resolve(p, "HEAD")?;
    let branch = current_branch_ref(p)?;
    let pending = if let Some(rev) = args.revision {
        Pending {
            branch: branch.clone(),
            head: head.clone(),
            target: resolve_revision(p, &rev)?.commit_id,
            revert,
        }
    } else {
        let state = Pending::load(p)?.with_context(|| format!("No {action} in progress"))?;
        ensure!(
            state.revert == revert && state.branch == branch && state.head == head,
            "Operation or HEAD does not match pending {action}"
        );
        state
    };
    let target = commit::get_commit(p, &pending.target)?;
    ensure!(target.parents.len() <= 1, "Choose a non-merge commit");
    let mut before = parent_files(p, &target)?;
    let mut after = snapshot(p, &pending.target)?;
    let message = if revert {
        std::mem::swap(&mut before, &mut after);
        crate::revert::message(&target.message, &pending.target)
    } else {
        target.message
    };
    let ours = snapshot(p, &head)?;
    let (planned, conflicts) = combine(p, &before, &ours, &after)?;
    let mut tx = Transaction::new(p, action);
    let index = if starting {
        worktree::ensure_clean_working_tree(p, &ours, &planned.entries)?;
        for path in ours.keys().chain(planned.entries.keys()) {
            tx.expect_file(path, ours.get(path).cloned());
        }
        tx.tree(&planned.entries)?;
        if !conflicts.is_empty() {
            let paths = conflicts
                .iter()
                .map(|c| c.path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            tx.json("REPLAY_STATE", &pending)?;
            tx.json(
                "MERGE_STATE",
                &MergeState {
                    merge_head: pending.target,
                    text_conflicts: Some(conflicts.clone()),
                    conflicts,
                },
            )?;
            tx.commit()?;
            bail!(
                "Merge conflict: {paths}. Resolve and stage the files, then run `rusty {action} --continue` or `rusty {action} --abort`."
            );
        }
        planned
    } else {
        let merge = MergeState::load(p)?.context("Missing replay conflicts")?;
        ensure!(
            merge.merge_head == pending.target && !conflicts.is_empty(),
            "Invalid replay state"
        );
        tx.remove("REPLAY_STATE");
        tx.remove("MERGE_STATE");
        if args.abort || args.skip {
            tx.restore_operation(&planned.entries, &Default::default(), &ours)?;
            tx.commit()?;
            println!("{action} {}", if args.skip { "skipped" } else { "aborted" });
            return Ok(());
        }
        ensure!(
            !merge.has_unresolved_conflicts(),
            "Unresolved conflicts remain; stage the resolutions first"
        );
        let staged = Index::load(p)?;
        merge.validate_resolution(p, &staged)?;
        // The real index stays intact; commit only paths in the selected patch.
        let mut resolved = Index {
            entries: ours.clone(),
        };
        for path in changed(&before, &after) {
            if let Some(entry) = staged.entries.get(path) {
                resolved.entries.insert(path.clone(), entry.clone());
            } else {
                resolved.remove(path);
            }
        }
        resolved.validate()?;
        resolved
    };
    ensure!(ours != index.entries, "No changes to commit");
    let tree = tree::write_index_tree(p, &index)?;
    let id = commit::store_commit(p, tree, message, vec![head])?;
    tx.metadata(&branch, &id);
    tx.commit()?;
    println!("{id}");
    crate::codegraph::on_commit(p, &id, &crate::codegraph::requested_config(p))
}
