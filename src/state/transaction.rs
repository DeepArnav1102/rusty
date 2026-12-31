//! Undo journal for multi-file VCS mutations. The caller holds RepoLock from
//! planning through commit. Immutable objects are published before the journal;
//! only mutable paths need before-images. Unlinking active.json commits a step.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::Repository;
use super::index::{
    fsync_dir_best_effort, parse_index_bytes, read_index_bytes, serialize_index, write_bytes_atomic,
};
use super::refs::validate_branch_ref;
use super::worktree;
use crate::index::{Index, IndexEntry};
use crate::objects::hash_bytes;
use crate::path_check::{safe_join, validate_object_hash};
use crate::repository::Files;

pub const ACTIVE: &str = "transactions/active.json";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
enum Target {
    File(String),
    Metadata(String),
}

impl Target {
    // File/directory swaps are permitted only inside a single namespace.
    fn subtree<'a>(&'a self, repo: &'a Repository) -> Option<(&'a Path, &'a str)> {
        match self {
            Self::File(name) => Some((&repo.root, name)),
            Self::Metadata(name) if name.starts_with("refs/remotes/") => {
                Some((&repo.rusty_dir, name))
            }
            _ => None,
        }
    }
    fn sibling(&self, name: String) -> Self {
        match self {
            Self::File(_) => Self::File(name),
            Self::Metadata(_) => Self::Metadata(name),
        }
    }
    fn path(&self, repo: &Repository) -> Result<PathBuf> {
        match self {
            Self::File(path) => safe_join(&repo.root, path),
            Self::Metadata(name) => {
                match name.as_str() {
                    "HEAD"
                    | "index"
                    | "MERGE_HEAD"
                    | "MERGE_STATE"
                    | "REBASE_STATE"
                    | "stashes.json"
                    | "BISECT_STATE"
                    | "REPLAY_STATE"
                    | "navigation.json"
                    | "config"
                    | "shallow"
                    | "ledger/refs.jsonl"
                    | "ledger/reflog-expiry" => {}
                    _ if name.starts_with("refs/remotes/") => {
                        crate::path_check::validate_ref_path(name)?
                    }
                    _ if name.starts_with("refs/tags/") => {
                        crate::repository::check_ref_name(&name["refs/tags/".len()..])?
                    }
                    _ => validate_branch_ref(name)?,
                }
                safe_join(&repo.rusty_dir, name)
            }
        }
    }
}

enum Content {
    Blob(IndexEntry),
    Bytes(Vec<u8>, Option<bool>),
    Absent,
}

impl Content {
    fn digest(&self) -> Option<String> {
        match self {
            Self::Blob(entry) => Some(entry.blob_hash.clone()),
            Self::Bytes(bytes, _) => Some(hash_bytes(bytes)),
            Self::Absent => None,
        }
    }

    fn executable(&self) -> Option<bool> {
        match self {
            Self::Blob(entry) => Some(entry.executable),
            Self::Bytes(_, x) => *x,
            Self::Absent => None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Change {
    target: Target,
    before: Option<String>,
    after: Option<String>,
    mode: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    executable: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    version: u32,
    command: String,
    id: String,
    changes: Vec<Change>,
}

pub struct Transaction<'a> {
    path: &'a Path,
    command: &'static str,
    changes: BTreeMap<Target, Content>,
    moved: BTreeMap<String, String>,
    allowed_inputs: BTreeMap<Target, Vec<Option<IndexEntry>>>,
}

impl<'a> Transaction<'a> {
    pub fn new(path: &'a Path, command: &'static str) -> Self {
        Self {
            path,
            command,
            changes: BTreeMap::new(),
            moved: BTreeMap::new(),
            allowed_inputs: BTreeMap::new(),
        }
    }

    pub fn metadata(&mut self, name: &str, bytes: impl AsRef<[u8]>) {
        self.changes.insert(
            Target::Metadata(name.into()),
            Content::Bytes(bytes.as_ref().to_vec(), None),
        );
    }

    pub fn json(&mut self, name: &str, value: &impl Serialize) -> Result<()> {
        self.metadata(name, serde_json::to_vec_pretty(value)?);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) {
        self.changes
            .insert(Target::Metadata(name.into()), Content::Absent);
    }

    pub fn file(&mut self, path: &str, blob: Option<&IndexEntry>) {
        self.changes.insert(
            Target::File(path.into()),
            blob.cloned().map_or(Content::Absent, Content::Blob),
        );
    }

    /// Recheck content and executability when capturing the undo image.
    /// Editors do not participate in the repository lock. None requires
    /// that the destination is still absent.
    pub fn expect_file(&mut self, path: &str, expected: Option<IndexEntry>) {
        self.allowed_inputs
            .insert(Target::File(path.into()), vec![expected]);
    }

    pub fn remove_tracked(&mut self, path: &str, expected: Option<&IndexEntry>) {
        if let Some(entry) = expected {
            self.expect_file(path, Some(entry.clone()));
        }
        self.file(path, None);
    }

    pub fn bytes(&mut self, path: &str, bytes: Vec<u8>) {
        let target = Target::File(path.into());
        let executable = self.changes.get(&target).and_then(Content::executable);
        self.changes
            .insert(target, Content::Bytes(bytes, executable));
    }

    pub fn move_file(&mut self, from: &str, to: &str, data: Vec<u8>, executable: bool) {
        self.expect_file(
            from,
            Some(IndexEntry {
                blob_hash: hash_bytes(&data),
                executable,
            }),
        );
        self.file(from, None);
        self.changes.insert(
            Target::File(to.into()),
            Content::Bytes(data, Some(executable)),
        );
        self.moved.insert(to.into(), from.into());
    }

    pub fn index(&mut self, index: &Index) -> Result<()> {
        index.validate()?;
        self.metadata("index", serialize_index(index)?);
        Ok(())
    }

    /// Replace a tracked snapshot. Conflict markers may override individual
    /// worktree writes afterwards without changing their staged versions.
    pub fn tree(&mut self, files: &Files) -> Result<Index> {
        let next = Index {
            entries: files.clone(),
        };
        for path in Index::load(self.path)?.entries.keys() {
            if !files.contains_key(path) {
                self.file(path, None);
            }
        }
        for (path, entry) in files {
            self.file(path, Some(entry));
        }
        self.index(&next)?;
        Ok(next)
    }

    /// Undo only the difference between the operation's output and its target.
    /// Never infer ownership from today's index: `add .` can include unrelated
    /// files, and a staged edit can differ from both HEAD and the working file.
    pub fn restore_operation(
        &mut self,
        expected: &Files,
        markers: &BTreeMap<String, Vec<u8>>,
        target: &Files,
    ) -> Result<()> {
        let raw = read_index_bytes(self.path)?.context("Missing index during recovery")?;
        let mut index = parse_index_bytes(&raw)?;
        index.validate()?;
        self.allowed_inputs.insert(
            Target::Metadata("index".into()),
            vec![Some(IndexEntry {
                blob_hash: hash_bytes(&raw),
                executable: false,
            })],
        );
        let paths: BTreeSet<_> = expected.keys().chain(target.keys()).collect();
        for path in paths {
            let before = expected.get(path);
            let after = target.get(path);
            if before == after && !markers.contains_key(path) {
                continue;
            }
            // The user may have staged the generated conflict file verbatim
            // or already restored the target. Neither represents new content.
            let mut allowed = vec![before.cloned(), after.cloned()];
            if let Some(bytes) = markers.get(path) {
                allowed.push(Some(IndexEntry {
                    blob_hash: hash_bytes(bytes),
                    executable: before.is_some_and(|e| e.executable),
                }));
            }
            let staged = index.entries.get(path).cloned();
            ensure!(
                allowed.contains(&staged),
                "Cannot {}: staged changes in '{path}' would be lost. Save them before retrying.",
                self.command
            );
            self.allowed_inputs
                .insert(Target::File(path.clone()), allowed);
            self.file(path, after);
            if let Some(entry) = after {
                index.entries.insert(path.clone(), entry.clone());
            } else {
                index.remove(path);
            }
        }
        self.index(&index)
    }

    fn prepare(&self, repo: &Repository) -> Result<Journal> {
        let active = safe_join(&repo.rusty_dir, ACTIVE)?;
        ensure!(
            !active.try_exists()?,
            "Recovery required before starting {}",
            self.command
        );
        let parent = active.parent().context("Invalid journal path")?;
        fs::create_dir_all(parent)?;
        fsync_dir_best_effort(&repo.rusty_dir);
        let backup = tempfile::Builder::new()
            .prefix("undo-")
            .tempdir_in(parent)?;
        let mut journal = Journal {
            version: 1,
            command: self.command.into(),
            id: backup
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            changes: Vec::new(),
        };
        for (target, content) in &self.changes {
            let path = target.path(repo)?;
            if let Content::Blob(entry) = content {
                crate::objects::verify(&repo.rusty_dir, "blobs", &entry.blob_hash)?;
            }
            // A tracked subtree will disappear as its last file is removed.
            // Back up each child separately, never recursively delete a directory.
            let original = if let Some((root, name)) = target.subtree(repo)
                && path.is_dir()
                && !matches!(content, Content::Absent)
            {
                let children = worktree::list_files_under(root, name)?;
                ensure!(
                    !children.is_empty()
                        && children.into_iter().all(|child| matches!(
                            self.changes.get(&target.sibling(child)),
                            Some(Content::Absent)
                        )),
                    "Cannot replace untracked directory contents at '{name}'"
                );
                None
            } else {
                current(&path)?.map(|bytes| (hash_bytes(&bytes), bytes))
            };
            let mode = if original.is_some() && matches!(target, Target::File(_)) {
                worktree::file_mode(&fs::symlink_metadata(&path)?)
            } else {
                None
            };
            let executable = content.executable();
            if let Some(allowed) = self.allowed_inputs.get(target) {
                let observed = original.as_ref().map(|(hash, _)| hash);
                ensure!(
                    allowed.iter().any(|entry| {
                        entry.as_ref().map(|e| &e.blob_hash) == observed
                            && mode.is_none_or(|m| {
                                entry
                                    .as_ref()
                                    .is_some_and(|e| e.executable == (m & 0o100 != 0))
                            })
                    }),
                    "Cannot {}: local changes in '{}' would be lost. Save them before retrying.",
                    self.command,
                    path.display()
                );
            }
            let before = match original {
                Some((hash, bytes)) => {
                    if content.digest().as_ref() == Some(&hash)
                        && executable
                            .zip(mode)
                            .is_none_or(|(x, m)| x == (m & 0o100 != 0))
                    {
                        continue;
                    }
                    write_bytes_atomic(&backup.path().join(&hash), &bytes)?;
                    Some(hash)
                }
                None if matches!(content, Content::Absent) => continue,
                None => None,
            };
            journal.changes.push(Change {
                target: target.clone(),
                before,
                after: content.digest(),
                mode,
                executable,
            });
        }
        // Remove tracked files before creating descendants; publish metadata last.
        journal
            .changes
            .sort_by_key(|c| (matches!(c.target, Target::Metadata(_)), c.after.is_some()));
        if !journal.changes.is_empty() {
            let data = serde_json::to_vec(&journal)?;
            // Before publishing, disarm TempDir's recursive cleanup. A crash here
            // can only leave an orphan backup, never a journal without its data.
            let _ = backup.keep();
            fsync_dir_best_effort(parent);
            write_bytes_atomic(&active, &data)?;
        }
        Ok(journal)
    }

    fn apply(&self, repo: &Repository, journal: &Journal) -> Result<()> {
        for change in &journal.changes {
            let path = change.target.path(repo)?;
            ensure!(
                current(&path)?.as_deref().map(hash_bytes) == change.before
                    && (change.before.is_none()
                        || change.mode.is_none()
                        || worktree::file_mode(&fs::symlink_metadata(&path)?) == change.mode),
                "Destination changed during {}: {}",
                self.command,
                path.display()
            );
            let bytes = match &self.changes[&change.target] {
                Content::Blob(entry) => {
                    Some(worktree::read_blob(&repo.rusty_dir, &entry.blob_hash)?)
                }
                Content::Bytes(bytes, _) => Some(bytes.clone()),
                Content::Absent => None,
            };
            ensure!(
                bytes.as_deref().map(hash_bytes) == change.after,
                "Content changed during {}",
                self.command
            );
            // Keep destination permissions in the rollback journal, but apply
            // the source's permissions when moving a file.
            if let Target::File(to) = &change.target
                && let Some(from) = self.moved.get(to)
            {
                let mut moved = change.clone();
                moved.mode = journal
                    .changes
                    .iter()
                    .find(|c| c.target == Target::File(from.clone()))
                    .context("Missing move source")?
                    .mode;
                replace(repo, &moved, bytes.as_deref(), change.executable)?;
            } else {
                replace(repo, change, bytes.as_deref(), change.executable)?;
            }
        }
        Ok(())
    }

    pub fn commit(self) -> Result<()> {
        let repo = Repository::from_path(self.path)?;
        let journal = self.prepare(&repo)?;
        if journal.changes.is_empty() {
            return Ok(());
        }
        if let Err(error) = self.apply(&repo, &journal) {
            if let Err(undo) = journal.rollback(&repo) {
                bail!("{error:#}; recovery stopped: {undo:#}. Run `rusty recover operation`");
            }
            return Err(error.context("Operation rolled back"));
        }
        journal.finish(&repo)?;
        if let Err(err) = self.record_refs(&repo, &journal) {
            eprintln!("warning: could not append reflog: {err}");
        }
        Ok(())
    }

    fn record_refs(&self, repo: &Repository, journal: &Journal) -> Result<()> {
        use std::io::Write;
        for change in &journal.changes {
            let Target::Metadata(name) = &change.target else {
                continue;
            };
            if name != "HEAD" && !name.starts_with("refs/heads/") {
                continue;
            }
            let path = safe_join(&repo.rusty_dir, "ledger/refs.jsonl")?;
            fs::create_dir_all(path.parent().unwrap())?;
            // Use the committed ref update. Reading a removed ref would fail
            // and suppress subsequent events, e.g. the destination of a rename.
            let value = match &self.changes[&change.target] {
                Content::Bytes(bytes, _) => std::str::from_utf8(bytes)?.trim(),
                Content::Absent => "(deleted)",
                Content::Blob(_) => unreachable!("refs are metadata"),
            };
            let mut event = format!("{} {name}: {value}", self.command);
            // A symbolic target may move or disappear before reflog lookup.
            if name == "HEAD" && value.starts_with("ref: ") {
                let id = repo.head_commit()?;
                event.push_str(&format!(" [{}]", id.as_deref().unwrap_or("unborn")));
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos();
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            writeln!(file, "{}", serde_json::to_string(&(now, event))?)?;
        }
        Ok(())
    }
}

fn current(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(fs::read(path)?)),
        Ok(_) => bail!("Expected regular file: {}", path.display()),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

fn replace(
    repo: &Repository,
    change: &Change,
    bytes: Option<&[u8]>,
    executable: Option<bool>,
) -> Result<()> {
    let path = change.target.path(repo)?;
    match (&change.target, bytes) {
        (Target::File(name), Some(data)) => worktree::write_bytes_to_worktree(
            &repo.root,
            name,
            data,
            "transaction",
            change.mode,
            executable,
        ),
        (Target::Metadata(_), Some(data)) => write_bytes_atomic(&path, data),
        (_, None) => {
            fs::remove_file(&path)?;
            if let Some(parent) = path.parent() {
                fsync_dir_best_effort(parent);
            }
            match &change.target {
                Target::File(name) => worktree::prune_empty_parents(&repo.root, name),
                Target::Metadata(name) if name.starts_with("refs/remotes/") => {
                    worktree::prune_empty_parents(
                        &repo.rusty_dir.join("refs/remotes"),
                        &name["refs/remotes/".len()..],
                    );
                }
                Target::Metadata(name) if name.starts_with("refs/heads/") => {
                    super::refs::prune_empty_ref_dirs(repo, &path);
                }
                _ => {}
            }
            Ok(())
        }
    }
}

impl Journal {
    fn load(repo: &Repository) -> Result<Option<Self>> {
        let path = safe_join(&repo.rusty_dir, ACTIVE)?;
        let Some(data) = current(&path)? else {
            return Ok(None);
        };
        let journal: Self = serde_json::from_slice(&data).context("Invalid transaction journal")?;
        ensure!(
            journal.version == 1 && !journal.changes.is_empty(),
            "Invalid journal version or empty changes"
        );
        ensure!(
            journal.id.starts_with("undo-") && journal.id.len() > 5,
            "Invalid backup directory"
        );
        crate::path_check::validate_component(&journal.id)?;
        ensure!(
            safe_join(&repo.rusty_dir, &format!("transactions/{}", journal.id))?.is_dir(),
            "Missing transaction backup directory"
        );
        let mut seen = BTreeSet::new();
        for change in &journal.changes {
            change.target.path(repo)?;
            let mode_change = matches!(change.target, Target::File(_))
                && change.before.is_some()
                && change
                    .executable
                    .zip(change.mode)
                    .is_some_and(|(x, m)| x != (m & 0o100 != 0));
            ensure!(
                seen.insert(&change.target) && (change.before != change.after || mode_change),
                "Duplicate or invalid journal entry"
            );
            ensure!(change.mode.is_none_or(|m| m <= 0o7777), "Invalid file mode");
            for hash in change.before.iter().chain(&change.after) {
                validate_object_hash(hash)?;
            }
        }
        Ok(Some(journal))
    }

    fn original(&self, repo: &Repository, change: &Change) -> Result<Option<Vec<u8>>> {
        let Some(hash) = &change.before else {
            return Ok(None);
        };
        let path = safe_join(&repo.rusty_dir, &format!("transactions/{}/{hash}", self.id))?;
        let data = current(&path)?.context("Missing transaction backup")?;
        ensure!(
            hash_bytes(&data) == *hash,
            "Corrupt transaction backup {}",
            path.display()
        );
        Ok(Some(data))
    }

    fn rollback(&self, repo: &Repository) -> Result<()> {
        // Check every backup and destination before the first destructive write.
        let mut restore = Vec::new();
        for change in &self.changes {
            self.original(repo, change)?;
            let path = change.target.path(repo)?;
            if let Some((root, name)) = change.target.subtree(repo)
                && path.is_dir()
                && change.before.is_none()
            {
                let prefix = format!("{name}/");
                ensure!(
                    self.changes.iter().any(
                        |c| matches!(c.target.subtree(repo),Some((r,p)) if r == root && p.starts_with(&prefix))
                            && c.after.is_none()
                            && c.before.is_some()
                    ),
                    "Unexpected directory at {name}"
                );
                // The replacement file hasn't been written, or was already
                // undone. Descendant changes are verified individually.
                continue;
            }
            if let Some((root, name)) = change.target.subtree(repo)
                && path.is_dir()
                && change.after.is_none()
            {
                let prefix = format!("{name}/");
                let children: BTreeSet<_> = self
                    .changes
                    .iter()
                    .filter_map(|c| match c.target.subtree(repo) {
                        Some((r, p))
                            if r == root && p.starts_with(&prefix) && c.before.is_none() =>
                        {
                            Some(p)
                        }
                        _ => None,
                    })
                    .collect();
                ensure!(
                    !children.is_empty()
                        && worktree::list_files_under(root, name)?
                            .iter()
                            .all(|p| children.contains(p.as_str())),
                    "Unexpected directory contents at {name}"
                );
                restore.push(change);
                continue;
            }
            let hash = current(&path)?.as_deref().map(hash_bytes);
            let mode = if hash.is_some() && matches!(change.target, Target::File(_)) {
                worktree::file_mode(&fs::symlink_metadata(&path)?)
            } else {
                None
            };
            if hash == change.before && (hash.is_none() || mode == change.mode) {
                continue;
            }
            let mode_matches = match (change.mode, change.executable, mode) {
                (Some(old), Some(x), Some(now)) => worktree::tracked_mode(old, x) == now,
                (None, Some(x), Some(now)) => x == (now & 0o100 != 0),
                _ => true,
            };
            ensure!(
                hash == change.after && mode_matches,
                "Intervening edit at {}; leaving journal and files intact",
                path.display()
            );
            restore.push(change);
        }
        for change in restore.into_iter().rev() {
            replace(repo, change, self.original(repo, change)?.as_deref(), None)?;
        }
        self.finish(repo)
    }

    fn finish(&self, repo: &Repository) -> Result<()> {
        let active = safe_join(&repo.rusty_dir, ACTIVE)?;
        fs::remove_file(&active)
            .context("Could not commit transaction; run `rusty recover operation`")?;
        fsync_dir_best_effort(active.parent().unwrap());
        // Only discard known backups. Never recursively delete a journal-supplied path.
        if let Ok(dir) = safe_join(&repo.rusty_dir, &format!("transactions/{}", self.id)) {
            for hash in self.changes.iter().filter_map(|c| c.before.as_ref()) {
                let _ = fs::remove_file(dir.join(hash));
            }
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }
}

pub fn recover(repo: &Repository) -> Result<()> {
    let _lock = repo.lock_for_recovery()?;
    ensure!(
        !safe_join(&repo.rusty_dir, "operations/active.json")?.try_exists()?,
        "An interrupted reset requires reset recovery first"
    );
    let journal = Journal::load(repo)?.context("No interrupted operation")?;
    journal.rollback(repo)?;
    println!("Rolled back interrupted {}.", journal.command);
    Ok(())
}

/// Recovery depends on the objects referenced by the previous metadata too.
pub fn visit_backups(
    repo: &Repository,
    mut visit: impl FnMut(&str, &[u8]) -> Result<()>,
) -> Result<()> {
    if let Some(journal) = Journal::load(repo)? {
        for change in &journal.changes {
            if let Some(data) = journal.original(repo, change)?
                && let Target::Metadata(name) = &change.target
            {
                visit(name, &data)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Repository) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".rusty");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(dir.path().join("old"), b"before").unwrap();
        (dir, Repository::from_path(&path).unwrap())
    }

    #[test]
    fn reflog_keeps_both_sides_of_a_branch_move_and_deletion() {
        let (_dir, repo) = fixture();
        let _lock = repo.lock().unwrap();
        let path = &repo.rusty_dir;
        let tip = "b".repeat(64);
        write_bytes_atomic(&path.join("refs/heads/old"), tip.as_bytes()).unwrap();
        let mut tx = Transaction::new(path, "branch rename");
        tx.remove("refs/heads/old");
        tx.metadata("refs/heads/new", &tip);
        tx.commit().unwrap();
        let mut tx = Transaction::new(path, "branch delete");
        tx.remove("refs/heads/new");
        tx.commit().unwrap();
        let log = fs::read_to_string(path.join("ledger/refs.jsonl")).unwrap();
        let events: Vec<_> = log
            .lines()
            .map(|line| serde_json::from_str::<(u128, String)>(line).unwrap().1)
            .collect();
        assert_eq!(
            events,
            [
                "branch rename refs/heads/old: (deleted)".to_string(),
                format!("branch rename refs/heads/new: {tip}"),
                "branch delete refs/heads/new: (deleted)".to_string(),
            ]
        );
    }

    #[test]
    fn interrupted_tracking_ref_swaps_restore_both_shapes() {
        let parent = "refs/remotes/team/release";
        let child = "refs/remotes/team/release/v1";
        for (old, new) in [(parent, child), (child, parent)] {
            for count in 0..=2 {
                let (_dir, repo) = fixture();
                let lock = repo.lock().unwrap();
                let p = &repo.rusty_dir;
                write_bytes_atomic(&p.join(old), b"old").unwrap();
                let mut tx = Transaction::new(p, "fetch refs");
                tx.remove(old);
                tx.metadata(new, "new");
                let mut journal = tx.prepare(&repo).unwrap();
                journal.changes.truncate(count);
                tx.apply(&repo, &journal).unwrap();
                drop(lock);
                recover(&repo).unwrap();
                assert_eq!(fs::read(p.join(old)).unwrap(), b"old");
                assert!(!p.join(new).is_file());
            }
        }
    }

    #[test]
    fn interrupted_branch_rename_restores_source_head_and_nested_directories() {
        for count in 1..=3 {
            let (_dir, repo) = fixture();
            let lock = repo.lock().unwrap();
            let p = &repo.rusty_dir;
            let tip = "b".repeat(64);
            write_bytes_atomic(&p.join("refs/heads/team/old"), tip.as_bytes()).unwrap();
            fs::write(p.join("HEAD"), "ref: refs/heads/team/old\n").unwrap();
            let mut tx = Transaction::new(p, "branch rename");
            tx.remove("refs/heads/team/old");
            tx.metadata("refs/heads/group/new", &tip);
            tx.metadata("HEAD", "ref: refs/heads/group/new\n");
            let mut journal = tx.prepare(&repo).unwrap();
            journal.changes.truncate(count);
            tx.apply(&repo, &journal).unwrap();
            drop(lock);
            recover(&repo).unwrap();
            assert_eq!(
                repo.current_branch_name().unwrap().as_deref(),
                Some("team/old")
            );
            assert_eq!(repo.head_commit().unwrap(), Some(tip));
            assert!(!p.join("refs/heads/group").exists());
            assert!(!p.join("ledger/refs.jsonl").exists());
        }
    }

    #[test]
    fn checkout_does_not_overwrite_an_untracked_file_created_after_validation() {
        let (_dir, repo) = fixture();
        let _lock = repo.lock().unwrap();
        let p = &repo.rusty_dir;
        let mut tx = Transaction::new(p, "checkout");
        tx.expect_file("new", None);
        tx.bytes("new", b"incoming".to_vec());
        tx.metadata("HEAD", "ref: refs/heads/topic\n");
        fs::write(repo.root.join("new"), "private").unwrap();
        assert!(
            tx.commit()
                .unwrap_err()
                .to_string()
                .contains("local changes")
        );
        assert_eq!(fs::read(repo.root.join("new")).unwrap(), b"private");
        assert_eq!(repo.current_branch_name().unwrap().as_deref(), Some("main"));
        assert!(!p.join(ACTIVE).exists());
    }

    #[test]
    fn rm_rejects_edits_between_selection_and_backup() {
        let (_dir, repo) = fixture();
        let _lock = repo.lock().unwrap();
        let p = &repo.rusty_dir;
        let mut index = Index::new();
        index.add("old".into(), hash_bytes(b"before"));
        index.save(p).unwrap();
        let mut tx = Transaction::new(p, "rm");
        tx.remove_tracked("old", index.entries.get("old"));
        tx.index(&Index::new()).unwrap();
        fs::write(repo.root.join("old"), "edited").unwrap();
        assert!(
            tx.commit()
                .unwrap_err()
                .to_string()
                .contains("local changes")
        );
        assert_eq!(fs::read(repo.root.join("old")).unwrap(), b"edited");
        assert_eq!(Index::load(p).unwrap().entries, index.entries);
        assert!(!p.join(ACTIVE).exists());
    }

    #[test]
    fn recovery_rechecks_index_and_worktree_before_journaling() {
        for edit_index in [true, false] {
            let (_dir, repo) = fixture();
            let path = &repo.rusty_dir;
            let _lock = repo.lock().unwrap();
            let mut index = Index::new();
            index.add("old".into(), hash_bytes(b"before"));
            index.save(path).unwrap();
            let expected = index.entries.clone();
            let mut tx = Transaction::new(path, "merge abort");
            tx.restore_operation(&expected, &BTreeMap::new(), &Files::new())
                .unwrap();
            tx.remove("MERGE_HEAD");
            fs::write(path.join("MERGE_HEAD"), "pending").unwrap();
            if edit_index {
                index.add("draft".into(), hash_bytes(b"new"));
                index.save(path).unwrap();
            } else {
                fs::write(repo.root.join("old"), "edited").unwrap();
            }
            let before = fs::read(path.join("index")).unwrap();
            assert!(
                tx.commit()
                    .unwrap_err()
                    .to_string()
                    .contains("local changes")
            );
            assert_eq!(fs::read(path.join("index")).unwrap(), before);
            assert_eq!(
                fs::read_to_string(repo.root.join("old")).unwrap(),
                if edit_index { "before" } else { "edited" }
            );
            assert!(path.join("MERGE_HEAD").exists());
            assert!(!path.join(ACTIVE).exists());
        }
    }

    #[test]
    #[cfg(unix)]
    fn recover_interrupted_mode_only_checkout() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, repo) = fixture();
        let file = repo.root.join("old");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let path = &repo.rusty_dir;
        let blob_hash = crate::objects::publish(path, "blobs", b"before").unwrap();
        let lock = repo.lock().unwrap();
        let mut tx = Transaction::new(path, "checkout");
        tx.file(
            "old",
            Some(&IndexEntry {
                blob_hash,
                executable: true,
            }),
        );
        let journal = tx.prepare(&repo).unwrap();
        tx.apply(&repo, &journal).unwrap();
        drop(lock);
        let mode = || fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o750);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(recover(&repo).is_err());
        assert_eq!(mode(), 0o700);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        recover(&repo).unwrap();
        assert_eq!(mode(), 0o640);
        assert_eq!(fs::read(file).unwrap(), b"before");
    }

    #[test]
    fn recover_directory_to_file_at_every_write_boundary() {
        for count in 0..=3 {
            let (_dir, repo) = fixture();
            let p = &repo.rusty_dir;
            let lock = repo.lock().unwrap();
            fs::create_dir_all(repo.root.join("dir/sub")).unwrap();
            fs::write(repo.root.join("dir/a"), "a").unwrap();
            fs::write(repo.root.join("dir/sub/b"), "b").unwrap();
            let mut tx = Transaction::new(p, "checkout");
            tx.file("dir/a", None);
            tx.file("dir/sub/b", None);
            tx.bytes("dir", b"replacement".to_vec());
            let mut journal = tx.prepare(&repo).unwrap();
            journal.changes.truncate(count);
            tx.apply(&repo, &journal).unwrap();
            drop(lock);
            recover(&repo).unwrap();
            assert_eq!(fs::read(repo.root.join("dir/a")).unwrap(), b"a");
            assert_eq!(fs::read(repo.root.join("dir/sub/b")).unwrap(), b"b");
        }
    }

    #[test]
    fn recover_every_prefix_including_all_writes_before_commit() {
        for count in 0..=5 {
            let (_dir, repo) = fixture();
            let path = &repo.rusty_dir;
            let lock = repo.lock().unwrap();
            let mut tx = Transaction::new(path, "checkout");
            tx.file("old", None);
            tx.bytes("old/child", b"new".to_vec());
            tx.index(&Index::new()).unwrap();
            tx.metadata("HEAD", "ref: refs/heads/topic\n");
            tx.metadata("refs/heads/topic", "a".repeat(64));
            let mut journal = tx.prepare(&repo).unwrap();
            // Simulate process death: leave the complete durable journal in
            // place but apply only the first `count` destination writes.
            journal.changes.truncate(count);
            tx.apply(&repo, &journal).unwrap();
            drop(lock);
            assert!(repo.lock().is_err());
            recover(&repo).unwrap();
            assert_eq!(fs::read(repo.root.join("old")).unwrap(), b"before");
            assert_eq!(
                fs::read(path.join("HEAD")).unwrap(),
                b"ref: refs/heads/main\n"
            );
            for file in ["index", "refs/heads/topic", ACTIVE] {
                assert!(!path.join(file).exists());
            }
            assert!(repo.lock().is_ok());
        }
    }

    #[test]
    fn refuse_intervening_edits_and_damaged_backups_before_undo() {
        let (_dir, repo) = fixture();
        let path = &repo.rusty_dir;
        let lock = repo.lock().unwrap();
        let mut tx = Transaction::new(path, "rebase start");
        tx.bytes("old", b"after".to_vec());
        tx.metadata("HEAD", "a".repeat(64));
        tx.metadata("REBASE_STATE", "state");
        let journal = tx.prepare(&repo).unwrap();
        tx.apply(&repo, &journal).unwrap();
        drop(lock);
        fs::write(repo.root.join("old"), b"later edit").unwrap();
        assert!(recover(&repo).is_err());
        assert_eq!(fs::read(repo.root.join("old")).unwrap(), b"later edit");
        fs::write(repo.root.join("old"), b"after").unwrap();
        let backup = path
            .join("transactions")
            .join(&journal.id)
            .join(hash_bytes(b"before"));
        fs::write(&backup, b"damaged").unwrap();
        assert!(recover(&repo).is_err());
        assert_eq!(
            fs::read_to_string(path.join("HEAD")).unwrap(),
            "a".repeat(64)
        );
        assert!(path.join("REBASE_STATE").exists() && path.join(ACTIVE).exists());
        fs::write(backup, b"before").unwrap();
        recover(&repo).unwrap();
        assert_eq!(fs::read(repo.root.join("old")).unwrap(), b"before");
        assert!(!path.join("REBASE_STATE").exists());
    }

    #[test]
    fn interrupted_pop_keeps_stash_only_objects_reachable() {
        let (_dir, repo) = fixture();
        let path = &repo.rusty_dir;
        let hash = crate::objects::publish(path, "blobs", b"stashed").unwrap();
        let stash = serde_json::json!({"schema_version":1,"stashes":[{"message":"saved","worktree_files":{"old":hash}}]});
        fs::write(path.join("stashes.json"), stash.to_string()).unwrap();
        let mut tx = Transaction::new(path, "stash pop");
        tx.file(
            "old",
            Some(&IndexEntry {
                blob_hash: hash.clone(),
                executable: false,
            }),
        );
        tx.json(
            "stashes.json",
            &serde_json::json!({"schema_version":1,"stashes":[]}),
        )
        .unwrap();
        let journal = tx.prepare(&repo).unwrap();
        tx.apply(&repo, &journal).unwrap();
        let roots = crate::state::roots::discover(&repo);
        assert!(roots.errors.is_empty(), "{:?}", roots.errors);
        assert!(roots.entries.contains(&(
            hash,
            "stashes.json".into(),
            crate::objects::ObjectType::Blob
        )));
        recover(&repo).unwrap();
        assert_eq!(
            fs::read_to_string(path.join("stashes.json")).unwrap(),
            stash.to_string()
        );
    }
}
