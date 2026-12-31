use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use crate::{auth, branch, checkout, fetch, remote, repository, state::transaction::Transaction};

#[derive(clap::Args, Debug)]
pub struct Options {
    /// Repository URL, including the owner and repository name on RustyGoo
    url: String,
    /// New directory to create (defaults to the final URL component)
    directory: Option<PathBuf>,
    /// Select the initial local branch, including nested names
    #[arg(short, long)]
    branch: Option<String>,
    /// Download only the selected branch and at most N generations of commits
    #[arg(long, value_name = "N")]
    depth: Option<NonZeroUsize>,
    /// Set HEAD and tracking refs but leave the index and working tree empty
    #[arg(short = 'n', long)]
    no_checkout: bool,
    /// Print transfer progress to stderr
    #[arg(long)]
    progress: bool,
}

pub fn run(options: Options) -> Result<()> {
    let url = auth::authenticated_url(&options.url)?;
    let target = match &options.directory {
        Some(path) => path.clone(),
        None => {
            let name = url
                .path()
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            crate::path_check::validate_component(name)
                .context("Specify a destination directory for this URL")?;
            PathBuf::from(name)
        }
    };
    ensure!(
        !target.is_symlink() && !target.try_exists()?,
        "destination path '{}' already exists. Choose a new directory with `rusty clone <URL> <DIRECTORY>`.",
        target.display()
    );
    if let Some(branch) = &options.branch {
        repository::check_ref_name(branch)?;
        ensure!(!branch.starts_with("refs/"), "Expected a short branch name");
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    // Only the private staging directory is ever eligible for recursive cleanup.
    let stage = tempfile::Builder::new()
        .prefix(".rusty-clone-")
        .tempdir_in(parent)?;
    println!("Cloning into '{}'...", target.display());
    let p = repository::init_at(&stage.path().canonicalize()?)?;
    let branch = download(&p, &options)?;
    if let Some(name) = branch {
        if !options.no_checkout {
            checkout::checkout(&p, &name)?;
        }
    } else {
        println!("Warning: No branches found on remote to checkout.");
    }
    publish(stage.path(), &target)
        .with_context(|| format!("Cannot publish clone at {}", target.display()))?;
    let _ = stage.keep();
    Ok(())
}

fn select(refs: &BTreeMap<String, String>, requested: Option<&str>) -> Result<Option<String>> {
    if let Some(name) = requested {
        ensure!(refs.contains_key(name), "Remote branch '{name}' not found");
        return Ok(Some(name.into()));
    }
    Ok(["main", "master"]
        .into_iter()
        .find(|name| refs.contains_key(*name))
        .map(String::from)
        .or_else(|| refs.keys().next().cloned()))
}

fn download(p: &Path, options: &Options) -> Result<Option<String>> {
    let _lock = repository::write_lock(p)?;
    // A global origin must never redirect a clone or be modified by it.
    let origin = remote::normalized(&options.url)?;
    let client = auth::require_auth(origin)?.connect()?;
    let mut config = crate::config::read(&p.join("config"))?;
    config["remotes"]["origin"] = origin.into();
    crate::config::validate(&config)?;
    let mut tx = Transaction::new(p, "clone");
    tx.json("config", &config)?;
    if options.progress {
        eprintln!("Reading remote branches...");
    }
    let mut refs = remote::get_all_refs(origin, &client)?;
    let Some(name) = select(&refs, options.branch.as_deref())? else {
        tx.commit()?;
        return Ok(None);
    };
    let local = branch::new_ref(p, &name)?;
    if options.depth.is_some() {
        refs.retain(|branch, _| branch == &name);
    }
    fetch::download(
        p,
        origin,
        &client,
        refs.values(),
        options.depth,
        options.progress,
        &mut tx,
    )?;
    for (branch, tip) in &refs {
        tx.metadata(&format!("refs/remotes/origin/{branch}"), tip);
    }
    if options.no_checkout {
        tx.metadata("HEAD", format!("ref: {local}\n"));
        tx.metadata(&local, &refs[&name]);
        let mut nav = branch::Navigation::default();
        nav.track(&local, &format!("refs/remotes/origin/{name}"));
        nav.save(&mut tx)?;
    }
    tx.commit()?;
    Ok(Some(name))
}

// A concurrent creator must win even if it creates an empty directory.
#[cfg(target_os = "linux")]
fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and live for the duration of the call.
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.is_symlink() || to.try_exists()? {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_refuses_a_destination_created_after_preflight() {
        let dir = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        fs::write(stage.path().join("data"), "incoming").unwrap();
        let target = dir.path().join("copy");
        fs::create_dir(&target).unwrap();
        assert!(publish(stage.path(), &target).is_err());
        assert!(target.read_dir().unwrap().next().is_none());
        assert!(stage.path().join("data").exists());
    }
}
