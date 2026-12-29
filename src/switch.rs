use crate::{
    checkout,
    path_check::safe_join,
    repository::{check_ref_name, resolve, write_lock},
    state::transaction::Transaction,
};
use anyhow::{Result, ensure};
use std::path::Path;

/// Switch branches, preserving staged and unstaged edits when branching from HEAD.
pub fn switch(p: &Path, branch: &str, create: bool) -> Result<()> {
    if !create {
        return checkout::checkout(p, branch);
    }
    let _lock = write_lock(p)?;
    check_ref_name(branch)?;
    let name = format!("refs/heads/{branch}");
    ensure!(
        !safe_join(p, &name)?.try_exists()?,
        "Branch already exists: {branch}"
    );
    let mut tx = Transaction::new(p, "switch");
    tx.metadata(&name, resolve(p, "HEAD")?);
    tx.metadata("HEAD", format!("ref: {name}\n"));
    tx.commit()?;
    println!("Switched to branch '{branch}'");
    Ok(())
}
