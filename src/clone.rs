use anyhow::{Context, Result, bail};
use std::env;
use std::fs;
use std::path::PathBuf;

use crate::branch;
use crate::checkout;
use crate::fetch;
use crate::path_check::validate_component;
use crate::remote;
use crate::repository;

struct CleanupDir {
    path: Option<PathBuf>,
}

impl CleanupDir {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for CleanupDir {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[allow(dead_code)]
pub fn clone(url: &str, directory: Option<String>) -> Result<()> {
    clone_with_options(url, directory, None, false)
}

pub fn clone_with_options(
    url: &str,
    directory: Option<String>,
    branch_opt: Option<String>,
    no_checkout: bool,
) -> Result<()> {
    if no_checkout && branch_opt.is_some() {
        bail!("Cannot combine --branch with --no-checkout");
    }

    // 1. Determine and validate target directory name without mutating process cwd.
    let target_dir_name = match directory {
        Some(dir) => {
            if dir.trim().is_empty() {
                bail!("destination path cannot be empty");
            }
            dir
        }
        None => {
            let parsed_url = url.trim().trim_end_matches('/');
            let last_part = parsed_url
                .rsplit('/')
                .find(|segment| !segment.is_empty())
                .unwrap_or("rusty-repo");
            validate_component(last_part).with_context(|| {
                format!("unsafe destination directory derived from URL: '{last_part}'")
            })?;
            last_part.to_string()
        }
    };

    let target_path = {
        let p = PathBuf::from(&target_dir_name);
        if p.is_absolute() {
            p
        } else {
            env::current_dir()?.join(p)
        }
    };

    if target_path.exists() {
        bail!("destination path '{}' already exists", target_dir_name);
    }

    // 2. Create the target directory and clean it up automatically if cloning fails.
    fs::create_dir_all(&target_path)
        .with_context(|| format!("Failed to create directory '{}'", target_dir_name))?;
    let mut cleanup = CleanupDir::new(target_path.clone());
    let canonical_target = target_path
        .canonicalize()
        .with_context(|| format!("Failed to resolve directory '{}'", target_dir_name))?;

    println!("Cloning into '{}'...", target_dir_name);

    // 3. Initialize an empty rusty repository. Use `init_at` so cloning does
    // not create a starter `.rustyignore` that could collide with one from the
    // remote tree during checkout.
    let repo_path = repository::init_at(&canonical_target)?;

    // 4. Add the 'origin' remote and fetch all data.
    remote::add_remote(&repo_path, "origin", url)?;
    fetch::fetch(&repo_path)?;

    if no_checkout {
        cleanup.disarm();
        return Ok(());
    }

    // 5. Checkout the requested or default branch (including nested branch names).
    let remote_refs_dir = repo_path.join("refs").join("remotes").join("origin");
    let mut remote_branches = Vec::new();
    if remote_refs_dir.exists() {
        branch::collect_branch_files(&remote_refs_dir, &remote_refs_dir, &mut remote_branches)?;
        remote_branches.sort();
    }

    let selected_branch = match branch_opt {
        Some(requested) => {
            crate::state::refs::validate_branch_ref(&format!("refs/heads/{requested}"))?;
            if !remote_branches.iter().any(|b| b == &requested) {
                bail!("Remote branch '{}' not found on origin", requested);
            }
            Some(requested)
        }
        None => {
            if remote_branches.iter().any(|b| b == "main") {
                Some("main".to_string())
            } else if remote_branches.iter().any(|b| b == "master") {
                Some("master".to_string())
            } else {
                remote_branches.into_iter().next()
            }
        }
    };

    if let Some(branch_name) = selected_branch {
        checkout::checkout(&repo_path, &branch_name)?;
    } else {
        println!("Warning: No branches found on remote to checkout.");
    }

    cleanup.disarm();
    Ok(())
}
