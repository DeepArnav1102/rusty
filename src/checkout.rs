use anyhow::{Context, Result, ensure};
use std::path::Path;

use crate::branch::new_ref;
use crate::path_check::safe_join;
use crate::repository::{check_ref_name, get_head_commit, resolve, snapshot, write_lock};
use crate::state::{revision::resolve_revision, transaction::Transaction, worktree};

pub(crate) enum Target<'a> {
    Orphan(&'a str),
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
    upstream: Option<String>,
    commit: String,
    local_ref: Option<String>,
    create_ref: bool,
}

fn destination(p: &Path, target: Target<'_>) -> Result<Destination> {
    match target {
        Target::Orphan(_) => unreachable!("unborn branches have no destination commit"),
        Target::Create(name, start) => Ok(Destination {
            upstream: None,
            local_ref: Some(new_ref(p, name)?),
            commit: resolve(p, start)?,
            create_ref: true,
        }),
        Target::Detach(rev) => Ok(Destination {
            upstream: None,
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
                        upstream: None,
                        commit: resolve(p, if branch_only { &local } else { name })?,
                        local_ref: Some(local),
                        create_ref: false,
                    });
                }
                check_ref_name(name)?;
                let mut found = None;
                let root = safe_join(p, "refs/remotes")?;
                if root.try_exists()? {
                    for entry in std::fs::read_dir(root)? {
                        let entry = entry?;
                        if !entry.file_type()?.is_dir() {
                            continue;
                        }
                        let server = entry
                            .file_name()
                            .into_string()
                            .map_err(|_| anyhow::anyhow!("Invalid remote name"))?;
                        crate::remote::validate_name(&server)?;
                        let remote = format!("refs/remotes/{server}/{name}");
                        if safe_join(p, &remote)?.is_file() {
                            ensure!(
                                found.is_none(),
                                "Ambiguous branch '{name}' on multiple remotes"
                            );
                            found = Some(remote);
                        }
                    }
                }
                if let Some(remote) = found {
                    // Implicit tracking is specific to checkout and takes
                    // precedence over resolving a tag of the same short name.
                    if !branch_only {
                        crate::state::revision::warn_ambiguous(
                            p,
                            name,
                            &remote,
                            &[format!("refs/tags/{name}")],
                        );
                    }
                    return Ok(Destination {
                        local_ref: Some(new_ref(p, name)?),
                        commit: resolve(p, &remote)?,
                        upstream: Some(remote),
                        create_ref: true,
                    });
                }
                ensure!(
                    !branch_only,
                    "Branch '{name}' does not exist locally or on any remote"
                );
            }
            let rev = resolve_revision(p, name)?;
            ensure!(
                !branch_only || rev.ref_name.is_some(),
                "Expected a local branch, got '{name}'"
            );
            Ok(Destination {
                upstream: None,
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
    let current = crate::state::Repository::from_path(p)?.current_symbolic_ref()?;
    let mut nav = crate::branch::Navigation::load(p)?;
    let mut tx = Transaction::new(p, command);
    if let Target::Orphan(name) = target {
        let branch = new_ref(p, name)?;
        ensure!(current.as_ref() != Some(&branch), "Already on this branch");
        let from = old
            .as_deref()
            .map(|id| snapshot(p, id))
            .transpose()?
            .unwrap_or_default();
        let empty = Default::default();
        worktree::ensure_clean_working_tree(p, &from, &empty, command)?;
        for (path, entry) in from {
            tx.expect_file(&path, Some(entry));
        }
        tx.tree(&empty)?;
        if old.is_some() && current.is_some() {
            nav.previous = current;
            nav.save(&mut tx)?;
        }
        tx.metadata("HEAD", format!("ref: {branch}\n"));
        tx.commit()?;
        println!("Switched to orphan branch '{name}'");
        return Ok(());
    }
    let target = match target {
        Target::Branch("-") | Target::BranchOrRevision("-") => {
            Target::Branch(nav.previous.as_deref().context("No previous branch")?)
        }
        other => other,
    };
    let dest = destination(p, target)?;
    if let (Some(local), Some(remote)) = (&dest.local_ref, &dest.upstream) {
        nav.track(local, remote);
        nav.save(&mut tx)?;
    }
    if current != dest.local_ref && current.is_some() && old.is_some() {
        nav.previous = current;
        nav.save(&mut tx)?;
    }
    let metadata_only = old.as_ref() == Some(&dest.commit);
    let to = snapshot(p, &dest.commit)?;
    if !metadata_only {
        let from = old
            .as_deref()
            .map(|id| snapshot(p, id))
            .transpose()?
            .unwrap_or_default();
        transition(p, &from, &to, &mut tx, command)?;
    } else {
        verify_snapshot(p, &to)?;
        crate::index::Index::load(p)?;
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
        if let Some(remote) = dest.upstream {
            println!(
                "Created local branch '{branch}' from '{}'",
                crate::branch::short_upstream(&remote)
            );
        }
        println!("Switched to branch '{branch}'");
    } else {
        println!("HEAD is detached at {}", dest.commit);
    }
    Ok(())
}

// Carrying local changes must not hide damaged destination objects.
fn verify_snapshot(p: &Path, to: &crate::repository::Files) -> Result<()> {
    let mut verified = std::collections::HashSet::new();
    for entry in to.values() {
        if verified.insert(&entry.blob_hash) {
            crate::objects::verify(p, "blobs", &entry.blob_hash)?;
        }
    }
    Ok(())
}

/// Carry both local versions across paths the branch change does not touch.
/// Every path being replaced must still match the original HEAD and index.
pub(crate) fn transition(
    p: &Path,
    from: &crate::repository::Files,
    to: &crate::repository::Files,
    tx: &mut Transaction<'_>,
    command: &str,
) -> Result<()> {
    verify_snapshot(p, to)?;
    let root = p.parent().context("Invalid repository root")?;
    let mut index = crate::index::Index::load(p)?;
    let changed: std::collections::BTreeSet<_> = from
        .keys()
        .chain(to.keys())
        .filter(|k| from.get(*k) != to.get(*k))
        .collect();
    for path in &changed {
        ensure!(
            index.entries.get(*path) == from.get(*path),
            "Cannot {command}: staged changes in '{path}' would be lost"
        );
    }
    for path in changed {
        let before = from.get(path);
        let after = to.get(path);
        let file = safe_join(root, path)?;
        if before.is_none() {
            for (end, _) in path.match_indices('/') {
                let parent = &path[..end];
                if worktree::file_type(&root.join(parent))?.is_some_and(|t| t.is_file()) {
                    ensure!(
                        from.contains_key(parent) && !to.contains_key(parent),
                        "Cannot {command}: untracked file '{parent}' blocks '{path}'"
                    );
                }
            }
            if let Some(kind) = worktree::file_type(&file)? {
                let prefix = format!("{path}/");
                ensure!(
                    kind.is_dir()
                        && from
                            .range(prefix.clone()..)
                            .next()
                            .is_some_and(|(k, _)| k.starts_with(&prefix)),
                    "Cannot {command}: untracked path '{path}' would be overwritten"
                );
            }
        }
        tx.expect_file(path, before.cloned());
        tx.file(path, after);
        if let Some(entry) = after {
            index.entries.insert(path.clone(), entry.clone());
        } else {
            index.remove(path);
        }
    }
    tx.index(&index)
}
