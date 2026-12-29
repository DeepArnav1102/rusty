use crate::cli::AddArgs;
use crate::ignore::{IgnoreConfig, IgnoreEngine};
use crate::index::Index;
use crate::merge::MergeState;
use crate::path_check::safe_join;
use crate::repository::relative_path;
use crate::state::{Repository, lock, transaction::Transaction, worktree};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;
use std::path::Path;

pub fn add(repo: &Repository, args: AddArgs) -> Result<()> {
    let p = &repo.rusty_dir;
    let _guard = lock::begin(p, lock::Mutation::Stage)?;
    let mut index = Index::load(p)?;
    let mut merge = MergeState::load(p)?;
    let selected = select(repo, &args, &index, merge.as_ref())?;
    let mut changes = Vec::new();

    for path in selected {
        let file = safe_join(&repo.root, &path)?;
        let present = worktree::file_type(&file)?.is_some_and(|t| t.is_file());
        let unresolved = merge
            .as_ref()
            .is_some_and(|state| state.conflicts.iter().any(|c| c.path == path));
        if args.interactive || args.patch {
            use crate::prompt::Version;
            let entry = index.entries.get(&path);
            let before = Version::stored(p, entry)?;
            let after = Version::disk(&file, entry.is_some_and(|e| e.executable))?;
            let chosen = crate::prompt::select(
                p,
                &format!("Stage {path}"),
                before,
                after,
                args.patch,
                args.dry_run,
            )?;
            if chosen.as_ref() == entry {
                continue;
            }
            if let Some(e) = chosen {
                index.entries.insert(path.clone(), e);
            } else {
                index.remove(&path);
            }
            if !args.dry_run
                && let Some(state) = &mut merge
            {
                state.stage_path(p, &path, &index)?;
            }
        } else if present {
            let changed = index.stage_file(&path, &file, p, args.dry_run)?;
            if !changed && !unresolved {
                continue;
            }
            if !args.dry_run
                && let Some(state) = &mut merge
            {
                state.stage_path(p, &path, &index)?;
            }
        } else {
            // A directory replacing a tracked file also deletes the old entry.
            ensure!(
                index.contains(&path) || unresolved,
                "Path disappeared: {path}"
            );
            index.remove(&path);
            if let Some(state) = &mut merge {
                state.resolve_path(&path);
            }
        }
        changes.push((path, present));
    }

    if changes.is_empty() {
        println!("Nothing added");
        return Ok(());
    }
    let mut tx = Transaction::new(p, "add");
    tx.index(&index)?;
    if let Some(state) = merge {
        tx.json("MERGE_STATE", &state)?;
    }
    if !args.dry_run {
        tx.commit()?;
    }
    for (path, present) in changes {
        let action = match (args.dry_run, present) {
            (true, true) => "Would add",
            (true, false) => "Would remove",
            (false, true) => "Added",
            (false, false) => "Removed",
        };
        println!("{action} {path}");
    }
    Ok(())
}

/// Resolve the complete batch against the *original* index. Overlapping
/// arguments cannot affect each other's ignore or tracked-only decisions.
fn select(
    repo: &Repository,
    args: &AddArgs,
    index: &Index,
    merge: Option<&MergeState>,
) -> Result<BTreeSet<String>> {
    let mut config = IgnoreConfig::load(&repo.rusty_dir);
    config.use_ignore = !args.force;
    let mut ignore = IgnoreEngine::load(&repo.root, &config);
    let mut scopes = BTreeSet::new();
    if args.paths.is_empty() {
        ensure!(
            args.all || args.update || args.interactive || args.patch,
            "Specify paths, --all or --update"
        );
        scopes.insert(String::new());
    }
    for raw in &args.paths {
        ensure!(!raw.is_empty(), "Empty pathspec");
        ensure!(
            !IgnoreEngine::is_internal_path(raw),
            "Cannot add internal repository files"
        );
        scopes.insert(relative_path(repo, raw)?);
    }

    let mut selected = BTreeSet::new();
    for scope in scopes {
        let dir = repo.root.join(&scope);
        let kind = worktree::file_type(&dir)?;
        let mut tracked = index.descendants(&scope).peekable();
        let mut known = tracked.peek().is_some() || index.contains(&scope);
        selected.extend(tracked.cloned());
        if index.contains(&scope) {
            selected.insert(scope.clone());
        }
        if let Some(state) = merge {
            for conflict in &state.conflicts {
                if Path::new(&conflict.path).starts_with(&scope) {
                    selected.insert(conflict.path.clone());
                    known = true;
                }
            }
        }
        let Some(kind) = kind else {
            ensure!(known, "Path not found: {scope}");
            continue;
        };
        if args.update {
            continue;
        }
        if ignore.is_ignored(&scope, kind.is_dir()) {
            ensure!(
                known,
                "The following path is ignored by an ignore rule:\n  {scope}\nUse 'rusty add -f {scope}' to force."
            );
            continue;
        }
        if kind.is_dir() {
            selected.extend(ignore.discover(&dir)?);
        } else {
            selected.insert(scope);
        }
    }
    Ok(selected)
}
