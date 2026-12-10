use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

use crate::codegraph;

pub fn init() -> Result<()> {
    let current_dir = std::env::current_dir()?;
    init_at(&current_dir)?;

    // Starter rules for directories Rusty should never stage itself. Do not
    // overwrite a file the user created before running `init`.
    let ignore_path = current_dir.join(".rustyignore");
    if !ignore_path.exists() {
        fs::write(
            &ignore_path,
            "# Repository metadata and local tool stores.\n.rusty/\n.git/\n.kg/\n",
        )?;
    }

    println!(
        "Initialized empty Rusty repository in {}",
        PathBuf::from(".rusty").display()
    );

    Ok(())
}

/// Create the `.rusty` layout under `repo_root` and return the `.rusty` path.
///
/// Kept separate from [`init`] so clone, hooks, and tests can initialize an
/// explicit directory without the starter `.rustyignore` or init message.
pub fn init_at(repo_root: &Path) -> Result<PathBuf> {
    let rusty_dir = repo_root.join(".rusty");

    if rusty_dir.exists() {
        anyhow::bail!("Repository already initialized");
    }

    fs::create_dir(&rusty_dir)?;

    fs::create_dir(rusty_dir.join("objects"))?;
    fs::create_dir(rusty_dir.join("objects").join("blobs"))?;
    fs::create_dir(rusty_dir.join("objects").join("trees"))?;
    fs::create_dir(rusty_dir.join("objects").join("commits"))?;

    fs::create_dir(rusty_dir.join("refs"))?;
    fs::create_dir(rusty_dir.join("refs").join("heads"))?;
    fs::create_dir(rusty_dir.join("refs").join("remotes"))?;

    // Repository-local ignore rules, equivalent to `.git/info/exclude`.
    fs::create_dir(rusty_dir.join("info"))?;
    fs::write(
        rusty_dir.join("info").join("exclude"),
        "# Local ignore rules. Not shared with remotes.\n",
    )?;

    fs::write(rusty_dir.join("HEAD"), "ref: refs/heads/main\n")?;

    fs::write(rusty_dir.join("index"), "")?;

    fs::write(rusty_dir.join("config"), "{\n    \"remotes\": {}\n}\n")?;

    // The VCS layout is complete before the graph is touched, so a graph
    // failure (warn by default, error when `kg.required`) never leaves a
    // partial repository.
    let config = codegraph::requested_config(&rusty_dir);
    codegraph::on_init(repo_root, &config)?;

    Ok(rusty_dir)
}

pub fn get_head_commit(repo_path: &Path) -> Result<Option<String>> {
    let head_path = repo_path.join("HEAD");
    if !head_path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&head_path)?;
    let content = content.trim();
    if let Some(branch_ref) = content.strip_prefix("ref: ") {
        let branch_ref = branch_ref.trim();
        let branch_path = repo_path.join(branch_ref);
        if branch_path.exists() {
            let hash = fs::read_to_string(&branch_path)?;
            let hash = hash.trim();
            if !hash.is_empty() {
                return Ok(Some(hash.to_string()));
            }
        }
        Ok(None)
    } else if !content.is_empty() {
        // Detached HEAD
        Ok(Some(content.to_string()))
    } else {
        Ok(None)
    }
}
