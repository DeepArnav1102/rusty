use crate::{
    cherry_pick::{apply_change, parent_files},
    repository::{snapshot, write_lock},
    state::revision::resolve_revision,
};
use anyhow::{Result, ensure};
use std::path::Path;

pub fn revert(p: &Path, rev: &str) -> Result<()> {
    let _lock = write_lock(p)?;
    let target = resolve_revision(p, rev)?;
    ensure!(
        target.commit.parents.len() <= 1,
        "Choose a non-merge commit"
    );
    let before = snapshot(p, &target.commit_id)?;
    let after = parent_files(p, &target.commit)?;
    let message = format!(
        "Revert \"{}\"\n\nThis reverts {}.",
        target.commit.message, target.commit_id
    );
    apply_change(p, &before, &after, message, "revert")
}
