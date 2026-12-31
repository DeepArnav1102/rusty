use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use crate::auth::RemoteClient;
use crate::objects::ObjectType as Kind;
use crate::path_check::{safe_join, validate_component, validate_object_hash};
use crate::remote;
#[cfg(test)]
use crate::state::index::write_bytes_atomic;

#[derive(clap::Args, Debug, Default)]
pub struct Options {
    /// Defaults to origin
    remote: Option<String>,
    #[arg(requires = "remote", conflicts_with = "tags")]
    branches: Vec<String>,
    #[arg(long, conflicts_with = "remote")]
    all: bool,
    /// Fetch tags instead of branches
    #[arg(long, conflicts_with_all=["prune","no_prune"])]
    tags: bool,
    /// Remove stale tracking refs on a full fetch (default)
    #[arg(long, conflicts_with_all=["no_prune","branches"])]
    prune: bool,
    #[arg(long)]
    no_prune: bool,
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    progress: bool,
}

impl Options {
    pub fn branch(name: &str) -> Self {
        Self {
            branches: vec![name.into()],
            ..Default::default()
        }
    }
}

pub fn fetch(p: &Path) -> Result<()> {
    run(p, &Options::default())
}

pub fn run(p: &Path, options: &Options) -> Result<()> {
    let lock = crate::repository::write_lock(p)?;
    let names = if options.all {
        let config = crate::config::effective(p)?;
        crate::config::validate(&config)?;
        config["remotes"]
            .as_object()
            .context("No remotes configured")?
            .keys()
            .cloned()
            .collect()
    } else {
        vec![options.remote.clone().unwrap_or_else(|| "origin".into())]
    };
    for name in names {
        if options.tags {
            if options.progress {
                eprintln!("{name}: checking tags");
            }
            crate::tag::sync::fetch_locked(p, &name, options.dry_run, &lock)?;
        } else {
            fetch_locked(p, &name, options, &lock)?;
        }
    }
    Ok(())
}

pub(crate) fn fetch_locked(
    repo_path: &Path,
    name: &str,
    options: &Options,
    _lock: &crate::state::lock::RepoLock,
) -> Result<()> {
    let origin = remote::get_remote(repo_path, name)?;
    let creds = crate::auth::require_auth(&origin)?.connect()?;
    println!("Fetching from {origin}...");
    let mut refs = remote::get_all_refs(&origin, &creds)?;
    for branch in &options.branches {
        anyhow::ensure!(
            refs.contains_key(branch),
            "Remote branch '{name}/{branch}' not found"
        );
    }
    if !options.branches.is_empty() {
        refs.retain(|b, _| options.branches.contains(b));
    }
    let prune = options.branches.is_empty()
        && !options.no_prune
        && (options.prune
            || crate::config::effective(repo_path)?["fetch"]["prune"]
                .as_bool()
                .unwrap_or(true));
    let mut stale = remote::tracking(repo_path, name)?;
    stale.retain(|b| !refs.contains_key(b));
    if !prune {
        for old in &stale {
            let prefix = format!("{old}/");
            if refs
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(b, _)| b.starts_with(&prefix))
                || old
                    .match_indices('/')
                    .any(|(i, _)| refs.contains_key(&old[..i]))
            {
                bail!("Tracking ref {name}/{old} blocks fetch; run a full fetch with --prune");
            }
        }
        stale.clear();
    }
    if options.progress {
        eprintln!(
            "{name}: {} branch(es), {} stale ref(s)",
            refs.len(),
            stale.len()
        );
    }
    if options.dry_run {
        for branch in refs.keys() {
            println!("Would fetch {name}/{branch}");
        }
        for branch in stale {
            println!("Would prune {name}/{branch}");
        }
        return Ok(());
    }
    let mut tx = crate::state::transaction::Transaction::new(repo_path, "fetch refs");
    download(
        repo_path,
        &origin,
        &creds,
        refs.values(),
        None,
        options.progress,
        &mut tx,
    )?;
    for (branch, tip) in &refs {
        tx.metadata(&format!("refs/remotes/{name}/{branch}"), tip.as_bytes());
    }
    for branch in &stale {
        tx.remove(&format!("refs/remotes/{name}/{branch}"));
    }
    tx.commit()?;
    for (branch, tip) in refs {
        println!("Updated {name}/{branch} -> {}", &tip[..8]);
    }
    for branch in stale {
        println!("Pruned {name}/{branch}");
    }
    println!("\nFetch complete.");
    Ok(())
}

// A cache hit saves a download, never a connectivity check. Deduplicate by
// (kind, digest): identical bytes may legitimately occur in different stores.
#[derive(Default)]
pub(crate) struct Traversal {
    seen: HashSet<(Kind, String)>,
    pending: BTreeMap<Kind, Vec<String>>,
    remaining: Option<usize>,
    boundary: crate::commit::Shallow,
}

impl Traversal {
    pub(crate) fn next_group(&mut self) -> Option<(Kind, Vec<String>)> {
        let group = self.pending.pop_first()?;
        // Each commit group is one breadth-first generation, even across batches.
        if group.0 == Kind::Commit
            && let Some(left) = &mut self.remaining
        {
            *left -= 1;
        }
        Some(group)
    }

    pub(crate) fn enqueue(&mut self, kind: Kind, hash: String) -> Result<()> {
        validate_object_hash(&hash)?;
        if self.seen.insert((kind, hash.clone())) {
            self.pending.entry(kind).or_default().push(hash);
        }
        Ok(())
    }

    pub(crate) fn inspect(&mut self, kind: Kind, hash: &str, bytes: &[u8]) -> Result<()> {
        match kind {
            Kind::Commit => {
                let (commit, _) = crate::commit::parse_commit(bytes, hash)?;
                self.enqueue(Kind::Tree, commit.tree)?;
                if self.remaining == Some(0) {
                    let omitted: Vec<_> = commit
                        .parents
                        .into_iter()
                        .filter(|id| !self.seen.contains(&(Kind::Commit, id.clone())))
                        .collect();
                    if !omitted.is_empty() {
                        self.boundary.insert(hash.into(), omitted);
                    }
                    return Ok(());
                }
                for parent in commit.parents {
                    self.enqueue(Kind::Commit, parent)?;
                }
            }
            Kind::Tree => {
                let tree: crate::tree::Tree = serde_json::from_slice(bytes)
                    .with_context(|| format!("Invalid tree {hash}"))?;
                let mut names = HashSet::new();
                for entry in tree.entries {
                    validate_component(&entry.name)?;
                    crate::path_check::validate_worktree_path(&entry.name)?;
                    if !names.insert(entry.name) {
                        bail!("Unsafe or duplicate entry in tree {hash}");
                    }
                    let child = match entry.object_type.as_str() {
                        "tree" => Kind::Tree,
                        "blob" => Kind::Blob,
                        other => bail!("Invalid entry type {other} in tree {hash}"),
                    };
                    self.enqueue(child, entry.object_hash)?;
                }
            }
            Kind::Blob => {}
        }
        Ok(())
    }
}

pub(crate) fn download<'a>(
    repo: &Path,
    origin: &str,
    creds: &RemoteClient,
    tips: impl Iterator<Item = &'a String>,
    depth: Option<std::num::NonZeroUsize>,
    progress: bool,
    tx: &mut crate::state::transaction::Transaction<'_>,
) -> Result<()> {
    let mut walk = Traversal {
        remaining: depth.map(|n| n.get()),
        ..Default::default()
    };
    for tip in tips {
        walk.enqueue(Kind::Commit, tip.clone())?;
    }
    while let Some((kind, hashes)) = walk.next_group() {
        let name = kind.name();
        if progress {
            eprintln!("Verifying {} {name} object(s)...", hashes.len());
        }
        let object_path = |hash: &str| safe_join(repo, &format!("objects/{name}s/{hash}"));
        for chunk in hashes.chunks(100) {
            let mut missing = Vec::new();
            for hash in chunk {
                let path = object_path(hash)?;
                if !path.try_exists()? {
                    missing.push(hash.clone());
                    continue;
                }
                if !path.is_file() {
                    bail!("Invalid cached {name} {hash}");
                }
                if kind == Kind::Blob {
                    if crate::objects::hash_file(&path)? != *hash {
                        bail!("Corrupt cached {name} {hash}");
                    }
                    continue;
                }
                let bytes = fs::read(path)?;
                if crate::objects::hash_bytes(&bytes) != *hash {
                    bail!("Corrupt cached {name} {hash}");
                }
                walk.inspect(kind, hash, &bytes)?;
            }
            for (hash, bytes) in remote::get_objects_batch(origin, name, &missing, creds)? {
                walk.inspect(kind, &hash, &bytes)?;
                crate::objects::publish(repo, &format!("{name}s"), &bytes)?;
            }
            if !missing.is_empty() {
                println!("  + downloaded {} {name} object(s)", missing.len());
            }
        }
    }
    // Publish boundary changes with the refs, only after the entire transfer
    // succeeds. A normal fetch restores ancestry for the commits it traversed.
    let mut boundaries = crate::commit::shallow(repo)?;
    let before = boundaries.len();
    boundaries.retain(|id, _| !walk.seen.contains(&(Kind::Commit, id.clone())));
    if before != boundaries.len() || !walk.boundary.is_empty() {
        boundaries.extend(walk.boundary);
        if boundaries.is_empty() {
            tx.remove("shallow");
        } else {
            tx.json("shallow", &boundaries)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::hash_bytes;
    use serde_json::json;

    #[test]
    fn cached_legacy_parents_and_same_digest_in_two_stores_are_verified() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = |kind: &str, value: serde_json::Value| {
            let bytes = value.to_string();
            let hash = hash_bytes(bytes.as_bytes());
            write_bytes_atomic(
                &root.join(format!("objects/{kind}s/{hash}")),
                bytes.as_bytes(),
            )
            .unwrap();
            hash
        };
        let empty = store("tree", json!({"entries":[]}));
        store("blob", json!({"entries":[]}));
        let tree = store(
            "tree",
            json!({"entries":[
                {"name":"empty","object_type":"tree","object_hash":empty},
                {"name":"data","object_type":"blob","object_hash":empty}
            ]}),
        );
        let parent = store("commit", json!({"message":"parent","tree":tree}));
        let tip = store(
            "commit",
            json!({"message":"tip","tree":empty,"parent":parent}),
        );
        let creds = crate::auth::Credentials {
            email: String::new(),
            token: String::new(),
            server: "http://localhost".into(),
            username: None,
        }
        .connect()
        .unwrap();
        let check = || {
            download(
                root,
                "",
                &creds,
                std::iter::once(&tip),
                None,
                false,
                &mut crate::state::transaction::Transaction::new(root, "test"),
            )
        };
        check().unwrap();
        fs::write(root.join("objects/blobs").join(empty), b"damaged").unwrap();
        assert!(
            check()
                .unwrap_err()
                .to_string()
                .contains("Corrupt cached blob")
        );
    }
}
