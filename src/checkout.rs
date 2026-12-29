use anyhow::{Context, Result, ensure};
use std::path::Path;

use crate::branch::new_ref;
use crate::path_check::safe_join;
use crate::repository::{check_ref_name, get_head_commit, resolve, snapshot, write_lock};
use crate::state::{revision::resolve_revision, transaction::Transaction, worktree};

pub(crate) enum Target<'a> {
    Branch(&'a str),
    BranchOrRevision(&'a str),
    Create(&'a str, &'a str),
    Detach(&'a str),
}

pub fn run(p: &Path, create: Option<&str>, detach: bool, target: Option<&str>) -> Result<()> {
    let request = if let Some(name) = create {
        Target::Create(name, target.unwrap_or("HEAD"))
    } else if detach {
        Target::Detach(target.unwrap_or("HEAD"))
    } else {
        Target::BranchOrRevision(target.context("Expected a branch or revision")?)
    };
    change_head(p, "checkout", request)
}

/// Clone and the branch picker require a branch, not a detached revision.
pub fn checkout(p: &Path, branch: &str) -> Result<()> {
    change_head(p, "checkout", Target::Branch(branch))
}

struct Destination {
    commit: String,
    local_ref: Option<String>,
    create_ref: bool,
}

fn destination(p: &Path, target: Target<'_>) -> Result<Destination> {
    match target {
        Target::Create(name, start) => Ok(Destination {
            local_ref: Some(new_ref(p, name)?),
            commit: resolve(p, start)?,
            create_ref: true,
        }),
        Target::Detach(rev) => Ok(Destination {
            commit: resolve(p, rev)?,
            local_ref: None,
            create_ref: false,
        }),
        Target::Branch(name) | Target::BranchOrRevision(name) => {
            let branch_only = matches!(target, Target::Branch(_));
            let revision_syntax = name.starts_with("refs/")
                || (!branch_only
                    && (name.eq_ignore_ascii_case("HEAD")
                        || name.contains("@{")
                        || name.contains(['~', '^'])));
            if !revision_syntax {
                let local = format!("refs/heads/{name}");
                crate::state::refs::validate_branch_ref(&local)?;
                if safe_join(p, &local)?.is_file() {
                    return Ok(Destination {
                        commit: resolve(p, &local)?,
                        local_ref: Some(local),
                        create_ref: false,
                    });
                }
                // Preserve implicit tracking of a short branch name on origin.
                check_ref_name(name)?;
                let remote = format!("refs/remotes/origin/{name}");
                if safe_join(p, &remote)?.is_file() {
                    return Ok(Destination {
                        local_ref: Some(new_ref(p, name)?),
                        commit: resolve(p, &remote)?,
                        create_ref: true,
                    });
                }
                ensure!(
                    !branch_only,
                    "Branch '{name}' does not exist locally or on origin"
                );
            }
            let rev = resolve_revision(p, name)?;
            ensure!(
                !branch_only || rev.ref_name.is_some(),
                "Expected a local branch, got '{name}'"
            );
            Ok(Destination {
                commit: rev.commit_id,
                local_ref: rev.ref_name,
                create_ref: false,
            })
        }
    }
}

pub(crate) fn change_head(p: &Path, command: &'static str, target: Target<'_>) -> Result<()> {
    let _lock = write_lock(p)?;
    let old = get_head_commit(p)?;
    let creating = matches!(target, Target::Create(..));
    let dest = destination(p, target)?;
    let mut tx = Transaction::new(p, command);

    // Creating a branch at the current commit is a metadata-only operation:
    // preserve both versions of a file with staged and unstaged edits.
    let metadata_only = creating && old.as_ref() == Some(&dest.commit);
    if !metadata_only {
        let from = old
            .as_deref()
            .map(|id| snapshot(p, id))
            .transpose()?
            .unwrap_or_default();
        let to = snapshot(p, &dest.commit)?;
        worktree::ensure_clean_working_tree(p, &from, &to)?;
        for path in to.keys().filter(|path| !from.contains_key(*path)) {
            tx.expect_file(path, None);
        }
        for (path, entry) in from {
            tx.expect_file(&path, Some(entry));
        }
        tx.tree(&to)?;
    }
    if let Some(name) = &dest.local_ref {
        if dest.create_ref {
            tx.metadata(name, &dest.commit);
        }
        tx.metadata("HEAD", format!("ref: {name}\n"));
    } else {
        tx.metadata("HEAD", format!("{}\n", dest.commit));
    }
    tx.commit()?;

    if !metadata_only {
        let config = crate::codegraph::requested_config(p);
        crate::codegraph::on_checkout(p, old.as_deref(), &dest.commit, &config)?;
    }
    if let Some(name) = dest.local_ref {
        let branch = name
            .strip_prefix("refs/heads/")
            .context("Expected a local branch")?;
        if dest.create_ref && !creating {
            println!("Created local branch '{branch}' from 'origin/{branch}'");
        }
        println!("Switched to branch '{branch}'");
    } else {
        println!("HEAD is detached at {}", dest.commit);
    }
    Ok(())
}
