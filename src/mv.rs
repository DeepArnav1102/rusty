use crate::{
    index::Index,
    path_check::safe_join,
    repository::{relative_path, write_lock},
    state::{Repository, transaction::Transaction},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::Path};

pub fn move_files(repo: &Repository, mut paths: Vec<String>, force: bool, dry: bool) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    ensure!(paths.iter().all(|s| !s.is_empty()), "Empty path");
    let dest = relative_path(repo, &paths.pop().context("Missing destination")?)?;
    let dir = repo.root.join(&dest).is_dir();
    ensure!(
        dir || paths.len() == 1,
        "Multiple sources require a directory"
    );
    let mut index = Index::load(p)?;
    let mut moves = BTreeMap::new();
    let mut targets = std::collections::BTreeSet::new();
    for raw in paths {
        let src = relative_path(repo, &raw)?;
        crate::path_check::validate_worktree_path(&src)?;
        let name = src.rsplit('/').next().unwrap();
        let target = if !dir {
            dest.clone()
        } else if dest.is_empty() {
            name.to_string()
        } else {
            format!("{dest}/{name}")
        };
        ensure!(
            !Path::new(&target).starts_with(&src),
            "Cannot move into itself"
        );
        let source = safe_join(&repo.root, &src)?;
        ensure!(
            index.contains(&src) || index.descendants(&src).next().is_some(),
            "Source is not tracked"
        );
        for item in walkdir::WalkDir::new(&source).follow_root_links(false) {
            let item = item?;
            let from = item
                .path()
                .strip_prefix(&repo.root)?
                .to_str()
                .context("Non UTF-8 path")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            crate::path_check::validate_worktree_path(&from)?;
            if item.file_type().is_dir() {
                ensure!(
                    !item.path().join(".git").try_exists()?
                        && !item.path().join(".rusty").try_exists()?
                        && !crate::repository::bare_layout(item.path()),
                    "Nested repository"
                );
                continue;
            }
            ensure!(item.file_type().is_file(), "Expected regular file");
            let to = format!("{target}{}", &from[src.len()..]);
            crate::path_check::validate_worktree_path(&to)?;
            ensure!(
                targets.insert(to.clone()) && moves.insert(from, to).is_none(),
                "Overlapping moves"
            );
        }
        for path in index
            .descendants(&src)
            .chain(index.contains(&src).then_some(&src))
        {
            ensure!(moves.contains_key(path), "Missing tracked source: {path}");
        }
    }
    let mut tx = Transaction::new(p, "mv");
    for (from, to) in &moves {
        ensure!(!moves.contains_key(to), "Overlapping moves");
        let dst = safe_join(&repo.root, to)?;
        let existing = crate::prompt::Version::disk(&dst, false)?;
        ensure!(
            !dst.is_dir() && (force || (!index.contains(to) && existing.is_none())),
            "Destination already exists: {to}"
        );
        tx.expect_file(to, existing.as_ref().map(crate::prompt::Version::entry));
        if let Some(entry) = index.entries.remove(from) {
            index.entries.insert(to.clone(), entry);
        } else {
            ensure!(
                !index.contains(to),
                "Untracked source would replace tracked file"
            );
        }
        let file = safe_join(&repo.root, from)?;
        let executable = crate::index::executable(&fs::symlink_metadata(&file)?).unwrap_or(false);
        tx.move_file(from, to, fs::read(file)?, executable);
    }
    tx.index(&index)?;
    if !dry {
        tx.commit()?;
    }
    for (from, to) in moves {
        println!(
            "{} {from} -> {to}",
            if dry { "Would move" } else { "Moved" }
        );
    }
    Ok(())
}
