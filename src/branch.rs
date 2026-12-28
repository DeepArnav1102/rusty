use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;

use crate::merge;
use crate::repository::get_head_commit;
use crate::state::index::fsync_dir_best_effort;
use crate::state::revision::resolve_revision;
use crate::state::transaction::Transaction;

#[cfg(all(test, feature = "knowledge-graph"))]
pub fn create_branch(repo_path: &Path, branch_name: &str) -> Result<()> {
    create_branch_at(repo_path, branch_name, None)
}

pub fn create_branch_at(
    repo_path: &Path,
    branch_name: &str,
    start_point: Option<&str>,
) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let target_commit = match start_point {
        Some(rev) => resolve_revision(repo_path, rev)?.commit_id,
        None => get_head_commit(repo_path)?
            .ok_or_else(|| anyhow::anyhow!("Cannot create branch: no commits yet"))?,
    };

    let name = format!("refs/heads/{branch_name}");
    crate::state::refs::validate_branch_ref(&name)?;
    let branch_path = crate::path_check::safe_join(repo_path, &name)?;
    crate::objects::verify(repo_path, "commits", &target_commit)?;

    if branch_path.exists() {
        anyhow::bail!("Branch '{}' already exists", branch_name);
    }

    if let Some(parent) = branch_path.parent() {
        fs::create_dir_all(parent)?;
    }

    crate::state::index::write_bytes_atomic(&branch_path, target_commit.as_bytes())?;

    println!("Created branch '{}'", branch_name);

    Ok(())
}

pub fn delete_branch(repo_path: &Path, branch_name: &str, force: bool) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let full_ref = format!("refs/heads/{branch_name}");
    crate::state::refs::validate_branch_ref(&full_ref)?;

    let head_raw = fs::read_to_string(crate::path_check::safe_join(repo_path, "HEAD")?)?;
    if head_raw.trim().strip_prefix("ref: ").map(str::trim) == Some(full_ref.as_str()) {
        bail!(
            "Cannot delete the currently checked-out branch '{}'",
            branch_name
        );
    }

    let branch_path = crate::path_check::safe_join(repo_path, &full_ref)?;
    match fs::symlink_metadata(&branch_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => bail!("Refusing to delete non-file branch '{}'", branch_name),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("Branch '{}' not found", branch_name);
        }
        Err(e) => return Err(e.into()),
    }

    let branch_hash = fs::read_to_string(&branch_path)?.trim().to_string();
    crate::path_check::validate_object_hash(&branch_hash)?;

    if !force
        && let Some(head_hash) = get_head_commit(repo_path)?
        && !merge::is_ancestor(repo_path, &branch_hash, &head_hash)?
    {
        bail!(
            "Branch '{}' is not fully merged into HEAD. Use `rusty branch -D {}` to force delete.",
            branch_name,
            branch_name
        );
    }

    fs::remove_file(&branch_path)?;
    prune_empty_branch_parents(repo_path, &branch_path);
    let _ = remove_branch_upstream(repo_path, branch_name);

    println!(
        "Deleted branch '{}' (was {})",
        branch_name,
        &branch_hash[..8.min(branch_hash.len())]
    );
    Ok(())
}

pub fn rename_branch(repo_path: &Path, old_name_opt: Option<&str>, new_name: &str) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
    let head_raw = fs::read_to_string(&head_path)?;
    let current_ref = head_raw.trim().strip_prefix("ref: ").map(str::trim);

    let old_name = match old_name_opt {
        Some(name) => name.to_string(),
        None => current_ref
            .and_then(|r| r.strip_prefix("refs/heads/"))
            .context("Cannot rename current branch while HEAD is detached")?
            .to_string(),
    };

    let old_ref = format!("refs/heads/{old_name}");
    let new_ref = format!("refs/heads/{new_name}");
    crate::state::refs::validate_branch_ref(&old_ref)?;
    crate::state::refs::validate_branch_ref(&new_ref)?;

    if old_name == new_name {
        return Ok(());
    }

    let old_path = crate::path_check::safe_join(repo_path, &old_ref)?;
    let new_path = crate::path_check::safe_join(repo_path, &new_ref)?;
    if !old_path.is_file() {
        bail!("Branch '{}' not found", old_name);
    }
    if new_path.try_exists()? {
        bail!("Branch '{}' already exists", new_name);
    }

    let tip = fs::read_to_string(&old_path)?.trim().to_string();
    crate::path_check::validate_object_hash(&tip)?;

    let mut tx = Transaction::new(repo_path, "branch -m");
    tx.metadata(&new_ref, format!("{tip}\n"));
    tx.remove(&old_ref);
    if current_ref == Some(old_ref.as_str()) {
        tx.metadata("HEAD", format!("ref: {new_ref}\n"));
    }
    tx.commit()?;
    prune_empty_branch_parents(repo_path, &old_path);
    let _ = rename_branch_upstream(repo_path, &old_name, new_name);

    println!("Renamed branch '{}' -> '{}'", old_name, new_name);
    Ok(())
}

pub fn show_current_branch(repo_path: &Path) -> Result<()> {
    let head = fs::read_to_string(crate::path_check::safe_join(repo_path, "HEAD")?)?;
    if let Some(branch) = head.trim().strip_prefix("ref: refs/heads/") {
        println!("{}", branch.trim());
    }
    Ok(())
}

fn prune_empty_branch_parents(repo_path: &Path, branch_path: &Path) {
    let Ok(floor) = crate::path_check::safe_join(repo_path, "refs/heads") else {
        return;
    };
    if let Some(parent) = branch_path.parent() {
        fsync_dir_best_effort(parent);
    }
    let mut current = branch_path.parent();
    while let Some(dir) = current {
        if dir == floor || !dir.starts_with(&floor) {
            break;
        }
        if fs::remove_dir(dir).is_err() {
            break;
        }
        current = dir.parent();
    }
}

fn remove_branch_upstream(repo_path: &Path, branch: &str) -> Result<()> {
    let config_path = crate::path_check::safe_join(repo_path, "config")?;
    if !config_path.exists() {
        return Ok(());
    }
    let mut val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&config_path)?)?;
    if let Some(upstreams) = val.get_mut("upstreams").and_then(|v| v.as_object_mut())
        && upstreams.remove(branch).is_some()
    {
        let data = serde_json::to_string_pretty(&val)?;
        crate::state::index::write_bytes_atomic(&config_path, data.as_bytes())?;
    }
    Ok(())
}

fn rename_branch_upstream(repo_path: &Path, old_branch: &str, new_branch: &str) -> Result<()> {
    let config_path = crate::path_check::safe_join(repo_path, "config")?;
    if !config_path.exists() {
        return Ok(());
    }
    let mut val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&config_path)?)?;
    if let Some(upstreams) = val.get_mut("upstreams").and_then(|v| v.as_object_mut())
        && let Some(remote) = upstreams.remove(old_branch)
    {
        upstreams.insert(new_branch.to_string(), remote);
        let data = serde_json::to_string_pretty(&val)?;
        crate::state::index::write_bytes_atomic(&config_path, data.as_bytes())?;
    }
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
    let remote_root = crate::path_check::safe_join(repo_path, "refs/remotes")?;

    if !remote_root.exists() {
        return Ok(());
    }

    let mut branches = Vec::new();
    collect_branch_files(&remote_root, &remote_root, &mut branches)?;
    branches.sort();

    for branch in branches {
        println!("  {}", branch);
    }

    Ok(())
}

// ============================================================
// RECURSIVE REF FILE DISCOVERY
// ============================================================

pub(crate) fn collect_branch_files(
    root: &Path,
    current: &Path,
    branches: &mut Vec<String>,
) -> Result<()> {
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
