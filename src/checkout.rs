use anyhow::Result;
use std::fs;
use std::path::Path;

use crate::commit::get_commit;
use crate::index::Index;
use crate::merge;
use crate::path_check::safe_join;
use crate::state::index::write_bytes_atomic;
use crate::tree::load_tree_files;

pub fn checkout(repo_path: &Path, branch: &str) -> Result<()> {
    let _lock = crate::state::lock::RepoLock::acquire(repo_path)?;
    if crate::rebase::is_rebase_in_progress(repo_path) {
        anyhow::bail!("Rebase in progress. Finish or abort it before checkout.");
    }
    // ── Block checkout during active merge ─────────────────────────────
    if merge::is_merge_in_progress(repo_path) {
        anyhow::bail!(
            "Merge in progress. Commit the merge or abort it first \
             (rusty merge --abort)."
        );
    }

    // Unborn HEAD has an empty tree. Any entries in its index are staged.
    let old_head = crate::repository::get_head_commit(repo_path)?;

    let local_branch_path = safe_join(repo_path, &format!("refs/heads/{branch}"))?;
    let tracking = !local_branch_path.try_exists()?;
    let branch_path = if tracking {
        let remote = safe_join(repo_path, &format!("refs/remotes/origin/{branch}"))?;
        if !remote.try_exists()? {
            anyhow::bail!("Branch '{}' does not exist locally or on origin", branch);
        }
        remote
    } else {
        local_branch_path.clone()
    };

    let commit_hash = fs::read_to_string(&branch_path)?.trim().to_string();

    if commit_hash.is_empty() {
        anyhow::bail!("Branch '{}' has no commits", branch);
    }

    let commit = get_commit(repo_path, &commit_hash)?;

    let files = load_tree_files(repo_path, &commit.tree)?;

    let head_files = match &old_head {
        Some(hash) => load_tree_files(repo_path, &get_commit(repo_path, hash)?.tree)?,
        None => Default::default(),
    };
    crate::state::worktree::ensure_clean_working_tree(repo_path, &head_files, &files)?;
    crate::state::worktree::restore_working_tree(repo_path, &files)?;

    let mut index = Index::new();

    for (path, hash) in &files {
        index.add(path.clone(), hash.clone());
    }

    index.save(repo_path)?;

    if tracking {
        write_bytes_atomic(&local_branch_path, commit_hash.as_bytes())?;
        println!("Created local branch '{}' from 'origin/{}'", branch, branch);
    }
    write_bytes_atomic(
        &repo_path.join("HEAD"),
        format!("ref: refs/heads/{}\n", branch).as_bytes(),
    )?;

    // The working tree, index, and HEAD are already correct. A graph failure
    // only warns by default; `kg.required` turns it into an error after the
    // checkout has completed.
    let config = crate::codegraph::requested_config(repo_path);
    crate::codegraph::on_checkout(repo_path, old_head.as_deref(), &commit_hash, &config)?;

    println!("Switched to branch '{}'", branch);

    Ok(())
}
