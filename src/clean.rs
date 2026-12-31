use crate::{
    ignore,
    index::Index,
    path_check::safe_join,
    repository::write_lock,
    state::{Repository, transaction::Transaction},
};
use anyhow::Result;

/// Keep rule files and independent repositories out of destructive walks.
pub(crate) fn protected_untracked(repo: &Repository, path: &str) -> Result<bool> {
    if path.split('/').any(|s| s == ".kg") {
        return Ok(true);
    }
    if matches!(path.rsplit('/').next(), Some(".rustyignore" | ".gitignore")) {
        return Ok(true);
    }
    let file = safe_join(&repo.root, path)?;
    for dir in file.ancestors().skip(1).take_while(|a| *a != repo.root) {
        if dir.join(".git").try_exists()?
            || dir.join(".rusty").try_exists()?
            || crate::repository::bare_layout(dir)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn clean(repo: &Repository, args: crate::cli::CleanArgs) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    let index = Index::load(p)?;
    let mut engine = ignore::IgnoreEngine::load(&repo.root, &ignore::IgnoreConfig::load(p));
    let mut tx = Transaction::new(p, "clean");
    let graph = crate::codegraph::requested_config(p);
    let store = repo.root.join(graph.store_dir);
    let cwd = std::env::current_dir()?;
    let remove = (args.force || args.interactive) && !args.dry_run;
    let mut removals = Vec::new();
    let mut scopes = Vec::new();
    for path in args.paths {
        anyhow::ensure!(!path.is_empty(), "Empty path");
        scopes.push(crate::repository::relative_path(repo, &path)?);
    }
    let mut exclusions = ::ignore::gitignore::GitignoreBuilder::new(&repo.root);
    for rule in args.exclude {
        exclusions.add_line(None, &rule)?;
    }
    let exclusions = exclusions.build()?;
    let start = if scopes.is_empty() { &cwd } else { &repo.root };
    let files = if args.include_ignored || args.only_ignored {
        engine.discover_all(start)?
    } else {
        engine.discover(start)?
    };
    for path in files {
        if !scopes.is_empty()
            && !scopes
                .iter()
                .any(|s| std::path::Path::new(&path).starts_with(s))
        {
            continue;
        }
        if args.only_ignored && !engine.is_ignored(&path, false) {
            continue;
        }
        if exclusions
            .matched_path_or_any_parents(&path, false)
            .is_ignore()
        {
            continue;
        }
        if repo.root.join(&path).starts_with(&store)
            || index.contains(&path)
            || protected_untracked(repo, &path)?
        {
            continue;
        }
        let file = safe_join(&repo.root, &path)?;
        if scopes.is_empty() && !args.directories && file.parent() != Some(&cwd) {
            continue;
        }
        if remove {
            let expected = crate::prompt::Version::disk(&file, false)?.map(|v| v.entry());
            if args.interactive && !crate::prompt::confirm(&format!("Remove {path}?"))? {
                continue;
            }
            tx.expect_file(&path, expected);
            tx.file(&path, None);
            removals.push(path);
        } else {
            println!("Would remove {path}");
        }
    }
    if remove {
        tx.commit()?;
        for path in removals {
            println!("Removing {path}");
        }
    }
    Ok(())
}
