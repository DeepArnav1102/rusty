use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use crate::auth;
use crate::remote;
use crate::tree::Tree;

pub fn push(repo_path: &Path) -> Result<()> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    let origin = remote::get_remote(repo_path, "origin")?;
    let creds = auth::require_auth(&origin)?;

    println!("Authenticated as: {}", creds.email);

    let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
    let head = fs::read_to_string(head_path)?;

    let branch = head
        .strip_prefix("ref: ")
        .context("Invalid HEAD file")?
        .trim();

    crate::state::refs::validate_branch_ref(branch)?;
    let branch_path = crate::path_check::safe_join(repo_path, branch)?;

    if !branch_path.exists() {
        anyhow::bail!("No commits to push. Make a commit with `rusty commit -m \"...\"` first.");
    }

    let commit_hash = fs::read_to_string(branch_path)?;
    let commit_hash = commit_hash.trim();

    if commit_hash.is_empty() {
        anyhow::bail!("No commits to push");
    }

    println!("Scanning and packaging objects for {}...", origin);

    // 1. Gather all local objects reachable from the target commit
    let mut reachable = Vec::new();
    let mut visited = HashSet::new();
    collect_reachable_objects(
        repo_path,
        "commit",
        commit_hash,
        &mut visited,
        &mut reachable,
    )?;

    println!("Total local objects in lineage: {}", reachable.len());

    // 2. N+1 Elimination: Batch query remote for missing objects
    let all_hashes: Vec<String> = reachable.iter().map(|(h, _, _)| h.clone()).collect();
    let batch_check = remote::check_objects_batch(&origin, &all_hashes, &creds)?;

    let missing_hashes: HashSet<String> = batch_check.missing.into_iter().collect();

    println!(
        "Remote status: {} already present, {} to upload",
        batch_check.existing.len(),
        missing_hashes.len()
    );

    // 3. Batch upload only missing objects (chunked into batches of 100)
    let missing_objects: Vec<&(String, &'static str, std::path::PathBuf)> = reachable
        .iter()
        .filter(|(h, _, _)| missing_hashes.contains(h))
        .collect();

    let chunk_size = 100;
    for (chunk_idx, chunk) in missing_objects.chunks(chunk_size).enumerate() {
        let mut payloads = Vec::new();
        for (hash, obj_type, path) in chunk {
            let data_bytes =
                fs::read(path).with_context(|| format!("Cannot read {} {}", obj_type, hash))?;
            payloads.push(remote::BatchObjectPayload {
                object_type: obj_type.to_string(),
                hash: hash.clone(),
                data: data_bytes,
            });
        }

        remote::send_objects_batch(&origin, &payloads, &creds)?;
        let uploaded_so_far = (chunk_idx + 1) * chunk_size;
        let total_missing = missing_objects.len();
        println!(
            "  + batch uploaded {}/{} objects",
            uploaded_so_far.min(total_missing),
            total_missing
        );
    }

    // 4. Update remote branch ref
    remote::update_ref(&origin, branch, commit_hash, &creds)?;

    let clean_branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);

    println!(
        "\n✓ Successfully pushed commit {} to branch '{}'",
        &commit_hash[..8.min(commit_hash.len())],
        clean_branch
    );

    println!("  Remote: {}", origin);
    println!("  View your code on the website repository page.\n");

    Ok(())
}

fn collect_reachable_objects(
    repo_path: &Path,
    object_type: &'static str,
    hash: &str,
    visited: &mut HashSet<String>,
    collected: &mut Vec<(String, &'static str, std::path::PathBuf)>,
) -> Result<()> {
    if !visited.insert(format!("{object_type}:{hash}")) {
        return Ok(());
    }

    let object_dir = match object_type {
        "blob" => "blobs",
        "tree" => "trees",
        "commit" => "commits",
        _ => anyhow::bail!("Unknown object type: {}", object_type),
    };

    crate::objects::verify(repo_path, object_dir, hash)?;
    let object_path =
        crate::path_check::safe_join(repo_path, &format!("objects/{object_dir}/{hash}"))?;

    collected.push((hash.to_string(), object_type, object_path.clone()));

    let data = fs::read(&object_path)?;

    match object_type {
        "commit" => {
            let (commit, _) = crate::commit::parse_commit(&data, hash)?;
            collect_reachable_objects(repo_path, "tree", &commit.tree, visited, collected)?;
            for parent in &commit.parents {
                collect_reachable_objects(repo_path, "commit", parent, visited, collected)?;
            }
        }
        "tree" => {
            let tree: Tree = serde_json::from_slice(&data)?;
            for entry in tree.entries {
                let entry_type = match entry.object_type.as_str() {
                    "blob" => "blob",
                    "tree" => "tree",
                    _ => anyhow::bail!("Invalid tree entry type"),
                };
                collect_reachable_objects(
                    repo_path,
                    entry_type,
                    &entry.object_hash,
                    visited,
                    collected,
                )?;
            }
        }
        _ => {}
    }

    Ok(())
}
