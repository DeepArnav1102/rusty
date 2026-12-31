//! `rusty stash`: save, inspect, restore, and remove uncommitted changes.
//!
//! Stashes are stored as an ordered list in `.rusty/stashes.json` (newest
//! first). Each entry records three snapshots relative to the commit that was
//! `HEAD` when the stash was created:
//!
//! * `index_files`    — the staging index at stash time
//! * `worktree_files` — tracked working files and optionally untracked files
//! * `base_commit`    — HEAD at stash time (used for diffing/showing)
//!
//! File contents are stored as ordinary content-addressed blobs in the normal
//! object store, so no new blob format is introduced. Mutating commands take
//! the repository lock and update the stash list atomically.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::cli::StashCommands;
use crate::commit::get_commit;
use crate::diff::binary::{is_binary, summarize};
use crate::diff::differ::{DiffAlgorithm, effective_algorithm, ops_to_file_diff, resolve};
use crate::diff::ir::{DIFF_SCHEMA_VERSION, Diff, FileDiff, FileStatus};
use crate::diff::renderer::{ColorChoice, DiffFormat, build_renderer};
use crate::index::{Index, IndexEntry};
use crate::objects;
use crate::path_check::{safe_join, validate_object_hash};
use crate::repository::Files;
use crate::state::Repository;
use crate::state::index::write_bytes_atomic;
use crate::state::lock::{Mutation, begin};
use crate::state::transaction::Transaction;
use crate::state::worktree::read_blob;
use crate::tree::load_tree_entries;

const STASH_SCHEMA_VERSION: u32 = 1;
const STASH_FILE: &str = "stashes.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StashStore {
    schema_version: u32,
    #[serde(default)]
    pub(crate) stashes: Vec<StashEntry>,
}

impl Default for StashStore {
    fn default() -> Self {
        Self {
            schema_version: STASH_SCHEMA_VERSION,
            stashes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StashEntry {
    #[serde(default)]
    staged_only: bool,
    #[serde(default)]
    kept_index: bool,
    message: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    pub(crate) base_commit: Option<String>,
    #[serde(default)]
    created_at_unix_secs: u64,
    #[serde(default, with = "stash_files")]
    pub(crate) index_files: Files,
    #[serde(default, with = "stash_files")]
    pub(crate) worktree_files: Files,
}

// Keep the original hash-only representation for ordinary files and old stashes.
mod stash_files {
    use super::*;
    use serde::ser::SerializeMap;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SavedFile {
        Plain(String),
        Entry(IndexEntry),
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Files, D::Error> {
        let files = BTreeMap::<String, SavedFile>::deserialize(d)?;
        Ok(files
            .into_iter()
            .map(|(path, file)| {
                let entry = match file {
                    SavedFile::Plain(blob_hash) => IndexEntry {
                        blob_hash,
                        executable: false,
                    },
                    SavedFile::Entry(entry) => entry,
                };
                (path, entry)
            })
            .collect())
    }

    pub fn serialize<S: serde::Serializer>(files: &Files, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(files.len()))?;
        for (path, entry) in files {
            if entry.executable {
                map.serialize_entry(path, entry)?;
            } else {
                map.serialize_entry(path, &entry.blob_hash)?;
            }
        }
        map.end()
    }
}

fn stash_store_path(repo_path: &Path) -> std::path::PathBuf {
    repo_path.join(STASH_FILE)
}

fn load_store(repo_path: &Path) -> Result<StashStore> {
    let path = safe_join(repo_path, STASH_FILE)?;
    let data = match fs::read(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StashStore::default()),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("Failed to read stash list '{}'", path.display()));
        }
    };

    parse_store(&data).with_context(|| format!("Failed to parse stash list '{}'", path.display()))
}

pub(crate) fn parse_store(data: &[u8]) -> Result<StashStore> {
    let store: StashStore = serde_json::from_slice(data)?;

    if store.schema_version != STASH_SCHEMA_VERSION {
        bail!(
            "Unsupported stash list schema {} (expected {})",
            store.schema_version,
            STASH_SCHEMA_VERSION
        );
    }

    for entry in &store.stashes {
        if let Some(hash) = &entry.base_commit {
            validate_object_hash(hash)?;
        }
        for (path, file) in entry.index_files.iter().chain(&entry.worktree_files) {
            crate::path_check::validate_worktree_path(path)?;
            validate_object_hash(&file.blob_hash)?;
        }
    }
    Ok(store)
}

fn save_store(repo_path: &Path, store: &StashStore) -> Result<()> {
    let data = serde_json::to_vec_pretty(store).context("Failed to serialize stash list")?;
    write_bytes_atomic(&stash_store_path(repo_path), &data)
}

fn head_files(repo_path: &Path, base_commit: Option<&str>) -> Result<Files> {
    match base_commit {
        Some(commit_hash) => {
            let commit = get_commit(repo_path, commit_hash)?;
            load_tree_entries(repo_path, &commit.tree)
        }
        None => Ok(BTreeMap::new()),
    }
}

fn store_blob(repo_path: &Path, bytes: &[u8]) -> Result<String> {
    objects::publish(repo_path, "blobs", bytes)
}

/// Capture tracked working-tree files into the blob store.
///
/// Only paths that are tracked (present in HEAD or in the index) are included.
/// Untracked files are intentionally left alone, matching `git stash`.
fn capture_worktree(repo_path: &Path, root: &Path, tracked: &Files) -> Result<Files> {
    let mut files = BTreeMap::new();

    for (rel_path, entry) in tracked {
        let full = safe_join(root, rel_path)?;
        match fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => {
                bail!(
                    "Refusing to stash symlink '{}' (tracked files must be regular files)",
                    rel_path
                );
            }
            Ok(meta) if meta.is_dir() => {
                // A tracked path replaced by a directory on disk is not a file
                // snapshot; record it as absent (the deletion/modification is
                // still captured relative to HEAD/index).
            }
            Ok(meta) if meta.is_file() => {
                let bytes = fs::read(&full)
                    .with_context(|| format!("Failed to read '{}'", full.display()))?;
                let hash = store_blob(repo_path, &bytes)?;
                files.insert(
                    rel_path.clone(),
                    IndexEntry {
                        blob_hash: hash,
                        executable: crate::index::executable(&meta).unwrap_or(entry.executable),
                    },
                );
            }
            Ok(_) => {
                bail!("Refusing to stash special file '{}'", rel_path);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(e) => {
                return Err(e).with_context(|| format!("Failed to inspect '{}'", full.display()));
            }
        }
    }

    Ok(files)
}

fn current_branch_label(repo: &Repository) -> String {
    repo.current_branch_name()
        .ok()
        .flatten()
        .unwrap_or_else(|| "HEAD".to_string())
}

fn default_stash_message(repo_path: &Path, head_commit: Option<&str>) -> String {
    let repo = Repository::from_path(repo_path).ok();
    let branch = repo
        .as_ref()
        .map(current_branch_label)
        .unwrap_or_else(|| "HEAD".to_string());

    match head_commit {
        Some(hash) => match get_commit(repo_path, hash) {
            Ok(commit) => {
                let subject = commit.message.lines().next().unwrap_or("").trim();
                let short = &hash[..8.min(hash.len())];
                if subject.is_empty() {
                    format!("WIP on {}: {}", branch, short)
                } else {
                    format!("WIP on {}: {} {}", branch, short, subject)
                }
            }
            Err(_) => format!("WIP on {}: {}", branch, &hash[..8.min(hash.len())]),
        },
        None => format!("WIP on {}: No commits yet", branch),
    }
}

/// Keep the backup in the regular stash store, atomically with the initial
/// checkout. A crash after reattaching HEAD still leaves a usable stash.
pub(crate) fn checkout_with_autostash(
    p: &Path,
    head: &str,
    target: &Files,
    enabled: bool,
    tx: &mut Transaction<'_>,
) -> Result<Option<String>> {
    if !enabled {
        crate::state::worktree::check_destinations(p, target.keys())?;
        tx.tree(target)?;
        return Ok(None);
    }
    let repo = Repository::from_path(p)?;
    let base = head_files(p, Some(head))?;
    let index = Index::load(p)?.entries;
    for item in index.values() {
        objects::verify(p, "blobs", &item.blob_hash)?;
    }
    let mut tracked = base.clone();
    tracked.extend(index.clone());
    let work = capture_worktree(p, &repo.root, &tracked)?;
    // A cached removal can still have a working copy. It belongs to the
    // backup, even though tx.tree would not find it in the current index.
    for path in tracked.keys() {
        tx.expect_file(path, work.get(path).cloned());
        if !index.contains_key(path) {
            tx.file(path, None);
        }
    }
    for path in target.keys().filter(|path| !tracked.contains_key(*path)) {
        tx.expect_file(path, None);
    }
    crate::state::worktree::check_destinations_with_index(
        p,
        target.keys(),
        &Index { entries: tracked },
    )?;
    tx.tree(target)?;
    if base == index && base == work {
        return Ok(None);
    }
    let entry = StashEntry {
        staged_only: false,
        kept_index: false,
        message: "autostash".into(),
        branch: repo.current_branch_name()?,
        base_commit: Some(head.into()),
        created_at_unix_secs: crate::commit::current_unix_timestamp().unwrap_or_default(),
        index_files: index,
        worktree_files: work,
    };
    let key = objects::hash_bytes(&serde_json::to_vec(&entry)?);
    let mut store = load_store(p)?;
    store.stashes.insert(0, entry);
    tx.json(STASH_FILE, &store)?;
    Ok(Some(key))
}

pub(crate) fn restore_auto(p: &Path, key: Option<&str>) -> Result<()> {
    let Some(key) = key else { return Ok(()) };
    let repo = Repository::from_path(p)?;
    let mut store = load_store(p)?;
    let entry = store.stashes.first().context("Missing autostash")?;
    anyhow::ensure!(
        objects::hash_bytes(&serde_json::to_vec(entry)?) == key,
        "Autostash changed; inspect `rusty stash list`"
    );
    let mut tx = Transaction::new(p, "restore autostash");
    restore_rebased(p, &repo, entry, &mut tx)
        .context("Operation finished but autostash could not be applied; saved as stash@{0}")?;
    store.stashes.remove(0);
    tx.json(STASH_FILE, &store)?;
    tx.commit()
}

fn restore_rebased(
    p: &Path,
    repo: &Repository,
    entry: &StashEntry,
    tx: &mut Transaction<'_>,
) -> Result<()> {
    let mut rebased = entry.clone();
    rebased.base_commit = repo.head_commit()?;
    if entry.base_commit != rebased.base_commit {
        let base = head_files(p, entry.base_commit.as_deref())?;
        let current = head_files(p, rebased.base_commit.as_deref())?;
        // Merge both layers independently. The working version may even
        // undo an edit still present in the staged version.
        for files in [&mut rebased.index_files, &mut rebased.worktree_files] {
            let (index, conflicts) = crate::cherry_pick::combine(p, &base, &current, files)?;
            if let Some(conflict) = conflicts.first() {
                bail!("Conflicting changes in '{}'", conflict.path);
            }
            *files = index.entries;
        }
    }
    restore_entry(p, &repo.root, &rebased, tx)
}

fn push_stash(
    repo_path: &Path,
    custom_message: Option<&str>,
    include_untracked: bool,
    keep_index: bool,
    staged_only: bool,
    paths: &[String],
) -> Result<()> {
    if crate::merge::is_merge_in_progress(repo_path) {
        bail!(
            "Cannot stash while a merge is in progress. Commit the merge or abort it first \
             (rusty merge --abort)."
        );
    }

    let repo = Repository::from_path(repo_path)?;
    let repo_path = repo.rusty_dir.as_path();
    let _lock = begin(repo_path, Mutation::StashPush)?;

    let head_commit = repo.head_commit()?;
    let head = head_files(repo_path, head_commit.as_deref())?;
    let mut index = Index::load(repo_path)?;
    for item in index.entries.values() {
        objects::verify(repo_path, "blobs", &item.blob_hash)?;
    }
    let mut tracked = head.clone();
    tracked.extend(index.entries.clone());
    let mut extra = Vec::new();
    if include_untracked {
        for path in crate::status::collect_status(repo_path, false)?.untracked {
            if !tracked.contains_key(&path) && !crate::clean::protected_untracked(&repo, &path)? {
                extra.push(path);
            }
        }
    }
    let mut selected: BTreeSet<_> = tracked.keys().chain(&extra).cloned().collect();
    if !paths.is_empty() {
        let mut matches = BTreeSet::new();
        for raw in paths {
            anyhow::ensure!(!raw.is_empty(), "Empty pathspec");
            let path = crate::repository::relative_path(&repo, raw)?;
            let prefix = format!("{path}/");
            let mut found = false;
            for name in &selected {
                if path.is_empty() || *name == path || name.starts_with(&prefix) {
                    matches.insert(name.clone());
                    found = true;
                }
            }
            anyhow::ensure!(found, "No matching stash path: {raw}");
        }
        selected = matches;
    }
    if staged_only {
        selected.retain(|path| index.entries.get(path) != head.get(path));
    }
    tracked.retain(|path, _| selected.contains(path));
    extra.retain(|path| selected.contains(path));
    let mut worktree_files = capture_worktree(repo_path, &repo.root, &tracked)?;
    for path in &extra {
        let file = safe_join(&repo.root, path)?;
        let meta = fs::symlink_metadata(&file)?;
        anyhow::ensure!(meta.is_file(), "Expected regular file: {path}");
        worktree_files.insert(
            path.clone(),
            IndexEntry {
                blob_hash: store_blob(repo_path, &fs::read(file)?)?,
                executable: crate::index::executable(&meta).unwrap_or(false),
            },
        );
    }

    // Keep full snapshots for compatibility. Outside the selection both
    // layers match the base, so apply/pop cannot touch those paths.
    let mut saved_index = head.clone();
    for path in &selected {
        if let Some(entry) = index.entries.get(path) {
            saved_index.insert(path.clone(), entry.clone());
        } else {
            saved_index.remove(path);
        }
    }
    worktree_files.extend(
        head.iter()
            .filter(|(path, _)| !selected.contains(*path))
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    let saved_work = if staged_only {
        &saved_index
    } else {
        &worktree_files
    };
    if saved_index == head && *saved_work == head {
        println!("No local changes to save");
        return Ok(());
    }

    let branch = repo.current_branch_name()?;
    let message = match custom_message.map(str::trim).filter(|s| !s.is_empty()) {
        Some(message) => message.to_string(),
        None => default_stash_message(repo_path, head_commit.as_deref()),
    };
    let created_at_unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let entry = StashEntry {
        staged_only,
        kept_index: keep_index,
        message: message.clone(),
        branch: branch.clone(),
        base_commit: head_commit.clone(),
        created_at_unix_secs,
        worktree_files: saved_work.clone(),
        index_files: saved_index,
    };

    let mut store = load_store(repo_path)?;
    store.stashes.insert(0, entry);
    let mut tx = Transaction::new(repo_path, "stash push");
    tx.json(STASH_FILE, &store)?;
    let saved = &store.stashes[0];
    let residual;
    let target = if staged_only {
        residual = merge_staged(repo_path, &saved.index_files, &worktree_files, &head)?;
        // A working edit can exactly undo a staged hunk. In that case
        // reversing the staged patch appears clean but loses the undo.
        let restored = merge_staged(repo_path, &head, &residual, &saved.index_files)?;
        if let Some(path) = selected
            .iter()
            .find(|p| restored.get(*p) != worktree_files.get(*p))
        {
            bail!("Staged and working changes overlap in '{path}'");
        }
        &residual
    } else if keep_index {
        &saved.index_files
    } else {
        &head
    };
    for path in &selected {
        tx.expect_file(path, worktree_files.get(path).cloned());
        if worktree_files.get(path) != target.get(path) {
            tx.file(path, target.get(path));
        }
        if !keep_index {
            if let Some(entry) = head.get(path) {
                index.entries.insert(path.clone(), entry.clone());
            } else {
                index.remove(path);
            }
        }
    }
    if !keep_index {
        tx.index(&index)?;
    }
    tx.commit()?;

    println!("Saved working directory and index state {}", message);
    Ok(())
}

fn merge_staged(p: &Path, base: &Files, work: &Files, target: &Files) -> Result<Files> {
    let (result, conflicts) = crate::cherry_pick::combine(p, base, work, target)?;
    if let Some(c) = conflicts.first() {
        bail!("Staged and working changes overlap in '{}'", c.path);
    }
    Ok(result.entries)
}

fn list_stashes(repo_path: &Path) -> Result<()> {
    let repo = Repository::from_path(repo_path)?;
    let store = load_store(&repo.rusty_dir)?;
    for (index, entry) in store.stashes.iter().enumerate() {
        println!("stash@{{{}}}: {}", index, entry.message);
    }
    Ok(())
}

fn parse_stash_selector(selector: Option<&str>) -> Result<usize> {
    match selector {
        None => Ok(0),
        Some(raw) => {
            let trimmed = raw.trim();
            let number = if let Some(inner) = trimmed
                .strip_prefix("stash@{")
                .and_then(|rest| rest.strip_suffix('}'))
            {
                inner.to_string()
            } else {
                trimmed.to_string()
            };
            number.parse::<usize>().map_err(|_| {
                anyhow::anyhow!(
                    "Invalid stash reference '{}': expected a number or stash@{{N}}",
                    raw
                )
            })
        }
    }
}

fn select_entry<'a>(
    store: &'a StashStore,
    selector: Option<&str>,
    verb: &str,
) -> Result<(usize, &'a StashEntry)> {
    let index = parse_stash_selector(selector)?;
    let entry = store.stashes.get(index).ok_or_else(|| {
        if store.stashes.is_empty() {
            anyhow::anyhow!("No stash entries found; cannot {}", verb)
        } else {
            anyhow::anyhow!(
                "Stash 'stash@{{{}}}' not found (have {} stash{})",
                index,
                store.stashes.len(),
                if store.stashes.len() == 1 { "" } else { "es" }
            )
        }
    })?;
    Ok((index, entry))
}

fn disk_entry(root: &Path, rel_path: &str, fallback: bool) -> Result<Option<IndexEntry>> {
    let full = safe_join(root, rel_path)?;
    match fs::symlink_metadata(&full) {
        Ok(meta) if meta.file_type().is_symlink() => {
            bail!("Refusing to modify symlink '{}'", rel_path);
        }
        Ok(meta) if meta.is_file() => {
            let bytes =
                fs::read(&full).with_context(|| format!("Failed to read '{}'", full.display()))?;
            Ok(Some(IndexEntry {
                blob_hash: objects::hash_bytes(&bytes),
                executable: crate::index::executable(&meta).unwrap_or(fallback),
            }))
        }
        Ok(meta) if meta.is_dir() => Ok(None),
        Ok(_) => bail!("Refusing to modify special file '{}'", rel_path),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| format!("Failed to inspect '{}'", full.display())),
    }
}

fn restore_entry(
    repo_path: &Path,
    root: &Path,
    entry: &StashEntry,
    tx: &mut Transaction<'_>,
) -> Result<()> {
    let base = head_files(repo_path, entry.base_commit.as_deref())?;
    let current_index = Index::load(repo_path)?;

    // Paths whose index or working-tree state the stash changes.
    let index_affected: BTreeSet<String> = base
        .keys()
        .chain(entry.index_files.keys())
        .filter(|path| base.get(*path) != entry.index_files.get(*path))
        .cloned()
        .collect();
    let mut worktree_affected: BTreeSet<String> = base
        .keys()
        .chain(entry.worktree_files.keys())
        .filter(|path| base.get(*path) != entry.worktree_files.get(*path))
        .cloned()
        .collect();
    if entry.kept_index {
        worktree_affected.extend(index_affected.iter().cloned());
    }

    // Preflight both index and worktree before mutating anything. Apply is
    // allowed when a path is still at the stash base or already matches the
    // stash target, but refuses to overwrite unrelated local changes.
    for path in &index_affected {
        let base_hash = base.get(path);
        let target_hash = entry.index_files.get(path);
        let current_hash = current_index.entries.get(path);
        if current_hash != base_hash && current_hash != target_hash {
            bail!(
                "Cannot apply stash: local staged changes to '{}' would be overwritten",
                path
            );
        }
    }

    let merged;
    let target_files = if entry.staged_only {
        let mut tracked = base.clone();
        tracked.extend(entry.index_files.clone());
        tracked.retain(|path, _| worktree_affected.contains(path));
        let work = capture_worktree(repo_path, root, &tracked)?;
        for path in &worktree_affected {
            tx.expect_file(path, work.get(path).cloned());
        }
        merged = merge_staged(repo_path, &base, &work, &entry.index_files)?;
        &merged
    } else {
        &entry.worktree_files
    };
    for path in worktree_affected.iter().filter(|_| !entry.staged_only) {
        let base_hash = base.get(path);
        let target_hash = entry.worktree_files.get(path);
        let current_hash = disk_entry(
            root,
            path,
            current_index
                .entries
                .get(path)
                .is_some_and(|e| e.executable),
        )?;
        let kept = entry.kept_index && current_hash.as_ref() == entry.index_files.get(path);
        if !kept && current_hash.as_ref() != base_hash && current_hash.as_ref() != target_hash {
            bail!(
                "Cannot apply stash: local changes to '{}' would be overwritten",
                path
            );
        }
        tx.expect_file(path, current_hash);
    }

    // Ensure every blob needed by the restore is readable before touching the
    // worktree, so a corrupt/missing object cannot leave a partial apply.
    for path in &worktree_affected {
        if let Some(file) = target_files.get(path) {
            read_blob(repo_path, &file.blob_hash)?;
        }
    }

    for path in &worktree_affected {
        tx.file(path, target_files.get(path));
    }

    let mut updated_index = current_index;
    for path in &index_affected {
        match entry.index_files.get(path) {
            Some(file) => {
                objects::verify(repo_path, "blobs", &file.blob_hash)?;
                updated_index.entries.insert(path.clone(), file.clone());
            }
            None => updated_index.remove(path),
        }
    }
    tx.index(&updated_index)
}

fn stash_branch(p: &Path, name: &str, selector: Option<&str>) -> Result<()> {
    let repo = Repository::from_path(p)?;
    let _lock = begin(p, Mutation::Normal)?;
    let branch = crate::branch::new_ref(p, name)?;
    let mut store = load_store(p)?;
    let (position, entry) = select_entry(&store, selector, "branch")?;
    let base = entry
        .base_commit
        .as_deref()
        .context("Stash has no base commit")?;
    let original = head_files(p, Some(base))?;
    let current = head_files(p, repo.head_commit()?.as_deref())?;
    crate::state::worktree::ensure_clean_working_tree(
        p,
        &current,
        &entry.worktree_files,
        "stash branch",
    )?;
    // A saved staged addition may have been deleted from the working tree.
    // Do not turn a later untracked file into an edit of that staged blob.
    crate::state::worktree::check_destinations(p, entry.index_files.keys())?;
    for item in original.values().chain(entry.index_files.values()) {
        objects::verify(p, "blobs", &item.blob_hash)?;
    }
    let mut tx = Transaction::new(p, "stash branch");
    for path in current.keys().chain(entry.worktree_files.keys()) {
        tx.expect_file(path, current.get(path).cloned());
    }
    tx.tree(&entry.worktree_files)?;
    tx.index(&Index {
        entries: entry.index_files.clone(),
    })?;
    tx.metadata(&branch, base);
    tx.metadata("HEAD", format!("ref: {branch}\n"));
    let mut nav = crate::branch::Navigation::load(p)?;
    if let Some(previous) = repo.current_symbolic_ref()?
        && repo.head_commit()?.is_some()
    {
        nav.previous = Some(previous);
        nav.save(&mut tx)?;
    }
    let base = base.to_owned();
    store.stashes.remove(position);
    tx.json(STASH_FILE, &store)?;
    tx.commit()?;
    println!("Restored stash on branch '{name}'");
    crate::codegraph::on_checkout(p, None, &base, &crate::codegraph::requested_config(p))
}

fn apply_stash(repo_path: &Path, selector: Option<&str>, pop: bool) -> Result<()> {
    let repo = Repository::from_path(repo_path)?;
    let repo_path = repo.rusty_dir.as_path();
    let _lock = begin(repo_path, Mutation::Normal)?;

    let mut store = load_store(repo_path)?;
    let (index, entry) = select_entry(&store, selector, if pop { "pop" } else { "apply" })?;
    let entry = entry.clone();
    let selector_label = format!("stash@{{{}}}", index);

    let mut tx = Transaction::new(repo_path, if pop { "stash pop" } else { "stash apply" });
    restore_entry(repo_path, &repo.root, &entry, &mut tx)?;

    if pop {
        store.stashes.remove(index);
        tx.json(STASH_FILE, &store)?;
    }
    tx.commit()?;
    if pop {
        println!("Dropped {} ({})", selector_label, entry.message);
    } else {
        println!("Applied {} ({})", selector_label, entry.message);
    }

    Ok(())
}

fn drop_stash(repo_path: &Path, selector: Option<&str>) -> Result<()> {
    let repo = Repository::from_path(repo_path)?;
    let repo_path = repo.rusty_dir.as_path();
    let _lock = begin(repo_path, Mutation::Normal)?;

    let mut store = load_store(repo_path)?;
    let (index, message) = {
        let (index, entry) = select_entry(&store, selector, "drop")?;
        (index, entry.message.clone())
    };
    store.stashes.remove(index);
    save_store(repo_path, &store)?;
    println!("Dropped stash@{{{}}} ({})", index, message);
    Ok(())
}

fn clear_stashes(repo_path: &Path) -> Result<()> {
    let repo = Repository::from_path(repo_path)?;
    let repo_path = repo.rusty_dir.as_path();
    let _lock = begin(repo_path, Mutation::Normal)?;

    let mut store = load_store(repo_path)?;
    let count = store.stashes.len();
    store.stashes.clear();
    save_store(repo_path, &store)?;
    if count == 0 {
        println!("No stash entries to clear");
    } else {
        println!(
            "Cleared {} stash entr{}",
            count,
            if count == 1 { "y" } else { "ies" }
        );
    }
    Ok(())
}

fn build_stash_diff(
    repo_path: &Path,
    base: &Files,
    target: &Files,
    from: &str,
    to: &str,
) -> Result<Diff> {
    let mut paths: BTreeSet<String> = base.keys().cloned().collect();
    paths.extend(target.keys().cloned());

    let mut files = Vec::new();
    for path in paths {
        if base.get(&path) == target.get(&path) {
            continue;
        }
        let old_hash = base.get(&path).map(|e| &e.blob_hash);
        let new_hash = target.get(&path).map(|e| &e.blob_hash);

        let old_bytes = old_hash
            .map(|hash| read_blob(repo_path, hash))
            .transpose()?;
        let new_bytes = new_hash
            .map(|hash| read_blob(repo_path, hash))
            .transpose()?;

        let status = match (&old_bytes, &new_bytes) {
            (None, Some(_)) => FileStatus::Added,
            (Some(_), None) => FileStatus::Deleted,
            _ => FileStatus::Modified,
        };

        let mut file = if old_bytes.as_deref().is_some_and(is_binary)
            || new_bytes.as_deref().is_some_and(is_binary)
        {
            FileDiff {
                path: path.clone(),
                status,
                old_mode: None,
                new_mode: None,
                old_hash: old_hash.cloned(),
                new_hash: new_hash.cloned(),
                binary: Some(summarize(&path, old_bytes.as_deref(), new_bytes.as_deref())),
                hunks: Vec::new(),
                added_lines: 0,
                deleted_lines: 0,
                semantic: None,
            }
        } else {
            let old_refs = crate::diff::to_lines(old_bytes.as_deref().unwrap_or_default())?;
            let new_refs = crate::diff::to_lines(new_bytes.as_deref().unwrap_or_default())?;

            let algorithm = effective_algorithm(DiffAlgorithm::Myers, &path, false);
            let differ = resolve(algorithm);
            let ops = differ.diff(&old_refs, &new_refs);
            ops_to_file_diff(
                &path,
                &old_refs,
                &new_refs,
                &ops,
                3,
                old_hash.map(String::as_str),
                new_hash.map(String::as_str),
                status,
            )
        };
        file.set_modes(
            base.get(&path).map(|e| e.executable),
            target.get(&path).map(|e| e.executable),
        );
        files.push(file);
    }

    let total_added = files.iter().map(|f| f.added_lines).sum();
    let total_deleted = files.iter().map(|f| f.deleted_lines).sum();
    let changed_files = files.len();

    Ok(Diff {
        schema_version: DIFF_SCHEMA_VERSION,
        from: Some(from.into()),
        to: Some(to.into()),
        files,
        total_added,
        total_deleted,
        changed_files,
    })
}

fn show_stash(repo_path: &Path, selector: Option<&str>, patch: bool) -> Result<()> {
    let repo = Repository::from_path(repo_path)?;
    let repo_path = repo.rusty_dir.as_path();
    let store = load_store(repo_path)?;
    let (index, entry) = select_entry(&store, selector, "show")?;
    let base = head_files(repo_path, entry.base_commit.as_deref())?;
    let staged = build_stash_diff(repo_path, &base, &entry.index_files, "base", "index")?;
    let working = build_stash_diff(
        repo_path,
        &entry.index_files,
        &entry.worktree_files,
        "index",
        "worktree",
    )?;
    if !patch {
        println!("stash@{{{}}}: {}", index, entry.message);
    }
    if staged.files.is_empty() && working.files.is_empty() && !patch {
        println!("No changes");
    }
    for (label, diff) in [("Staged", staged), ("Working tree", working)] {
        if diff.files.is_empty() {
            continue;
        }
        println!("{label}:");
        if patch {
            build_renderer(DiffFormat::Unified, ColorChoice::Auto)
                .render(&diff, &mut std::io::stdout())?;
        } else {
            summary(&diff);
        }
    }
    Ok(())
}

fn summary(diff: &Diff) {
    for file in &diff.files {
        match &file.binary {
            Some(summary) => {
                let old_size = summary
                    .old_size
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".to_string());
                let new_size = summary
                    .new_size
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "-".to_string());
                println!(
                    " {} | binary ({} -> {} bytes)",
                    file.path, old_size, new_size
                );
            }
            None => {
                println!(
                    " {} | +{} -{}",
                    file.path, file.added_lines, file.deleted_lines
                );
            }
        }
    }
    println!(
        " {} file{} changed, {} insertion{}(+), {} deletion{}(-)",
        diff.changed_files,
        if diff.changed_files == 1 { "" } else { "s" },
        diff.total_added,
        if diff.total_added == 1 { "" } else { "s" },
        diff.total_deleted,
        if diff.total_deleted == 1 { "" } else { "s" }
    );
}

/// Entry point used by `main.rs` for all `rusty stash ...` invocations.
pub fn run_stash(
    repo_path: &Path,
    message: Option<String>,
    command: Option<StashCommands>,
    include_untracked: bool,
    keep_index: bool,
    staged: bool,
) -> Result<()> {
    anyhow::ensure!(
        !(include_untracked || keep_index || staged)
            || matches!(command, None | Some(StashCommands::Push { .. })),
        "--include-untracked, --keep-index and --staged require stash push"
    );
    match command {
        None => push_stash(
            repo_path,
            message.as_deref(),
            include_untracked,
            keep_index,
            staged,
            &[],
        ),
        Some(StashCommands::Branch { name, stash }) => {
            stash_branch(repo_path, &name, stash.as_deref())
        }
        Some(StashCommands::Push {
            paths,
            message: sub_message,
        }) => {
            let msg = sub_message.as_deref().or(message.as_deref());
            anyhow::ensure!(
                !paths.is_empty() || !std::env::args_os().any(|a| a == "--"),
                "Expected paths after --"
            );
            push_stash(
                repo_path,
                msg,
                include_untracked,
                keep_index,
                staged,
                &paths,
            )
        }
        Some(StashCommands::List) => list_stashes(repo_path),
        Some(StashCommands::Pop { stash }) => apply_stash(repo_path, stash.as_deref(), true),
        Some(StashCommands::Apply { stash }) => apply_stash(repo_path, stash.as_deref(), false),
        Some(StashCommands::Drop { stash }) => drop_stash(repo_path, stash.as_deref()),
        Some(StashCommands::Clear) => clear_stashes(repo_path),
        Some(StashCommands::Show { patch, stash }) => {
            show_stash(repo_path, stash.as_deref(), patch)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stash_selectors() {
        assert_eq!(parse_stash_selector(None).unwrap(), 0);
        assert_eq!(parse_stash_selector(Some("stash@{0}")).unwrap(), 0);
        assert_eq!(parse_stash_selector(Some("stash@{2}")).unwrap(), 2);
        assert_eq!(parse_stash_selector(Some("3")).unwrap(), 3);
        assert!(parse_stash_selector(Some("not-a-stash")).is_err());
    }

    #[test]
    fn store_round_trips_newest_first() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join(".rusty");
        fs::create_dir_all(&repo).unwrap();

        let mut store = StashStore::default();
        store.stashes.push(StashEntry {
            staged_only: false,
            kept_index: false,
            message: "first".to_string(),
            branch: Some("main".to_string()),
            base_commit: None,
            created_at_unix_secs: 1,
            index_files: BTreeMap::new(),
            worktree_files: BTreeMap::new(),
        });
        save_store(&repo, &store).unwrap();
        let loaded = load_store(&repo).unwrap();
        assert_eq!(loaded.stashes.len(), 1);
        assert_eq!(loaded.stashes[0].message, "first");
    }
}
