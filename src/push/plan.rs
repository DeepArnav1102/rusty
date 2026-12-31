use super::Options;
use crate::{
    branch::Navigation,
    path_check::{safe_join, validate_object_hash},
    repository::check_ref_name,
    state::Repository,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::Path};

pub(super) struct Plan {
    pub remote: String,
    pub branch: String,
    pub local: Option<String>,
    delete: bool,
}

fn short(name: &str) -> Result<&str> {
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    check_ref_name(name)?;
    ensure!(!name.starts_with("refs/"), "Expected a branch name");
    Ok(name)
}

impl Plan {
    pub fn resolve(p: &Path, args: &Options, nav: &Navigation) -> Result<Self> {
        if args.delete {
            return Ok(Self {
                remote: args.remote.clone().context("Specify a remote")?,
                branch: short(
                    args.branch
                        .as_deref()
                        .context("Specify a branch to delete")?,
                )?
                .into(),
                local: None,
                delete: true,
            });
        }
        let raw = args.branch.as_deref().unwrap_or("HEAD");
        let (source, destination) = match raw.split_once(':') {
            Some((src, dst)) => (src, Some(short(dst)?)),
            None => (raw, None),
        };
        let local = if source == "HEAD" {
            Repository::from_path(p)?.current_symbolic_ref()?
        } else {
            Some(format!("refs/heads/{}", short(source)?))
        };
        ensure!(
            local.is_some() || !args.set_upstream,
            "Cannot set an upstream for detached HEAD"
        );
        let mut remote = args.remote.clone().unwrap_or_else(|| "origin".into());
        let mut branch = destination
            .map(String::from)
            .or_else(|| {
                local
                    .as_deref()?
                    .strip_prefix("refs/heads/")
                    .map(String::from)
            })
            .context(
                "Detached HEAD: specify a destination with `rusty push <remote> HEAD:<branch>`",
            )?;
        if args.remote.is_none()
            && let Some(local) = &local
        {
            let upstream = nav
                .pull_target(local)?
                .context("No upstream configured; use push -u <remote> <branch>")?;
            let (server, target) = upstream
                .strip_prefix("refs/remotes/")
                .and_then(|s| s.split_once('/'))
                .context("Upstream is local; specify a remote explicitly")?;
            remote = server.into();
            branch = target.to_owned();
        }
        check_ref_name(&branch)?;
        ensure!(
            !branch.starts_with("refs/"),
            "Expected a short destination branch"
        );
        Ok(Self {
            remote,
            branch,
            local,
            delete: false,
        })
    }

    pub fn tip(&self, p: &Path) -> Result<Option<String>> {
        if self.delete {
            return Ok(None);
        }
        let id = if let Some(local) = &self.local {
            fs::read_to_string(safe_join(p, local)?)
                .with_context(|| format!("No commits or missing local branch {local}"))?
                .trim()
                .to_owned()
        } else {
            crate::repository::get_head_commit(p)?.context("Detached HEAD has no commit")?
        };
        validate_object_hash(&id)?;
        crate::objects::verify(p, "commits", &id)?;
        ensure!(
            !crate::commit::shallow(p)?.contains_key(&id),
            "Cannot push incomplete history; run `rusty fetch` first"
        );
        Ok(Some(id))
    }
}

pub(super) fn cached_tip(p: &Path, tracking: &str) -> Result<Option<String>> {
    let path = safe_join(p, tracking)?;
    if !path
        .try_exists()
        .context("Conflicting tracking ref; fetch with --prune first")?
    {
        return Ok(None);
    }
    ensure!(
        path.is_file(),
        "Conflicting tracking ref; fetch with --prune first"
    );
    let tip = fs::read_to_string(path)?.trim().to_owned();
    validate_object_hash(&tip)?;
    Ok(Some(tip))
}

pub(super) fn expected<'a>(
    spec: &'a str,
    branch: &str,
    cached: Option<&'a str>,
) -> Result<Option<&'a str>> {
    if spec.is_empty() {
        return Ok(cached);
    }
    let hash = if let Some((name, hash)) = spec.split_once(':') {
        ensure!(
            short(name)? == branch,
            "Lease branch does not match destination"
        );
        if hash.is_empty() {
            return Ok(None);
        }
        hash
    } else {
        spec
    };
    validate_object_hash(hash)?;
    Ok(Some(hash))
}

pub(super) fn check_conflicts(refs: &BTreeMap<String, String>, branch: &str) -> Result<()> {
    let prefix = format!("{branch}/");
    ensure!(
        !refs.keys().any(|name| name.starts_with(&prefix))
            && !branch
                .match_indices('/')
                .any(|(i, _)| refs.contains_key(&branch[..i])),
        "Conflicting remote branch path: {branch}"
    );
    Ok(())
}
