use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::Path;

use crate::cli::BranchArgs;
use crate::path_check::safe_join;
use crate::repository::{check_ref_name, resolve, write_lock};
use crate::state::{Repository, refs, transaction::Transaction};

/// Full ref names prevent ambiguity when a local branch shadows a remote.
/// An explicit null disables the legacy same-name origin fallback.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Navigation {
    pub previous: Option<String>,
    upstreams: std::collections::BTreeMap<String, Option<String>>,
}

impl Navigation {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let state: Self = serde_json::from_slice(data)?;
        if let Some(name) = &state.previous {
            refs::validate_branch_ref(name)?;
        }
        for (branch, upstream) in &state.upstreams {
            refs::validate_branch_ref(branch)?;
            if let Some(target) = upstream {
                if let Some(remote) = target.strip_prefix("refs/remotes/") {
                    let (name, short) =
                        remote.split_once('/').context("Invalid remote upstream")?;
                    crate::remote::validate_name(name)?;
                    check_ref_name(short)?;
                } else {
                    refs::validate_branch_ref(target)?;
                }
                ensure!(branch != target, "Branch cannot track itself");
            }
        }
        Ok(state)
    }
    pub fn load(p: &Path) -> Result<Self> {
        let path = safe_join(p, "navigation.json")?;
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        Self::parse(&fs::read(path)?)
    }
    pub fn save(&self, tx: &mut Transaction<'_>) -> Result<()> {
        tx.json("navigation.json", self)
    }
    pub fn track(&mut self, branch: &str, target: &str) {
        self.upstreams.insert(branch.into(), Some(target.into()));
    }
    pub fn change_remote(
        &mut self,
        p: &Path,
        old: &str,
        new: Option<&str>,
        branches: &[String],
    ) -> Result<()> {
        let prefix = format!("refs/remotes/{old}/");
        // Materialize implicit tracking before the origin namespace disappears.
        if old == "origin" {
            for short in branches {
                let local = format!("refs/heads/{short}");
                if safe_join(p, &local)?.is_file() {
                    self.upstreams
                        .entry(local)
                        .or_insert_with(|| Some(format!("{prefix}{short}")));
                }
            }
        }
        for target in self.upstreams.values_mut() {
            if let Some(short) = target.as_deref().and_then(|s| s.strip_prefix(&prefix)) {
                *target = new.map(|name| format!("refs/remotes/{name}/{short}"));
            }
        }
        Ok(())
    }
    pub fn upstream(&self, p: &Path, branch: &str) -> Result<Option<String>> {
        let target = self.pull_target(branch)?;
        if !self.upstreams.contains_key(branch)
            && let Some(name) = &target
            && !safe_join(p, name)?.is_file()
        {
            return Ok(None);
        }
        Ok(target)
    }
    pub fn pull_target(&self, branch: &str) -> Result<Option<String>> {
        let short = branch
            .strip_prefix("refs/heads/")
            .context("Expected local branch")?;
        Ok(self
            .upstreams
            .get(branch)
            .cloned()
            .unwrap_or_else(|| Some(format!("refs/remotes/origin/{short}"))))
    }
    fn retarget(&mut self, old: &str, new: Option<&str>) {
        if self.previous.as_deref() == Some(old) {
            self.previous = new.map(str::to_owned);
        }
        for upstream in self.upstreams.values_mut() {
            if upstream.as_deref() == Some(old) {
                *upstream = new.map(str::to_owned);
            }
        }
        let tracking = self.upstreams.remove(old);
        if let (Some(new), Some(value)) = (new, tracking) {
            self.upstreams.insert(new.to_owned(), value);
        }
    }
}

pub fn short_upstream(name: &str) -> &str {
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/remotes/"))
        .unwrap_or(name)
}

fn tracking(repo: &Repository, args: &BranchArgs) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = if args.show_upstream {
        None
    } else {
        Some(write_lock(p)?)
    };
    let name = args
        .name
        .clone()
        .or(repo.current_branch_name()?)
        .context("HEAD is detached")?;
    check_ref_name(&name)?;
    let branch = format!("refs/heads/{name}");
    ensure!(
        refs::read_ref_value(repo, &branch)?.is_some(),
        "Branch '{name}' does not exist"
    );
    let mut nav = Navigation::load(p)?;
    if args.show_upstream {
        let target = nav
            .upstream(p, &branch)?
            .context("No upstream configured")?;
        println!("{}", short_upstream(&target));
        return Ok(());
    }
    let upstream = if let Some(raw) = &args.set_upstream_to {
        let short = raw.strip_prefix("refs/remotes/").unwrap_or(raw);
        check_ref_name(short)?;
        let remote = format!("refs/remotes/{short}");
        let target = if raw.starts_with("refs/remotes/")
            || (!raw.starts_with("refs/heads/")
                && (raw.starts_with("origin/") || safe_join(p, &remote)?.is_file()))
        {
            let (name, branch) = short.split_once('/').context("Invalid upstream")?;
            crate::remote::validate_name(name)?;
            check_ref_name(branch)?;
            remote
        } else {
            let short = raw.strip_prefix("refs/heads/").unwrap_or(raw);
            check_ref_name(short)?;
            format!("refs/heads/{short}")
        };
        ensure!(target != branch, "Branch cannot be its own upstream");
        resolve(p, &target).with_context(|| format!("Invalid upstream '{raw}'"))?;
        Some(target)
    } else {
        None
    };
    nav.upstreams.insert(branch, upstream);
    let mut tx = Transaction::new(p, "branch upstream");
    nav.save(&mut tx)?;
    tx.commit()
}

pub fn run(repo: &Repository, args: BranchArgs) -> Result<()> {
    let p = &repo.rusty_dir;
    if args.set_upstream_to.is_some() || args.unset_upstream || args.show_upstream {
        return tracking(repo, &args);
    }
    if args.show_current {
        if let Some(name) = repo.current_branch_name()? {
            println!("{name}");
        }
        return Ok(());
    }
    let Some(name) = args.name else {
        return list_branches(p, args.remote, args.all);
    };
    if args.rename {
        rename(repo, &name, args.second.as_deref())
    } else if args.delete || args.force_delete {
        delete(repo, &name, args.force_delete)
    } else if let Some(start) = args.second {
        create_at(p, &name, &start)
    } else {
        create_branch(p, &name)
    }
}

/// Callers hold the repository lock until the ref has been published.
pub(crate) fn new_ref(p: &Path, branch: &str) -> Result<String> {
    check_ref_name(branch)?;
    ensure!(
        !branch.starts_with("refs/"),
        "Branch names cannot start with the reserved prefix 'refs/'"
    );
    let name = format!("refs/heads/{branch}");
    ensure!(
        !safe_join(p, &name)?.try_exists()?,
        "Branch '{branch}' already exists"
    );
    Ok(name)
}

pub fn create_branch(repo_path: &Path, branch_name: &str) -> Result<()> {
    create_at(repo_path, branch_name, "HEAD")
}

pub(crate) fn create_at(p: &Path, branch: &str, start: &str) -> Result<()> {
    let _lock = write_lock(p)?;
    let name = new_ref(p, branch)?;
    ensure!(
        Repository::from_path(p)?.current_symbolic_ref()?.as_ref() != Some(&name),
        "Cannot replace the current branch '{branch}'"
    );
    let mut tx = Transaction::new(p, "branch");
    tx.metadata(&name, resolve(p, start)?);
    tx.commit()?;
    println!("Created branch '{branch}'");
    Ok(())
}

fn rename(repo: &Repository, first: &str, second: Option<&str>) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    let current = repo.current_branch_name()?;
    let (old, new) = match second {
        Some(new) => (first, new),
        None => (current.as_deref().context("HEAD is detached")?, first),
    };
    check_ref_name(old)?;
    let source = format!("refs/heads/{old}");
    let dest = new_ref(p, new)?;
    let active = current.as_deref() == Some(old);
    ensure!(
        current.as_deref() != Some(new),
        "Cannot replace the current branch"
    );
    let mut tx = Transaction::new(p, "branch rename");
    let mut nav = Navigation::load(p)?;
    if let Some(upstream) = nav.upstream(p, &source)? {
        nav.upstreams.insert(source.clone(), Some(upstream));
    }
    nav.retarget(&source, Some(&dest));
    nav.save(&mut tx)?;
    if let Some(tip) = refs::read_ref_value(repo, &source)? {
        crate::commit::get_commit(p, &tip)?;
        tx.remove(&source);
        tx.metadata(&dest, tip);
    } else {
        // Before the first commit only symbolic HEAD exists.
        ensure!(
            active && !safe_join(p, &source)?.try_exists()?,
            "Branch '{old}' does not exist"
        );
    }
    if active {
        tx.metadata("HEAD", format!("ref: {dest}\n"));
    }
    tx.commit()?;
    println!("Renamed branch '{old}' to '{new}'");
    Ok(())
}

fn delete(repo: &Repository, branch: &str, force: bool) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    check_ref_name(branch)?;
    ensure!(
        repo.current_branch_name()?.as_deref() != Some(branch),
        "Cannot delete the current branch '{branch}'"
    );
    let name = format!("refs/heads/{branch}");
    let tip = refs::read_ref_value(repo, &name)?
        .with_context(|| format!("Branch '{branch}' does not exist"))?;
    if !force {
        let head = resolve(p, "HEAD")?;
        ensure!(
            crate::merge::is_ancestor(p, &tip, &head)?,
            "Branch '{branch}' is not fully merged into HEAD. Use -D to delete it anyway."
        );
    }
    let mut tx = Transaction::new(p, "branch delete");
    let mut nav = Navigation::load(p)?;
    nav.retarget(&name, None);
    nav.save(&mut tx)?;
    tx.remove(&name);
    tx.commit()?;
    println!("Deleted branch '{branch}' (was {tip})");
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
    let remote_path = crate::path_check::safe_join(repo_path, "refs/remotes")?;

    if !remote_path.exists() {
        return Ok(());
    }

    let mut branches = Vec::new();

    collect_branch_files(&remote_path, &remote_path, &mut branches)?;

    branches.sort();

    for branch in branches {
        println!("  {}", branch);
    }

    Ok(())
}

// ============================================================
// RECURSIVE REF FILE DISCOVERY
// ============================================================

fn collect_branch_files(root: &Path, current: &Path, branches: &mut Vec<String>) -> Result<()> {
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
