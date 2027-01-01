use crate::path_check::safe_join;
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::{Path, PathBuf};

use crate::{
    codegraph, commit,
    state::{self, Repository, lock, revision::resolve_revision},
    tree,
};

pub(crate) type Files = std::collections::BTreeMap<String, crate::index::IndexEntry>;

pub(crate) fn resolve(p: &Path, rev: &str) -> Result<String> {
    Ok(resolve_revision(p, rev)?.commit_id)
}

pub(crate) fn snapshot(p: &Path, id: &str) -> Result<Files> {
    tree::load_tree_entries(p, &commit::get_commit(p, id)?.tree)
}

pub(crate) fn write_lock(p: &Path) -> Result<lock::RepoLock> {
    lock::begin(p, lock::Mutation::Normal)
}

use crate::state::index::write_bytes_atomic;

pub const FORMAT: &[u8] = b"rusty-v1\n";

pub(crate) fn bare_layout(dir: &Path) -> bool {
    dir.join("rusty-bare").is_file()
        && dir.join("format").is_file()
        && dir.join("objects").is_dir()
        && dir.join("refs").is_dir()
}

// A stopped atomic write can leave its temporary sibling behind. Never
// consume or remove these bytes: retry with a fresh atomic write.
fn init_temporary(rel: &str) -> bool {
    let Some((name, suffix)) = rel.split_once(".rusty-tmp-") else {
        return false;
    };
    matches!(
        name,
        ".HEAD" | ".index" | ".config" | ".format" | ".rusty-bare" | "info/.exclude"
    ) && suffix
        .split_once('-')
        .is_some_and(|(pid, n)| pid.parse::<u32>().is_ok() && n.parse::<u64>().is_ok())
}

pub fn init() -> Result<()> {
    initialize(Path::new("."), "main", false)
}

pub fn initialize(directory: &Path, branch: &str, bare: bool) -> Result<()> {
    check_ref_name(branch)?;
    ensure!(!branch.starts_with("refs/"), "Invalid branch name");
    fs::create_dir_all(directory)?;
    let current_dir = directory.canonicalize()?;
    if bare {
        layout(&current_dir, &current_dir, branch, true)?;
        println!(
            "Initialized bare Rusty repository in {}",
            current_dir.display()
        );
        return Ok(());
    }
    ensure!(!bare_layout(&current_dir), "Already a bare repository");
    layout(&current_dir, &current_dir.join(".rusty"), branch, false)?;

    // Starter rules for directories Rusty should never stage itself. Do not
    // overwrite a file the user created before running `init`.
    let ignore_path = current_dir.join(".rustyignore");
    match fs::File::create_new(&ignore_path) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(
                b"# Repository metadata and local tool stores.\n.rusty/\n.git/\n.kg/\n",
            )?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }

    println!(
        "Initialized empty Rusty repository in {}",
        directory.join(".rusty").display()
    );

    Ok(())
}

/// Create the `.rusty` layout under `repo_root` and return the `.rusty` path.
///
/// Kept separate from [`init`] so clone, hooks, and tests can initialize an
/// explicit directory without the starter `.rustyignore` or init message.
pub fn init_at(repo_root: &Path) -> Result<PathBuf> {
    let rusty_dir = repo_root.join(".rusty");
    layout(repo_root, &rusty_dir, "main", false)?;
    Ok(rusty_dir)
}

fn layout(repo_root: &Path, rusty_dir: &Path, branch: &str, bare: bool) -> Result<()> {
    ensure!(
        !rusty_dir.is_symlink(),
        "Repository metadata cannot be a symlink"
    );
    fs::create_dir_all(rusty_dir)?;
    let _guard = lock::RepoLock::acquire(rusty_dir)?;
    ensure!(
        !rusty_dir.join("HEAD").try_exists()?,
        "Repository already initialized"
    );
    let dirs = [
        "objects",
        "objects/blobs",
        "objects/trees",
        "objects/commits",
        "refs",
        "refs/heads",
        "refs/remotes",
        "info",
    ];
    let mut files = vec![
        (
            "info/exclude",
            b"# Local ignore rules. Not shared with remotes.\n".as_slice(),
        ),
        ("index", b""),
        ("config", b"{\n    \"remotes\": {}\n}\n"),
        ("format", FORMAT),
    ];
    if bare {
        files.push(("rusty-bare", FORMAT));
    }
    // Only resume the exact, data-free prefix of a previous initialization.
    for item in walkdir::WalkDir::new(rusty_dir).min_depth(1) {
        let item = item?;
        let rel = item
            .path()
            .strip_prefix(rusty_dir)?
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        let known = if item.file_type().is_dir() {
            dirs.contains(&rel.as_str())
        } else if item.file_type().is_file() {
            rel == "lock"
                || init_temporary(&rel)
                || files.iter().any(|(name, data)| {
                    *name == rel && fs::read(item.path()).is_ok_and(|v| v == *data)
                })
        } else {
            false
        };
        ensure!(known, "Refusing to overwrite partial repository: {rel}");
    }
    for dir in dirs {
        fs::create_dir_all(safe_join(rusty_dir, dir)?)?;
    }
    for (name, data) in files {
        let path = safe_join(rusty_dir, name)?;
        if !path.try_exists()? {
            write_bytes_atomic(&path, data)?;
        }
    }
    write_bytes_atomic(
        &safe_join(rusty_dir, "HEAD")?,
        format!("ref: refs/heads/{branch}\n").as_bytes(),
    )?;
    if bare {
        return Ok(());
    }

    // The VCS layout is complete before the graph is touched, so a graph
    // failure (warn by default, error when `kg.required`) never leaves a
    // partial repository.
    let config = codegraph::requested_config(rusty_dir);
    codegraph::on_init(repo_root, &config)?;

    Ok(())
}

pub fn get_head_commit(repo_path: &Path) -> Result<Option<String>> {
    let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
    if !head_path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&head_path)?;
    let content = content.trim();
    if let Some(branch_ref) = content.strip_prefix("ref: ") {
        let branch_ref = branch_ref.trim();
        crate::state::refs::validate_branch_ref(branch_ref)?;
        let branch_path = crate::path_check::safe_join(repo_path, branch_ref)?;
        if branch_path.exists() {
            let hash = fs::read_to_string(&branch_path)?;
            let hash = hash.trim();
            if !hash.is_empty() {
                crate::path_check::validate_object_hash(hash)?;
                return Ok(Some(hash.to_string()));
            }
        }
        Ok(None)
    } else if !content.is_empty() {
        // Detached HEAD
        crate::path_check::validate_object_hash(content)?;
        Ok(Some(content.to_string()))
    } else {
        Ok(None)
    }
}

pub(crate) fn check_ref_name(name: &str) -> Result<()> {
    state::refs::validate_branch_ref(&format!("refs/heads/{name}"))?;
    ensure!(
        name != "@"
            && !name.contains("..")
            && !name.contains("@{")
            && !name.contains([' ', '~', '^', '?', '*', '['])
            && !name.ends_with('.')
            && !name
                .split('/')
                .any(|s| s.starts_with('.') || s.ends_with(".lock")),
        "Invalid ref: {name}"
    );
    ensure!(!name.starts_with('-'), "Invalid branch name");
    Ok(())
}

pub(crate) fn current_branch_ref(p: &Path) -> Result<String> {
    state::Repository::from_path(p)?
        .current_symbolic_ref()?
        .context("HEAD is detached")
}

pub(crate) fn relative_path(repo: &Repository, raw: &str) -> Result<String> {
    use std::path::Component;

    let cwd = std::env::current_dir()?;
    // Windows canonical roots use verbatim prefixes and may expand short
    // names. Resolve the working directory before comparing it to the root.
    // Keep the input separate: joining onto a verbatim path folds `..`
    // before the directory and symlink checks below can inspect it.
    #[cfg(windows)]
    let cwd = cwd.canonicalize()?;
    let input = Path::new(raw);
    let (base, tail) = if input.is_absolute() {
        (input, Path::new(""))
    } else {
        (cwd.as_path(), input)
    };
    let relative = base
        .strip_prefix(&repo.root)
        .with_context(|| format!("path is outside the repository: {raw}"))?;
    let mut parts = Vec::new();
    for component in relative.components().chain(tail.components()) {
        match component {
            Component::Normal(s) => parts.push(s.to_str().context("Non UTF-8 path")?),
            Component::CurDir => {}
            Component::ParentDir => {
                // Never normalize a missing directory or symlink followed by
                // `..` into a wider selection (especially the whole index).
                ensure!(!parts.is_empty(), "path is outside the repository: {raw}");
                ensure!(
                    safe_join(&repo.root, &parts.join("/"))?.is_dir(),
                    "Not a directory: {raw}"
                );
                parts.pop();
            }
            _ => anyhow::bail!("path is outside the repository: {raw}"),
        }
    }
    let rel = parts.join("/");
    if !rel.is_empty() {
        safe_join(&repo.root, &rel)?;
    }
    Ok(rel)
}
