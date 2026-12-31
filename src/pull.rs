use anyhow::{Context, Result, ensure};
use std::{collections::HashSet, path::Path};

use crate::{
    auth, branch::Navigation, fetch, merge, rebase, remote, repository, state::Repository,
};

#[derive(Debug, Default, clap::Args)]
#[group(id = "PullOptions")]
pub struct Options {
    /// Use a named remote instead of the configured upstream
    remote: Option<String>,
    /// Remote branch (defaults to the current local branch name)
    #[arg(requires = "remote")]
    branch: Option<String>,
    /// Replay local commits onto the fetched branch
    #[arg(long,conflicts_with_all=["ff_only","no_ff","strategy","squash","semantic_check","allow_missing_graph"])]
    rebase: bool,
    /// Save staged and working edits during integration and restore on completion
    #[arg(long, conflicts_with = "squash")]
    autostash: bool,
    #[command(flatten)]
    merge: merge::Options,
    /// Proceed if a strict semantic check cannot use the graph
    #[arg(short = 'm', long)]
    allow_missing_graph: bool,
    /// Override the knowledge-graph merge pre-check policy
    #[arg(short = 's', long, value_enum)]
    pub semantic_check: Option<crate::codegraph::SemanticCheck>,
}

pub fn pull(p: &Path) -> Result<()> {
    run(p, Options::default())
}

pub fn run(p: &Path, args: Options) -> Result<()> {
    let lock = repository::write_lock(p)?;
    let repo = Repository::from_path(p)?;
    let local = repo
        .current_symbolic_ref()?
        .context("Cannot pull while HEAD is detached")?;
    let head = repo
        .head_commit()?
        .context("Current branch has no commits")?;
    let source = if let Some(name) = &args.remote {
        remote::validate_name(name)?;
        let branch = args
            .branch
            .as_deref()
            .unwrap_or(&local["refs/heads/".len()..]);
        repository::check_ref_name(branch)?;
        format!("refs/remotes/{name}/{branch}")
    } else {
        Navigation::load(p)?
            .pull_target(&local)?
            .context("No upstream configured")?
    };
    println!("Pulling '{}'...", crate::branch::short_upstream(&source));
    let mut target = source.as_str();
    let advertised;
    if let Some(remote_ref) = source.strip_prefix("refs/remotes/") {
        let (name, branch) = remote_ref
            .split_once('/')
            .context("Invalid remote upstream")?;
        if args.merge.dry_run {
            let url = remote::get_remote(p, name)?;
            let client = auth::require_auth(&url)?.connect()?;
            advertised = remote::get_all_refs(&url, &client)?
                .remove(branch)
                .with_context(|| format!("Remote branch '{remote_ref}' not found"))?;
            println!("Would fetch {remote_ref} at {}", &advertised[..8]);
            if !crate::path_check::safe_join(p, &format!("objects/commits/{advertised}"))?
                .try_exists()?
                || repository::resolve(p, &advertised)? != advertised
            {
                return preview_incoming(p, &head, &advertised, &url, &client, &args);
            }
            target = &advertised;
        } else {
            fetch::fetch_locked(p, name, &fetch::Options::branch(branch), &lock)?;
        }
    }
    if args.rebase {
        let options = rebase::RebaseOptions {
            dry_run: args.merge.dry_run,
            autostash: args.autostash,
            ..Default::default()
        };
        rebase::start_locked(p, target, &options, &lock)
    } else {
        merge::merge_locked(
            p,
            target,
            args.allow_missing_graph,
            &lock,
            args.merge,
            args.autostash,
        )
    }
}

/// Unknown tips cannot use the on-disk merge planner without publishing
/// downloaded objects. Walk verified commit metadata in memory instead.
fn preview_incoming(
    p: &Path,
    head: &str,
    tip: &str,
    url: &str,
    client: &auth::RemoteClient,
    args: &Options,
) -> Result<()> {
    let ours = merge::collect_ancestors(p, head)?;
    let mut pending = vec![tip.to_owned()];
    let mut seen = HashSet::from([tip.to_owned()]);
    let mut incoming = 0usize;
    let mut common = false;
    while !pending.is_empty() {
        let mut missing = Vec::new();
        let mut parents = Vec::new();
        for id in std::mem::take(&mut pending) {
            if ours.contains(&id) {
                common = true;
                continue;
            }
            incoming += 1;
            if crate::path_check::safe_join(p, &format!("objects/commits/{id}"))?.try_exists()? {
                parents.extend(crate::commit::get_commit(p, &id)?.parents);
            } else {
                missing.push(id);
            }
        }
        for batch in missing.chunks(100) {
            for (id, bytes) in remote::get_objects_batch(url, "commit", batch, client)? {
                parents.extend(crate::commit::parse_commit(&bytes, &id)?.0.parents);
            }
        }
        pending.extend(parents.into_iter().filter(|id| seen.insert(id.clone())));
    }
    ensure!(common, "No common ancestor found");
    let ff = seen.contains(head);
    ensure!(
        ff || !args.merge.ff_only,
        "Cannot fast-forward divergent histories"
    );
    let action = if args.merge.squash {
        "squash"
    } else if ff
        && !args.merge.no_ff
        && args.merge.strategy.unwrap_or_default() == merge::Strategy::ThreeWay
    {
        "fast-forward"
    } else if args.rebase {
        "rebase"
    } else {
        "merge"
    };
    println!(
        "Would {action} ({incoming} incoming commit(s)). Fetch first for a full local preview."
    );
    Ok(())
}
