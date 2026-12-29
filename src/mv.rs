use crate::{
    index::Index,
    path_check::safe_join,
    repository::{relative_path, write_lock},
    state::{Repository, transaction::Transaction},
};
use anyhow::{Context, Result, ensure};
use std::fs;

pub fn move_file(repo: &Repository, source: &str, destination: &str) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    let from = relative_path(repo, source)?;
    let mut to = relative_path(repo, destination)?;
    let src = safe_join(&repo.root, &from)?;
    ensure!(src.is_file(), "Expected a regular file");
    if repo.root.join(&to).is_dir() {
        let name = from.rsplit('/').next().unwrap();
        to = if to.is_empty() {
            name.into()
        } else {
            format!("{to}/{name}")
        };
    }
    let mut index = Index::load(p)?;
    ensure!(
        !index.contains(&to) && !safe_join(&repo.root, &to)?.try_exists()?,
        "Destination already exists"
    );
    let entry = index
        .entries
        .remove(&from)
        .context("Source is not tracked")?;
    index.entries.insert(to.clone(), entry);
    let mut tx = Transaction::new(p, "mv");
    tx.index(&index)?;
    tx.move_file(&from, &to, fs::read(src)?);
    tx.commit()
}
