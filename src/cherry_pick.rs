use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::codegraph;
use crate::commit::{
    StoredCommit, current_unix_timestamp, get_commit, get_commit_details, resolve_commit_author,
};
use crate::merge::{self, MergeState};
use crate::objects;
use crate::path_check::{safe_join, validate_object_hash};
use crate::rebase::{
    ensure_clean_working_tree_and_index, is_rebase_in_progress, plan_cherry_pick,
    read_attached_branch_ref,
};
use crate::state::lock::{Mutation, begin};
use crate::state::revision::resolve_revision;
use crate::state::transaction::Transaction;
use crate::tree::{load_tree_files, write_index_tree};

pub fn cherry_pick(
    repo_path: &Path,
    rev: Option<&str>,
    abort: bool,
    continue_pick: bool,
) -> Result<()> {
    if abort && continue_pick {
        bail!("Use either --abort or --continue, not both");
    }
    if abort {
        return merge::merge_abort(repo_path);
    }
    if continue_pick {
        return cherry_pick_continue(repo_path);
    }

    let rev = rev.context("Usage: rusty cherry-pick <commit> | --continue | --abort")?;
    let _lock = begin(repo_path, Mutation::Normal)?;

    if merge::is_merge_in_progress(repo_path) {
        bail!("Merge or cherry-pick already in progress. Commit or abort first.");
    }
    if is_rebase_in_progress(repo_path) {
        bail!("A rebase is in progress. Finish or abort it first.");
    }

    let branch_ref =
        read_attached_branch_ref(repo_path).context("Cannot cherry-pick while HEAD is detached")?;
    crate::state::refs::validate_branch_ref(&branch_ref)?;
    let branch_path = safe_join(repo_path, &branch_ref)?;
    if !branch_path.is_file() {
        bail!("Cannot cherry-pick onto an unborn branch");
    }
    let head_hash = fs::read_to_string(&branch_path)?.trim().to_string();
    validate_object_hash(&head_hash)?;
    ensure_clean_working_tree_and_index(repo_path, &head_hash)?;

    let target_hash = resolve_revision(repo_path, rev)?.commit_id;
    let (target_commit, target_meta) = get_commit_details(repo_path, &target_hash)?;
    if target_commit.parents.len() > 1 {
        bail!("Cannot cherry-pick a merge commit '{}'", &target_hash[..8]);
    }

    let base_files = match target_commit.parents.first() {
        Some(parent) => {
            let parent_commit = get_commit(repo_path, parent)?;
            load_tree_files(repo_path, &parent_commit.tree)?
        }
        None => BTreeMap::new(),
    };
    let head_commit = get_commit(repo_path, &head_hash)?;
    let ours_files = load_tree_files(repo_path, &head_commit.tree)?;
    let theirs_files = load_tree_files(repo_path, &target_commit.tree)?;

    let mut tx = Transaction::new(repo_path, "cherry-pick");
    let outcome = plan_cherry_pick(
        repo_path,
        &mut tx,
        &base_files,
        &ours_files,
        &theirs_files,
        "HEAD",
        &target_hash[..8.min(target_hash.len())],
    )?;

    if outcome.conflicts.is_empty() {
        let new_tree = write_index_tree(repo_path, &outcome.index)?;
        if new_tree == head_commit.tree {
            println!("Nothing to cherry-pick (changes already present on HEAD).");
            return Ok(());
        }

        let stored = StoredCommit {
            tree: new_tree,
            message: target_commit.message.clone(),
            parents: vec![head_hash],
            author: target_meta
                .author
                .or_else(|| resolve_commit_author(repo_path)),
            timestamp: current_unix_timestamp(),
        };
        let data = serde_json::to_vec(&stored)?;
        let new_commit = objects::publish(repo_path, "commits", &data)?;
        tx.metadata(&branch_ref, &new_commit);
        tx.commit()?;

        let config = codegraph::requested_config(repo_path);
        codegraph::on_cherry_pick(repo_path, &new_commit, &config)?;

        println!(
            "Cherry-picked {} -> {}",
            &target_hash[..8.min(target_hash.len())],
            &new_commit[..8.min(new_commit.len())]
        );
        return Ok(());
    }

    let conflict_paths: Vec<String> = outcome.conflicts.iter().map(|c| c.path.clone()).collect();
    let merge_state = MergeState {
        merge_head: target_hash.clone(),
        conflicts: outcome.conflicts.clone(),
    };
    tx.metadata("MERGE_HEAD", &target_hash);
    tx.json("MERGE_STATE", &merge_state)?;
    tx.commit()?;

    let changed = codegraph::changed_paths(&ours_files, &theirs_files, &conflict_paths);
    let config = codegraph::requested_config(repo_path);
    codegraph::on_merge_applied(repo_path, None, &changed, &config)?;

    println!(
        "\nCherry-pick stopped at {} due to {} conflict(s):",
        &target_hash[..8.min(target_hash.len())],
        outcome.conflicts.len()
    );
    for conflict in &outcome.conflicts {
        println!("  CONFLICT ({}): {}", conflict.kind, conflict.path);
    }
    println!(
        "\nResolve conflicts, stage with 'rusty add <files>', then run 'rusty cherry-pick --continue'\n\
         (or 'rusty cherry-pick --abort')."
    );
    Ok(())
}

fn cherry_pick_continue(repo_path: &Path) -> Result<()> {
    let _lock = begin(repo_path, Mutation::Commit)?;
    let merge_head =
        crate::merge::read_merge_head(repo_path)?.context("No cherry-pick in progress")?;
    let state = MergeState::load(repo_path)?.context("Missing MERGE_STATE for cherry-pick")?;
    if state.has_unresolved_conflicts() {
        bail!(
            "Unresolved conflicts remain. Stage resolved files with 'rusty add' before continuing."
        );
    }

    let branch_ref = read_attached_branch_ref(repo_path)?;
    crate::state::refs::validate_branch_ref(&branch_ref)?;
    let branch_path = safe_join(repo_path, &branch_ref)?;
    let head_hash = fs::read_to_string(&branch_path)?.trim().to_string();
    validate_object_hash(&head_hash)?;

    let (target_commit, target_meta) = get_commit_details(repo_path, &merge_head)?;
    let new_tree = crate::tree::write_tree(repo_path)?;
    let stored = StoredCommit {
        tree: new_tree,
        message: target_commit.message,
        parents: vec![head_hash],
        author: target_meta
            .author
            .or_else(|| resolve_commit_author(repo_path)),
        timestamp: current_unix_timestamp(),
    };
    let data = serde_json::to_vec(&stored)?;
    let new_commit = objects::publish(repo_path, "commits", &data)?;

    let mut tx = Transaction::new(repo_path, "cherry-pick continue");
    tx.metadata(&branch_ref, &new_commit);
    tx.remove("MERGE_HEAD");
    tx.remove("MERGE_STATE");
    tx.commit()?;

    let config = codegraph::requested_config(repo_path);
    codegraph::on_cherry_pick(repo_path, &new_commit, &config)?;

    println!(
        "Finished cherry-pick -> {}",
        &new_commit[..8.min(new_commit.len())]
    );
    Ok(())
}
