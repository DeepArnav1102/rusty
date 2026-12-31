use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use crate::auth;
use crate::objects::ObjectType as Kind;
use crate::remote;
use crate::state::transaction::Transaction;
mod plan;

const MAX_OBJECTS: usize = 100;
const MAX_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;

#[derive(clap::Args, Debug, Default)]
pub struct Options {
    /// Named remote; defaults to the upstream remote or origin
    remote: Option<String>,
    /// Local branch, local:remote, or HEAD:remote
    #[arg(requires = "remote")]
    branch: Option<String>,
    /// Publish tags instead of a branch
    #[arg(long,conflicts_with_all=["branch","delete","set_upstream","force_with_lease"])]
    tags: bool,
    /// Track the destination after a successful push
    #[arg(short = 'u', long, conflicts_with = "delete")]
    set_upstream: bool,
    /// Atomically delete the named remote branch
    #[arg(short = 'd', long, requires = "branch")]
    delete: bool,
    /// Preview without uploading objects or changing refs
    #[arg(short = 'n', long)]
    dry_run: bool,
    /// Require the tracked tip, or supply an explicit expected commit
    #[arg(long,num_args=0..=1,require_equals=true,default_missing_value="",value_name="EXPECTED")]
    force_with_lease: Option<String>,
}

pub fn push(p: &Path) -> Result<()> {
    run(p, Options::default())
}

pub fn run(p: &Path, args: Options) -> Result<()> {
    if args.tags {
        return crate::tag::sync::push(p, args.remote.as_deref().unwrap_or("origin"), args.dry_run);
    }
    let _guard = crate::repository::write_lock(p)?;
    let mut nav = crate::branch::Navigation::load(p)?;
    let plan = plan::Plan::resolve(p, &args, &nav)?;
    let branch = &plan.branch;
    let name = &plan.remote;
    let origin = remote::get_remote(p, name)?;
    let client = auth::require_auth(&origin)?.connect()?;
    let tip = plan.tip(p)?;
    let tracking = format!("refs/remotes/{name}/{branch}");
    let cached = plan::cached_tip(p, &tracking)?;
    let ad = remote::advertisement(&origin, &client)?;
    let old = ad.branches.get(branch).map(String::as_str);
    let guarded = args.delete || args.force_with_lease.is_some();
    if guarded {
        ensure!(
            ad.compare_and_swap,
            "Remote does not support atomic ref-cas-v1 updates"
        );
    }
    if let Some(spec) = args.force_with_lease.as_deref() {
        let expected = plan::expected(spec, branch, cached.as_deref())?;
        ensure!(
            expected == old,
            "Stale lease for {name}/{branch}; fetch and review the remote changes"
        );
    }
    if args.delete {
        ensure!(old.is_some(), "Remote branch {name}/{branch} not found");
        ensure!(
            args.force_with_lease.is_some() || cached.is_none() || cached.as_deref() == old,
            "Stale tracking ref for {name}/{branch}; fetch and review before deleting"
        );
    } else {
        plan::check_conflicts(&ad.branches, branch)?;
    }
    let mut tx = Transaction::new(p, "push tracking");
    if let Some(id) = tip.as_deref() {
        tx.metadata(&tracking, id);
        if args.set_upstream {
            nav.track(
                plan.local
                    .as_deref()
                    .context("Cannot track from detached HEAD")?,
                &tracking,
            );
            nav.save(&mut tx)?;
        }
    } else if cached.is_some() {
        tx.remove(&tracking);
    }
    let changed = old != tip.as_deref();
    if changed && let Some(id) = tip.as_deref() {
        // For an ordinary update, walk until the destination tip is found.
        // Stopping at another branch could hide the fast-forward proof.
        let required = old.filter(|_| !guarded);
        let stops = if let Some(base) = required {
            HashSet::from([base])
        } else {
            ad.branches.values().map(String::as_str).collect()
        };
        let objects = collect_reachable_objects(p, std::iter::once(id), &stops, required)?;
        if !args.dry_run {
            upload(p, &origin, &client, objects)?;
        }
    }
    let action = if args.delete {
        "delete"
    } else if changed {
        "update"
    } else {
        "up to date"
    };
    if args.dry_run {
        println!("Dry run: {name}/{branch}: {action}");
        return Ok(());
    }
    if changed {
        if guarded {
            remote::compare_and_swap(&origin, branch, old, tip.as_deref(), &client)?;
        } else {
            remote::update_ref(
                &origin,
                branch,
                tip.as_deref().context("Missing push tip")?,
                &client,
            )?;
        }
    }
    tx.commit()
        .context("Remote is up to date but local tracking failed; fetch to reconcile")?;
    println!("{name}/{branch}: {action}");
    Ok(())
}

pub(crate) fn upload_reachable<'a>(
    repo_path: &Path,
    origin: &str,
    creds: &auth::RemoteClient,
    tips: impl Iterator<Item = &'a str>,
    known: HashSet<&str>,
) -> Result<()> {
    let reachable = collect_reachable_objects(repo_path, tips, &known, None)?;
    upload(repo_path, origin, creds, reachable)
}

fn upload(
    repo_path: &Path,
    origin: &str,
    creds: &auth::RemoteClient,
    reachable: BTreeMap<String, Vec<(Kind, u64)>>,
) -> Result<()> {
    let hashes: Vec<_> = reachable.keys().cloned().collect();
    let mut missing = Vec::new();
    for chunk in hashes.chunks(MAX_OBJECTS) {
        let check = remote::check_objects_batch(origin, chunk, creds)?;
        // Legacy existence checks only identify a digest. When its bytes
        // occur under multiple types, publish each typed object explicitly.
        for hash in check.missing.into_iter().chain(
            check
                .existing
                .into_iter()
                .filter(|h| reachable[h].len() > 1),
        ) {
            for &(kind, size) in &reachable[&hash] {
                missing.push((hash.clone(), kind, size));
            }
        }
    }
    println!(
        "{} unique hashes, {} objects to upload",
        hashes.len(),
        missing.len()
    );
    upload_missing(repo_path, &missing, |batch| {
        remote::send_objects_batch(origin, batch, creds)
    })
}

fn object_path(repo: &Path, kind: Kind, hash: &str) -> Result<std::path::PathBuf> {
    crate::path_check::safe_join(repo, &format!("objects/{kind}s/{hash}"))
}

fn verified_bytes(repo: &Path, kind: Kind, hash: &str) -> Result<Vec<u8>> {
    let data = fs::read(object_path(repo, kind, hash)?)
        .with_context(|| format!("Cannot read {kind} {hash}"))?;
    anyhow::ensure!(
        crate::objects::hash_bytes(&data) == hash,
        "Corrupt {kind} {hash}"
    );
    Ok(data)
}

fn collect_reachable_objects<'a>(
    repo: &Path,
    tips: impl Iterator<Item = &'a str>,
    stops: &HashSet<&str>,
    required: Option<&str>,
) -> Result<BTreeMap<String, Vec<(Kind, u64)>>> {
    let mut walk = crate::fetch::Traversal::default();
    let shallow = crate::commit::shallow(repo)?;
    for tip in tips {
        walk.enqueue(Kind::Commit, tip.to_owned())?;
    }
    let mut collected = BTreeMap::<_, Vec<_>>::new();
    let mut fast_forward = required.is_none();
    while let Some((kind, hashes)) = walk.next_group() {
        for hash in hashes {
            if kind == Kind::Commit && stops.contains(hash.as_str()) {
                fast_forward |= required == Some(hash.as_str());
                continue;
            }
            anyhow::ensure!(
                kind != Kind::Commit || !shallow.contains_key(&hash),
                "Cannot push incomplete history at {hash}; run `rusty fetch` first"
            );
            let size = if kind == Kind::Blob {
                let meta = fs::metadata(object_path(repo, kind, &hash)?)
                    .with_context(|| format!("Missing blob {hash}"))?;
                anyhow::ensure!(meta.is_file(), "Invalid blob {hash}");
                meta.len()
            } else {
                let bytes = verified_bytes(repo, kind, &hash)?;
                walk.inspect(kind, &hash, &bytes)?;
                bytes.len() as u64
            };
            collected.entry(hash).or_default().push((kind, size));
        }
    }
    ensure!(
        fast_forward,
        "Non-fast-forward push refused; fetch and integrate the remote branch first"
    );
    Ok(collected)
}

fn upload_missing(
    repo: &Path,
    missing: &[(String, Kind, u64)],
    mut send: impl FnMut(&[remote::BatchObjectPayload]) -> Result<()>,
) -> Result<()> {
    let mut batch = Vec::new();
    let mut bytes = 0u64;
    for (hash, kind, size) in missing {
        // The JSON protocol requires a complete object. A large one travels alone.
        if !batch.is_empty()
            && (batch.len() == MAX_OBJECTS || bytes.saturating_add(*size) > MAX_UPLOAD_BYTES)
        {
            send(&batch)?;
            batch.clear();
            bytes = 0;
        }
        let data = verified_bytes(repo, *kind, hash)?;
        anyhow::ensure!(data.len() as u64 == *size, "Changed {kind} {hash}");
        bytes += size;
        batch.push(remote::BatchObjectPayload {
            object_type: kind.name().into(),
            hash: hash.clone(),
            data,
        });
    }
    if !batch.is_empty() {
        send(&batch)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterative_history_defers_blob_reads_but_rejects_corruption_before_upload() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let put = |kind, data: &[u8]| crate::objects::publish(repo, kind, data).unwrap();
        let blob = put("blobs", b"hello");
        let tree = put(
            "trees",
            serde_json::json!({"entries":[{"name":"a","object_type":"blob","object_hash":blob}]})
                .to_string()
                .as_bytes(),
        );
        let mut tip = None;
        for _ in 0..256 {
            let commit = serde_json::json!({"tree":tree, "parent":tip, "message":"step"});
            tip = Some(put("commits", commit.to_string().as_bytes()));
        }
        let path = object_path(repo, Kind::Blob, &blob).unwrap();
        fs::write(&path, b"wrong").unwrap();
        let tip = tip.unwrap();
        assert_eq!(
            collect_reachable_objects(repo, std::iter::once(tip.as_str()), &HashSet::new(), None)
                .unwrap()
                .len(),
            258
        );
        assert!(
            upload_missing(repo, &[(blob, Kind::Blob, 5)], |_| panic!(
                "sent corrupt data"
            ))
            .is_err()
        );
        fs::remove_file(path).unwrap();
        assert!(
            collect_reachable_objects(repo, std::iter::once(tip.as_str()), &HashSet::new(), None)
                .is_err()
        );
    }

    #[test]
    fn byte_budget_splits_uploads_even_when_count_is_small() {
        let dir = tempfile::tempdir().unwrap();
        let mut missing = Vec::new();
        for size in [8, MAX_UPLOAD_BYTES, 4, 6] {
            let data = vec![0; size as usize];
            let hash = crate::objects::publish(dir.path(), "blobs", &data).unwrap();
            missing.push((hash, Kind::Blob, size));
        }
        let mut sizes = Vec::new();
        upload_missing(dir.path(), &missing, |batch| {
            sizes.push(batch.len());
            Ok(())
        })
        .unwrap();
        assert_eq!(sizes, [1, 1, 2]);
    }
}
