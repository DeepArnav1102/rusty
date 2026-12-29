use crate::{
    commit,
    index::Index,
    objects,
    repository::{Files, current_branch_ref, resolve, snapshot, write_lock},
    state::{revision::resolve_revision, transaction::Transaction, worktree},
    tree,
};
use anyhow::{Result, bail, ensure};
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

fn combine(p: &Path, base: &Files, ours: &Files, theirs: &Files) -> Result<Index> {
    let mut index = Index::new();
    for (name, id) in ours {
        index.add(name.clone(), id.clone());
    }
    for path in changed(base, theirs) {
        let old = base.get(path);
        let current = ours.get(path);
        let new = theirs.get(path);
        if current == new {
            continue;
        }
        if current == old {
            if let Some(id) = new {
                index.add(path.clone(), id.clone());
            } else {
                index.remove(path);
            }
        } else if let (Some(a), Some(b), Some(c)) = (old, current, new) {
            let a = worktree::read_blob(p, a)?;
            let b = worktree::read_blob(p, b)?;
            let c = worktree::read_blob(p, c)?;
            ensure!(
                ![&a, &b, &c].iter().any(|v| v.contains(&0)),
                "Binary conflict: {path}"
            );
            let bytes = diffy::merge_bytes(&a, &b, &c)
                .map_err(|_| anyhow::anyhow!("Merge conflict: {path}"))?;
            index.add(path.clone(), objects::publish(p, "blobs", &bytes)?);
        } else {
            bail!("Merge conflict: {path}")
        }
    }
    index.validate()?;
    Ok(index)
}

pub fn cherry_pick(p: &Path, rev: &str) -> Result<()> {
    let _lock = write_lock(p)?;
    let target = resolve_revision(p, rev)?;
    ensure!(
        target.commit.parents.len() <= 1,
        "Choose a non-merge commit"
    );
    let before = parent_files(p, &target.commit)?;
    let after = snapshot(p, &target.commit_id)?;
    apply_change(p, &before, &after, target.commit.message, "cherry-pick")
}

/// Apply a forward or reverse change while the caller holds the repository lock.
pub(crate) fn apply_change(
    p: &Path,
    before: &Files,
    after: &Files,
    message: String,
    action: &'static str,
) -> Result<()> {
    let head = resolve(p, "HEAD")?;
    let ours = snapshot(p, &head)?;
    let index = combine(p, before, &ours, after)?;
    let branch = current_branch_ref(p)?;
    let tree = tree::write_index_tree(p, &index)?;
    let result = tree::load_tree_files(p, &tree)?;
    ensure!(ours != result, "No changes to commit");
    worktree::ensure_clean_working_tree(p, &ours, &result)?;
    let id = commit::store_commit(p, tree, message, vec![head])?;
    let mut tx = Transaction::new(p, action);
    tx.tree(&result)?;
    tx.metadata(&branch, &id);
    tx.commit()?;
    println!("{id}");
    crate::codegraph::on_commit(p, &id, &crate::codegraph::requested_config(p))
}
