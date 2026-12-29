use crate::{
    ignore,
    index::Index,
    path_check::safe_join,
    repository::write_lock,
    state::{Repository, transaction::Transaction},
};
use anyhow::Result;

pub fn clean(repo: &Repository, remove: bool, dirs: bool) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    let index = Index::load(p)?;
    let mut engine = ignore::IgnoreEngine::load(&repo.root, &ignore::IgnoreConfig::load(p));
    let mut tx = Transaction::new(p, "clean");
    let cwd = std::env::current_dir()?;
    for path in engine.discover(&cwd)? {
        if index.contains(&path) || path == ".rustyignore" {
            continue;
        }
        let file = safe_join(&repo.root, &path)?;
        if !dirs && file.parent() != Some(&cwd) {
            continue;
        }
        if file
            .ancestors()
            .skip(1)
            .take_while(|a| *a != repo.root)
            .any(|a| a.join(".git").exists() || a.join(".rusty").exists())
        {
            continue;
        }
        if remove {
            tx.file(&path, None);
        }
        println!(
            "{} {path}",
            if remove { "Removing" } else { "Would remove" }
        );
    }
    if remove {
        tx.commit()?;
    }
    Ok(())
}
