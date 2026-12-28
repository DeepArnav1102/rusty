use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::auth;
use crate::objects::ObjectType as Kind;
use crate::remote;

const MAX_OBJECTS: usize = 100;
const MAX_UPLOAD_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Default, Clone)]
pub struct PushOptions {
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub all: bool,
    pub set_upstream: bool,
    pub dry_run: bool,
}

pub fn push_with_options(repo_path: &Path, options: PushOptions) -> Result<()> {
    if options.all && options.branch.is_some() {
        anyhow::bail!("Cannot combine --all with a branch name");
    }

    let _guard = if options.dry_run {
        None
    } else {
        Some(crate::state::lock::begin(
            repo_path,
            crate::state::lock::Mutation::Normal,
        )?)
    };

    let head_branch_hint = if !options.all && options.branch.is_none() {
        let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
        let head = fs::read_to_string(head_path)?;
        let head_trimmed = head.trim();
        head_trimmed
            .strip_prefix("ref: ")
            .and_then(|r| r.trim().strip_prefix("refs/heads/"))
            .map(|s| s.to_string())
    } else {
        None
    };

    let primary_branch = if options.all {
        None
    } else {
        options.branch.as_deref().or(head_branch_hint.as_deref())
    };
    let remote_name =
        remote::resolve_remote_for_branch(repo_path, options.remote.as_deref(), primary_branch)?;
    let origin = remote::get_remote(repo_path, &remote_name)?;
    let creds = auth::require_auth(&origin)?;

    let targets: Vec<(String, String)> = if options.all {
        let heads_dir = crate::path_check::safe_join(repo_path, "refs/heads")?;
        let mut names = Vec::new();
        if heads_dir.is_dir() {
            crate::branch::collect_branch_files(&heads_dir, &heads_dir, &mut names)?;
            names.sort();
        }
        if names.is_empty() {
            anyhow::bail!(
                "No commits to push. Make a commit with `rusty commit -m \"...\"` first."
            );
        }
        let mut list = Vec::new();
        for name in names {
            let ref_name = format!("refs/heads/{name}");
            crate::state::refs::validate_branch_ref(&ref_name)?;
            let branch_path = crate::path_check::safe_join(repo_path, &ref_name)?;
            let hash = fs::read_to_string(&branch_path)?.trim().to_string();
            if hash.is_empty() {
                continue;
            }
            crate::path_check::validate_object_hash(&hash)?;
            list.push((name, hash));
        }
        if list.is_empty() {
            anyhow::bail!(
                "No commits to push. Make a commit with `rusty commit -m \"...\"` first."
            );
        }
        list
    } else if let Some(ref explicit_branch) = options.branch {
        let ref_name = format!("refs/heads/{explicit_branch}");
        crate::state::refs::validate_branch_ref(&ref_name)?;
        let branch_path = crate::path_check::safe_join(repo_path, &ref_name)?;
        if !branch_path.exists() {
            anyhow::bail!("Branch '{}' does not exist", explicit_branch);
        }
        let hash = fs::read_to_string(&branch_path)?.trim().to_string();
        if hash.is_empty() {
            anyhow::bail!("No commits to push");
        }
        crate::path_check::validate_object_hash(&hash)?;
        vec![(explicit_branch.clone(), hash)]
    } else {
        let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
        let head = fs::read_to_string(head_path)?;
        let head_trimmed = head.trim();

        let branch = match head_trimmed.strip_prefix("ref: ") {
            Some(target) => target.trim(),
            None => {
                if !head_trimmed.is_empty()
                    && crate::path_check::validate_object_hash(head_trimmed).is_ok()
                {
                    anyhow::bail!("Cannot push while HEAD is detached");
                }
                anyhow::bail!("Invalid HEAD file");
            }
        };

        crate::state::refs::validate_branch_ref(branch)?;
        let branch_path = crate::path_check::safe_join(repo_path, branch)?;

        if !branch_path.exists() {
            anyhow::bail!(
                "No commits to push. Make a commit with `rusty commit -m \"...\"` first."
            );
        }

        let commit_hash = fs::read_to_string(branch_path)?.trim().to_string();
        if commit_hash.is_empty() {
            anyhow::bail!("No commits to push");
        }
        crate::path_check::validate_object_hash(&commit_hash)?;
        let clean = branch.strip_prefix("refs/heads/").unwrap_or(branch);
        vec![(clean.to_string(), commit_hash)]
    };

    println!("Authenticated as: {}", creds.email);
    let creds = creds.connect()?;

    for (clean_branch, commit_hash) in &targets {
        println!(
            "Scanning and packaging objects for {} ({})...",
            remote_name, origin
        );

        let reachable = collect_reachable_objects(repo_path, commit_hash)?;
        let hashes: Vec<_> = reachable.keys().cloned().collect();
        let mut missing = Vec::new();
        for chunk in hashes.chunks(MAX_OBJECTS) {
            let check = remote::check_objects_batch(&origin, chunk, &creds)?;
            if let Some(ref typed) = check.existing_typed {
                for hash in chunk {
                    let remote_kinds = typed.get(hash).map(Vec::as_slice).unwrap_or(&[]);
                    for &(kind, size) in &reachable[hash] {
                        if !remote_kinds.iter().any(|k| k == kind.name()) {
                            missing.push((hash.clone(), kind, size));
                        }
                    }
                }
            } else {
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
        }
        println!(
            "{} unique hashes, {} objects to upload",
            hashes.len(),
            missing.len()
        );

        if options.dry_run {
            println!(
                "[dry-run] Would push commit {} to {}/{} ({} object(s) to upload)",
                &commit_hash[..8.min(commit_hash.len())],
                remote_name,
                clean_branch,
                missing.len()
            );
            continue;
        }

        upload_missing(repo_path, &missing, |batch| {
            remote::send_objects_batch(&origin, batch, &creds)
        })?;
        remote::update_ref(
            &origin,
            &format!("refs/heads/{clean_branch}"),
            commit_hash,
            &creds,
        )?;

        if let Ok(tracking_path) = crate::path_check::safe_join(
            repo_path,
            &format!("refs/remotes/{remote_name}/{clean_branch}"),
        ) {
            let _ = crate::state::index::write_bytes_atomic(&tracking_path, commit_hash.as_bytes());
        }

        if options.set_upstream {
            remote::set_branch_upstream(repo_path, clean_branch, &remote_name)?;
        }

        println!(
            "\n✓ Successfully pushed commit {} to {}/{}",
            &commit_hash[..8.min(commit_hash.len())],
            remote_name,
            clean_branch
        );

        println!("  Remote: {}", origin);
        if options.set_upstream {
            println!("  Upstream: '{}' -> '{}'", clean_branch, remote_name);
        }
    }

    Ok(())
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

fn collect_reachable_objects(repo: &Path, tip: &str) -> Result<BTreeMap<String, Vec<(Kind, u64)>>> {
    let mut walk = crate::fetch::Traversal::default();
    walk.enqueue(Kind::Commit, tip.to_owned())?;
    let mut collected = BTreeMap::<_, Vec<_>>::new();
    while let Some((kind, hashes)) = walk.next_group() {
        for hash in hashes {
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
        assert_eq!(collect_reachable_objects(repo, &tip).unwrap().len(), 258);
        assert!(
            upload_missing(repo, &[(blob, Kind::Blob, 5)], |_| panic!(
                "sent corrupt data"
            ))
            .is_err()
        );
        fs::remove_file(path).unwrap();
        assert!(collect_reachable_objects(repo, &tip).is_err());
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
