use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;

use crate::commit::get_commit;
use crate::index::Index;
use crate::path_check::{safe_join, validate_worktree_path};
use crate::state::revision::resolve_revision;
use crate::state::transaction::Transaction;
use crate::tree::load_tree_files;

pub fn checkout(repo_path: &Path, branch: &str) -> Result<()> {
    checkout_target(repo_path, branch, false)
}

pub fn checkout_target(repo_path: &Path, target: &str, detach: bool) -> Result<()> {
    let _lock = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let old_head = crate::repository::get_head_commit(repo_path)?;

    if !detach {
        let local_ref = format!("refs/heads/{target}");
        if crate::state::refs::validate_branch_ref(&local_ref).is_ok() {
            let local_branch_path = safe_join(repo_path, &local_ref)?;
            if local_branch_path.try_exists()? {
                let commit_hash = fs::read_to_string(&local_branch_path)?.trim().to_string();
                if commit_hash.is_empty() {
                    bail!("Branch '{}' has no commits", target);
                }
                return switch_to_commit(
                    repo_path,
                    old_head.as_deref(),
                    &commit_hash,
                    Some(&local_ref),
                    false,
                    None,
                    target,
                );
            }

            // Check origin/<target> or a unique remote/<target> tracking branch.
            let origin_ref = safe_join(repo_path, &format!("refs/remotes/origin/{target}"))?;
            if origin_ref.try_exists()? {
                let commit_hash = fs::read_to_string(&origin_ref)?.trim().to_string();
                if commit_hash.is_empty() {
                    bail!("Branch '{}' has no commits", target);
                }
                return switch_to_commit(
                    repo_path,
                    old_head.as_deref(),
                    &commit_hash,
                    Some(&local_ref),
                    true,
                    Some("origin"),
                    target,
                );
            }

            let remotes_root = safe_join(repo_path, "refs/remotes")?;
            let mut matches = Vec::new();
            if remotes_root.is_dir() {
                for entry in fs::read_dir(&remotes_root)? {
                    let entry = entry?;
                    if !entry.file_type()?.is_dir() {
                        continue;
                    }
                    let remote_name = entry.file_name().to_string_lossy().into_owned();
                    let candidate =
                        safe_join(repo_path, &format!("refs/remotes/{remote_name}/{target}"))?;
                    if candidate.try_exists()? {
                        matches.push((remote_name, candidate));
                    }
                }
            }
            match matches.len() {
                0 => {}
                1 => {
                    let (remote_name, path) = matches.into_iter().next().unwrap();
                    let commit_hash = fs::read_to_string(&path)?.trim().to_string();
                    if commit_hash.is_empty() {
                        bail!("Branch '{}' has no commits", target);
                    }
                    return switch_to_commit(
                        repo_path,
                        old_head.as_deref(),
                        &commit_hash,
                        Some(&local_ref),
                        true,
                        Some(&remote_name),
                        target,
                    );
                }
                _ => {
                    let names: Vec<_> = matches.into_iter().map(|(n, _)| n).collect();
                    bail!(
                        "Branch '{}' exists on multiple remotes ({}); check out explicitly or configure upstream",
                        target,
                        names.join(", ")
                    );
                }
            }
        }
    }

    // Detached HEAD fallback: resolve commit hash, tag, HEAD~N, or remote ref.
    let commit_hash = resolve_revision(repo_path, target)
        .with_context(|| format!("Branch or revision '{}' not found", target))?
        .commit_id;
    switch_to_commit(
        repo_path,
        old_head.as_deref(),
        &commit_hash,
        None,
        false,
        None,
        target,
    )
}

pub fn checkout_create(
    repo_path: &Path,
    new_branch: &str,
    start_point: Option<&str>,
) -> Result<()> {
    let _lock = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let local_ref = format!("refs/heads/{new_branch}");
    crate::state::refs::validate_branch_ref(&local_ref)?;
    let local_branch_path = safe_join(repo_path, &local_ref)?;
    if local_branch_path.try_exists()? {
        bail!("Branch '{}' already exists", new_branch);
    }

    let old_head = crate::repository::get_head_commit(repo_path)?;
    let target_hash = match start_point {
        Some(rev) => resolve_revision(repo_path, rev)?.commit_id,
        None => old_head
            .clone()
            .context("Cannot create branch: no commits yet")?,
    };

    switch_to_commit(
        repo_path,
        old_head.as_deref(),
        &target_hash,
        Some(&local_ref),
        true,
        None,
        new_branch,
    )
}

pub fn checkout_paths(repo_path: &Path, paths: &[String]) -> Result<()> {
    let _lock = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;
    let index = Index::load(repo_path)?;

    let mut targets = Vec::new();
    for raw in paths {
        let rel = crate::ignore::repo_relative(&repo_root, raw)?;
        validate_worktree_path(&rel)?;
        let Some(entry) = index.entries.get(&rel) else {
            bail!("pathspec '{}' did not match any tracked file in index", raw);
        };
        crate::state::worktree::check_destinations(repo_path, std::iter::once(&rel))?;
        targets.push((rel, entry.blob_hash.clone()));
    }

    let mut tx = Transaction::new(repo_path, "checkout paths");
    for (rel, hash) in &targets {
        tx.file(rel, Some(hash));
    }
    tx.commit()?;

    for (rel, _) in targets {
        println!("Restored '{}'", rel);
    }
    Ok(())
}

fn switch_to_commit(
    repo_path: &Path,
    old_head: Option<&str>,
    commit_hash: &str,
    local_ref: Option<&str>,
    create_local_ref: bool,
    tracking_remote: Option<&str>,
    label: &str,
) -> Result<()> {
    let commit = get_commit(repo_path, commit_hash)?;
    let files = load_tree_files(repo_path, &commit.tree)?;

    let head_files = match old_head {
        Some(hash) => load_tree_files(repo_path, &get_commit(repo_path, hash)?.tree)?,
        None => Default::default(),
    };
    crate::state::worktree::ensure_clean_working_tree(repo_path, &head_files, &files)?;

    let mut tx = Transaction::new(repo_path, "checkout");
    tx.tree(&files)?;
    match local_ref {
        Some(ref_name) => {
            if create_local_ref {
                tx.metadata(ref_name, commit_hash);
            }
            tx.metadata("HEAD", format!("ref: {ref_name}\n"));
        }
        None => {
            tx.metadata("HEAD", format!("{commit_hash}\n"));
        }
    }
    tx.commit()?;

    if let Some(remote_name) = tracking_remote {
        if remote_name != "origin" {
            let _ = crate::remote::set_branch_upstream(repo_path, label, remote_name);
        }
        println!(
            "Created local branch '{}' from '{}/{}'",
            label, remote_name, label
        );
    } else if create_local_ref && local_ref.is_some() {
        println!("Switched to a new branch '{}'", label);
    }

    // The working tree, index, and HEAD are already correct. A graph failure
    // only warns by default; `kg.required` turns it into an error after the
    // checkout has completed.
    let config = crate::codegraph::requested_config(repo_path);
    crate::codegraph::on_checkout(repo_path, old_head, commit_hash, &config)?;

    if local_ref.is_some() {
        if !create_local_ref || tracking_remote.is_some() {
            println!("Switched to branch '{}'", label);
        }
    } else {
        println!(
            "HEAD is now at {} ({})",
            &commit_hash[..8.min(commit_hash.len())],
            label
        );
    }

    Ok(())
}
