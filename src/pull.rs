use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

use crate::fetch::fetch_locked;
use crate::merge;
use crate::rebase::{self, RebaseOptions};
use crate::remote;

#[derive(Debug, Default, Clone)]
pub struct PullOptions {
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub rebase: bool,
    pub ff_only: bool,
    pub allow_missing_graph: bool,
}

#[allow(dead_code)]
pub fn pull(repo_path: &Path) -> Result<()> {
    pull_with_options(repo_path, false)
}

pub fn pull_with_options(repo_path: &Path, allow_missing_graph: bool) -> Result<()> {
    pull_with_full_options(
        repo_path,
        PullOptions {
            allow_missing_graph,
            ..PullOptions::default()
        },
    )
}

pub fn pull_with_full_options(repo_path: &Path, options: PullOptions) -> Result<()> {
    if options.rebase && options.ff_only {
        anyhow::bail!("Cannot combine --rebase with --ff-only");
    }

    let lock = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    // ── Block pull during active merge ─────────────────────────────────
    if merge::is_merge_in_progress(repo_path) {
        anyhow::bail!(
            "Merge in progress. Commit the merge or abort it first \
             (rusty merge --abort)."
        );
    }

    // ------------------------------------------------------------
    // 1. Read HEAD
    // ------------------------------------------------------------

    let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
    let head = fs::read_to_string(&head_path)?.trim().to_string();

    // ------------------------------------------------------------
    // 2. Pull requires an attached HEAD
    // ------------------------------------------------------------

    let branch_ref = head
        .strip_prefix("ref: ")
        .context("Cannot pull while HEAD is detached")?
        .trim();

    crate::state::refs::validate_branch_ref(branch_ref)?;
    let branch = branch_ref
        .strip_prefix("refs/heads/")
        .context("Invalid HEAD reference")?;

    if branch.is_empty() {
        anyhow::bail!("Cannot determine current branch");
    }

    let remote_name =
        remote::resolve_remote_for_branch(repo_path, options.remote.as_deref(), Some(branch))?;
    let target_branch = options.branch.as_deref().unwrap_or(branch);
    crate::state::refs::validate_branch_ref(&format!("refs/heads/{target_branch}"))?;

    println!(
        "Pulling '{}/{}' into '{}'...",
        remote_name, target_branch, branch
    );

    // ------------------------------------------------------------
    // 3. Fetch remote branches
    // ------------------------------------------------------------

    fetch_locked(repo_path, &remote_name, None, &lock)?;

    // ------------------------------------------------------------
    // 4. Verify remote tracking branch exists
    // ------------------------------------------------------------

    let remote_branch = format!("refs/remotes/{remote_name}/{target_branch}");
    let remote_branch_path = crate::path_check::safe_join(repo_path, &remote_branch)?;

    if !remote_branch_path.exists() {
        anyhow::bail!(
            "No remote tracking branch '{}/{}' to pull from.",
            remote_name,
            target_branch
        );
    }

    let remote_hash = fs::read_to_string(&remote_branch_path)?.trim().to_string();
    if remote_hash.is_empty() {
        anyhow::bail!(
            "No remote tracking branch '{}/{}' to pull from.",
            remote_name,
            target_branch
        );
    }
    crate::path_check::validate_object_hash(&remote_hash)?;

    // ------------------------------------------------------------
    // 5. Rebase or Merge remote-tracking branch
    // ------------------------------------------------------------

    if options.rebase {
        drop(lock);
        return rebase::run_rebase(
            repo_path,
            &RebaseOptions {
                upstream: Some(remote_branch),
                onto: None,
                continue_rebase: false,
                skip: false,
                abort: false,
                dry_run: false,
                json: false,
            },
        );
    }

    if options.ff_only {
        let local_branch_path = crate::path_check::safe_join(repo_path, branch_ref)?;
        if local_branch_path.exists() {
            let current_hash = fs::read_to_string(&local_branch_path)?.trim().to_string();
            if !current_hash.is_empty()
                && current_hash != remote_hash
                && !merge::is_ancestor(repo_path, &current_hash, &remote_hash)?
            {
                anyhow::bail!(
                    "Not possible to fast-forward; branches have diverged. Use `rusty pull` or `rusty pull --rebase`."
                );
            }
        }
    }

    merge::merge_locked(
        repo_path,
        &remote_branch,
        options.allow_missing_graph,
        &lock,
    )?;

    Ok(())
}
