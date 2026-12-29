use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::Path;

use crate::cli::BranchArgs;
use crate::path_check::safe_join;
use crate::repository::{check_ref_name, resolve, write_lock};
use crate::state::{Repository, refs, transaction::Transaction};

pub fn run(repo: &Repository, args: BranchArgs) -> Result<()> {
    let p = &repo.rusty_dir;
    if args.show_current {
        if let Some(name) = repo.current_branch_name()? {
            println!("{name}");
        }
        return Ok(());
    }
    let Some(name) = args.name else {
        return list_branches(p, args.remote, args.all);
    };
    if args.rename {
        rename(repo, &name, args.second.as_deref())
    } else if args.delete || args.force_delete {
        delete(repo, &name, args.force_delete)
    } else if let Some(start) = args.second {
        create_at(p, &name, &start)
    } else {
        create_branch(p, &name)
    }
}

/// Callers hold the repository lock until the ref has been published.
pub(crate) fn new_ref(p: &Path, branch: &str) -> Result<String> {
    check_ref_name(branch)?;
    ensure!(
        !branch.starts_with("refs/"),
        "Branch names cannot start with the reserved prefix 'refs/'"
    );
    let name = format!("refs/heads/{branch}");
    ensure!(
        !safe_join(p, &name)?.try_exists()?,
        "Branch '{branch}' already exists"
    );
    Ok(name)
}

pub fn create_branch(repo_path: &Path, branch_name: &str) -> Result<()> {
    create_at(repo_path, branch_name, "HEAD")
}

fn create_at(p: &Path, branch: &str, start: &str) -> Result<()> {
    let _lock = write_lock(p)?;
    let name = new_ref(p, branch)?;
    ensure!(
        Repository::from_path(p)?.current_symbolic_ref()?.as_ref() != Some(&name),
        "Cannot replace the current branch '{branch}'"
    );
    let mut tx = Transaction::new(p, "branch");
    tx.metadata(&name, resolve(p, start)?);
    tx.commit()?;
    println!("Created branch '{branch}'");
    Ok(())
}

fn rename(repo: &Repository, first: &str, second: Option<&str>) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    let current = repo.current_branch_name()?;
    let (old, new) = match second {
        Some(new) => (first, new),
        None => (current.as_deref().context("HEAD is detached")?, first),
    };
    check_ref_name(old)?;
    let source = format!("refs/heads/{old}");
    let dest = new_ref(p, new)?;
    let active = current.as_deref() == Some(old);
    ensure!(
        current.as_deref() != Some(new),
        "Cannot replace the current branch"
    );
    let mut tx = Transaction::new(p, "branch rename");
    if let Some(tip) = refs::read_ref_value(repo, &source)? {
        crate::commit::get_commit(p, &tip)?;
        tx.remove(&source);
        tx.metadata(&dest, tip);
    } else {
        // Before the first commit only symbolic HEAD exists.
        ensure!(
            active && !safe_join(p, &source)?.try_exists()?,
            "Branch '{old}' does not exist"
        );
    }
    if active {
        tx.metadata("HEAD", format!("ref: {dest}\n"));
    }
    tx.commit()?;
    println!("Renamed branch '{old}' to '{new}'");
    Ok(())
}

fn delete(repo: &Repository, branch: &str, force: bool) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    check_ref_name(branch)?;
    ensure!(
        repo.current_branch_name()?.as_deref() != Some(branch),
        "Cannot delete the current branch '{branch}'"
    );
    let name = format!("refs/heads/{branch}");
    let tip = refs::read_ref_value(repo, &name)?
        .with_context(|| format!("Branch '{branch}' does not exist"))?;
    if !force {
        let head = resolve(p, "HEAD")?;
        ensure!(
            crate::merge::is_ancestor(p, &tip, &head)?,
            "Branch '{branch}' is not fully merged into HEAD. Use -D to delete it anyway."
        );
    }
    let mut tx = Transaction::new(p, "branch delete");
    tx.remove(&name);
    tx.commit()?;
    println!("Deleted branch '{branch}' (was {tip})");
    Ok(())
}

// ============================================================
// BRANCH LISTING
// ============================================================

pub fn list_branches(repo_path: &Path, remote: bool, all: bool) -> Result<()> {
    let head = fs::read_to_string(crate::path_check::safe_join(repo_path, "HEAD")?)?;

    let current_branch = head.strip_prefix("ref: refs/heads/").unwrap_or("").trim();

    if all {
        list_local_branches(repo_path, current_branch)?;

        list_remote_branches(repo_path)?;

        return Ok(());
    }

    if remote {
        list_remote_branches(repo_path)?;

        return Ok(());
    }

    list_local_branches(repo_path, current_branch)?;

    Ok(())
}

// ============================================================
// LOCAL BRANCHES
// ============================================================

fn list_local_branches(repo_path: &Path, current_branch: &str) -> Result<()> {
    let heads_path = crate::path_check::safe_join(repo_path, "refs/heads")?;

    if !heads_path.exists() {
        return Ok(());
    }

    let mut branches = Vec::new();

    collect_branch_files(&heads_path, &heads_path, &mut branches)?;

    branches.sort();

    for branch in branches {
        if branch == current_branch {
            println!("* {}", branch);
        } else {
            println!("  {}", branch);
        }
    }

    Ok(())
}

// ============================================================
// REMOTE BRANCHES
// ============================================================

fn list_remote_branches(repo_path: &Path) -> Result<()> {
    let remote_path = crate::path_check::safe_join(repo_path, "refs/remotes/origin")?;

    if !remote_path.exists() {
        return Ok(());
    }

    let mut branches = Vec::new();

    collect_branch_files(&remote_path, &remote_path, &mut branches)?;

    branches.sort();

    for branch in branches {
        println!("  origin/{}", branch);
    }

    Ok(())
}

// ============================================================
// RECURSIVE REF FILE DISCOVERY
// ============================================================

fn collect_branch_files(root: &Path, current: &Path, branches: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();

        if entry.file_type()?.is_dir() {
            collect_branch_files(root, &path, branches)?;
        } else if entry.file_type()?.is_file() {
            let relative = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");

            branches.push(relative);
        }
    }

    Ok(())
}
