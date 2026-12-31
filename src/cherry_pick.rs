use crate::{
    commit,
    index::{Index, IndexEntry},
    merge::{MergeConflict, MergeConflictKind, MergeState},
    objects,
    repository::{Files, current_branch_ref, resolve, snapshot},
    state::{
        lock::{Mutation, begin},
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

pub(crate) fn combine(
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
            if let Some((bytes, false)) = crate::merge::text::merge(&a, &b, &c, "ours", "theirs") {
                index.entries.insert(
                    path.clone(),
                    IndexEntry {
                        blob_hash: objects::publish(p, "blobs", bytes.as_bytes())?,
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
    #[serde(default)]
    pub original: Option<String>,
    #[serde(default)]
    pub remaining: std::collections::VecDeque<String>,
    /// The accumulated index before the paused patch in no-commit mode.
    #[serde(default)]
    pub accumulated: Option<Index>,
    #[serde(default)]
    pub mainline: Option<usize>,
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

/// Parent-first traversal of commits reachable from tip but not from base.
pub(crate) fn range(p: &Path, base: &str, tip: &str) -> Result<Vec<String>> {
    let mut seen = crate::merge::collect_ancestors(p, base)?;
    let mut stack = vec![(tip.to_owned(), false)];
    let mut order = Vec::new();
    while let Some((id, expanded)) = stack.pop() {
        if expanded {
            order.push(id);
        } else if seen.insert(id.clone()) {
            let c = commit::get_commit(p, &id)?;
            stack.push((id, true));
            stack.extend(c.parents.into_iter().rev().map(|parent| (parent, false)));
        }
    }
    Ok(order)
}

fn parent(c: &commit::Commit, mainline: Option<usize>) -> Result<Option<&String>> {
    if let Some(n) = mainline {
        ensure!(n > 0 && n <= c.parents.len(), "Invalid mainline parent {n}");
        Ok(c.parents.get(n - 1))
    } else {
        ensure!(
            c.parents.len() <= 1,
            "Merge commit requires a mainline parent (-m) for revert; choose a non-merge commit for cherry-pick"
        );
        Ok(c.parents.first())
    }
}

fn revisions(
    p: &Path,
    args: &[String],
    revert: bool,
    mainline: Option<usize>,
) -> Result<std::collections::VecDeque<String>> {
    let mut ids = std::collections::VecDeque::new();
    for rev in args {
        if let Some((a, b)) = rev.split_once("..") {
            ensure!(
                rev != ".." && !rev.contains("...") && !b.contains(".."),
                "Expected a two-dot range A..B"
            );
            let endpoint = |s: &str| resolve(p, if s.is_empty() { "HEAD" } else { s });
            let mut batch = range(p, &endpoint(a)?, &endpoint(b)?)?;
            ensure!(!batch.is_empty(), "Empty revision range: {rev}");
            if revert {
                batch.reverse();
            }
            ids.extend(batch);
        } else {
            ids.push_back(resolve(p, rev)?);
        }
    }
    for id in &ids {
        parent(&commit::get_commit(p, id)?, mainline)?;
    }
    Ok(ids)
}

pub fn run(
    p: &Path,
    args: crate::cli::ReplayArgs,
    revert: bool,
    mainline: Option<usize>,
) -> Result<()> {
    let starting = !args.revision.is_empty();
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
    let mut pending = if starting {
        let mut remaining = revisions(p, &args.revision, revert, mainline)?;
        Pending {
            original: Some(head.clone()),
            mainline,
            accumulated: if args.no_commit {
                Some(Index {
                    entries: snapshot(p, &head)?,
                })
            } else {
                None
            },
            branch: branch.clone(),
            head: head.clone(),
            target: remaining.pop_front().context("Missing revision")?,
            remaining,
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
    let mut ours = match &pending.accumulated {
        Some(index) => {
            index.validate()?;
            index.entries.clone()
        }
        None => snapshot(p, &head)?,
    };
    // Prepare immutable objects in memory order. Publish the branch, index,
    // worktree and remaining queue together only at a pause or completion.
    let mut expected = ours.clone();
    let mut resuming = !starting;
    let mut tx = Transaction::new(p, action);
    if resuming {
        tx.remove("REPLAY_STATE");
        tx.remove("MERGE_STATE");
    }
    let mut paused = None;
    let mut created = Vec::new();
    loop {
        let (target, metadata) = commit::get_commit_details(p, &pending.target)?;
        let mut before = parent(&target, pending.mainline)?
            .map(|id| snapshot(p, id))
            .transpose()?
            .unwrap_or_default();
        let mut after = snapshot(p, &pending.target)?;
        let message = if revert {
            std::mem::swap(&mut before, &mut after);
            crate::revert::message(&target.message, &pending.target)
        } else {
            target.message
        };
        let (planned, conflicts) = combine(p, &before, &ours, &after)?;
        let skip = resuming && args.skip;
        let index = if !resuming {
            if !conflicts.is_empty() {
                let paths = conflicts
                    .iter()
                    .map(|c| c.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                if pending.accumulated.is_some() {
                    pending.accumulated = Some(Index { entries: ours });
                }
                tx.json("REPLAY_STATE", &pending)?;
                tx.json(
                    "MERGE_STATE",
                    &MergeState {
                        autostash: None,
                        squash: false,
                        strategy: None,
                        merge_head: pending.target.clone(),
                        text_conflicts: Some(conflicts.clone()),
                        conflicts,
                    },
                )?;
                paused = Some(paths);
                ours = planned.entries;
                break;
            }
            planned
        } else {
            let merge = MergeState::load(p)?.context("Missing replay conflicts")?;
            ensure!(
                merge.merge_head == pending.target && !conflicts.is_empty(),
                "Invalid replay state"
            );
            if args.abort {
                let original = pending.original.as_ref().unwrap_or(&head);
                tx.restore_operation(
                    &planned.entries,
                    &Default::default(),
                    &snapshot(p, original)?,
                )?;
                tx.metadata(&branch, original);
                tx.commit()?;
                println!("{action} aborted");
                return crate::codegraph::on_reset(
                    p,
                    Some(original),
                    &crate::codegraph::requested_config(p),
                );
            }
            if skip {
                expected = planned.entries;
                Index {
                    entries: ours.clone(),
                }
            } else {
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
                expected = resolved.entries.clone();
                resolved
            }
        };
        if !skip && pending.accumulated.is_none() {
            ensure!(ours != index.entries, "No changes to commit");
            let tree = tree::write_index_tree(p, &index)?;
            let author = if revert { None } else { metadata.author };
            pending.head = commit::store_commit(p, tree, message, vec![pending.head], author)?;
            created.push(pending.head.clone());
        }
        ours = index.entries;
        resuming = false;
        let Some(next) = pending.remaining.pop_front() else {
            break;
        };
        pending.target = next;
    }
    if starting {
        worktree::ensure_clean_working_tree(p, &expected, &ours, action)?;
        for path in expected.keys().chain(ours.keys()) {
            tx.expect_file(path, expected.get(path).cloned());
        }
        tx.tree(&ours)?;
    } else {
        tx.restore_operation(&expected, &Default::default(), &ours)?;
    }
    if pending.head != head {
        tx.metadata(&branch, &pending.head);
    }
    tx.commit()?;
    for id in created {
        println!("{id}");
        crate::codegraph::on_commit(p, &id, &crate::codegraph::requested_config(p))?;
    }
    if let Some(paths) = paused {
        bail!(
            "Merge conflict: {paths}. Resolve and stage the files, then run `rusty {action} --continue` or `rusty {action} --abort`."
        );
    }
    Ok(())
}
