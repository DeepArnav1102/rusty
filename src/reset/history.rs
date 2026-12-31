//! Durable reset recovery snapshots and history.
//!
//! Completed reset operations keep their pre-reset index and worktree backups
//! under `.rusty/refs/recover/operations/<operation-id>/`. The latest reset is
//! still also recorded at `.rusty/refs/recover/last-reset` for compatibility,
//! while these snapshots allow `recover reset` to list earlier operations and
//! restore the old index and working tree safely.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use crate::path_check::{safe_join, validate_object_hash, validate_worktree_path};
use crate::reset::plan::{ResetDestinations, ResetPlan};
use crate::state::index::write_bytes_atomic;
use crate::state::operation::{
    BackupEntry, IndexBackup, OperationJournal, OriginalKind, now_unix_ms, validate_operation_id,
};
use crate::state::refs::{
    RESET_RECOVERY_SCHEMA_VERSION, ResetRecoveryRecord, ensure_commit_object, read_recovery_record,
    validate_branch_ref,
};
use crate::state::repository::Repository;

pub const RECOVERY_SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// One completed recovery action recorded against a reset operation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryEvent {
    pub timestamp_unix_ms: u64,
    pub destinations: ResetDestinations,
    pub changed_paths: Vec<String>,
    pub ref_restored: bool,
    pub index_restored: bool,
    pub worktree_restored: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoverySnapshot {
    pub schema_version: u32,
    pub record: ResetRecoveryRecord,
    pub plan: ResetPlan,
    pub index: IndexBackup,
    pub backups: Vec<BackupEntry>,
    #[serde(default)]
    pub recoveries: Vec<RecoveryEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryHistoryRow {
    pub operation_id: String,
    pub timestamp_unix_ms: u64,
    pub ref_name: Option<String>,
    pub ref_label: String,
    pub from_commit: Option<String>,
    pub to_commit: String,
    pub current_commit: Option<String>,
    pub state: String,
    pub recoveries: Vec<RecoveryEvent>,
    pub snapshot_available: bool,
}

pub fn operations_root(repo: &Repository) -> Result<PathBuf> {
    safe_join(&repo.rusty_dir, "refs/recover/operations")
}

pub fn snapshot_dir(repo: &Repository, operation_id: &str) -> Result<PathBuf> {
    validate_operation_id(operation_id)?;
    safe_join(
        &repo.rusty_dir,
        &format!("refs/recover/operations/{operation_id}"),
    )
}

pub fn snapshot_path(repo: &Repository, operation_id: &str) -> Result<PathBuf> {
    safe_join(&snapshot_dir(repo, operation_id)?, "snapshot.json")
}

fn verify_checksum(data: &[u8], expected: Option<&str>, label: &str) -> Result<()> {
    if let Some(expected) = expected {
        let actual = crate::objects::hash_bytes(data);
        if actual != expected {
            bail!("Checksum mismatch for recovery {label}");
        }
    }
    Ok(())
}

/// Persist the pre-reset backups and metadata for a completed ref-moving reset.
///
/// The operation directory still exists when finalization runs. Snapshot files
/// are copied atomically so a later `recover reset --index/--worktree` can use
/// them after the transient operation directory has been removed.
pub fn persist_journal_snapshot(
    repo: &Repository,
    journal: &OperationJournal,
    op_dir: &std::path::Path,
) -> Result<()> {
    let record = crate::state::operation::recovery_record_from_journal(journal)
        .context("Ref-moving reset has no recovery record")?;
    if record.from_commit.as_deref() == Some(record.to_commit.as_str()) {
        return Ok(());
    }

    validate_operation_id(&record.operation_id)?;
    let dir = snapshot_dir(repo, &record.operation_id)?;
    fs::create_dir_all(dir.join("backups/files"))
        .with_context(|| format!("Failed to create recovery snapshot '{}'", dir.display()))?;

    if journal.index.existed {
        let rel = journal
            .index
            .backup_path
            .as_deref()
            .context("Index backup is marked as existing but has no backup path")?;
        ensure!(
            rel == "backups/index",
            "Unexpected index backup location '{rel}'"
        );
        let data = fs::read(safe_join(op_dir, rel)?)?;
        verify_checksum(&data, journal.index.checksum.as_deref(), "index backup")?;
        write_bytes_atomic(&safe_join(&dir, "backups/index")?, &data)?;
    }

    for entry in &journal.backups {
        validate_worktree_path(&entry.path)?;
        if entry.kind != OriginalKind::File {
            continue;
        }
        let rel = entry
            .backup_path
            .as_deref()
            .context("File backup entry has no backup path")?;
        let actual_rel = format!("backups/files/{}", entry.path);
        ensure!(
            rel == actual_rel,
            "Unexpected backup location '{rel}' for '{}'",
            entry.path
        );
        let data = fs::read(safe_join(op_dir, rel)?)?;
        verify_checksum(
            &data,
            entry.checksum.as_deref(),
            &format!("file backup for '{}'", entry.path),
        )?;
        write_bytes_atomic(&safe_join(&dir, &actual_rel)?, &data)?;
    }

    let recoveries = match load_snapshot_raw(&dir)? {
        Some(existing)
            if existing.schema_version == RECOVERY_SNAPSHOT_SCHEMA_VERSION
                && existing.record.operation_id == record.operation_id =>
        {
            existing.recoveries
        }
        _ => Vec::new(),
    };

    let snapshot = RecoverySnapshot {
        schema_version: RECOVERY_SNAPSHOT_SCHEMA_VERSION,
        record,
        plan: journal.plan.clone(),
        index: journal.index.clone(),
        backups: journal.backups.clone(),
        recoveries,
    };
    write_snapshot(repo, &snapshot)
}

fn load_snapshot_raw(dir: &std::path::Path) -> Result<Option<RecoverySnapshot>> {
    let path = dir.join("snapshot.json");
    let data = match fs::read(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("Failed to read recovery snapshot '{}'", path.display()));
        }
    };
    let snapshot: RecoverySnapshot = serde_json::from_slice(&data)
        .with_context(|| format!("Failed to parse recovery snapshot '{}'", path.display()))?;
    Ok(Some(snapshot))
}

pub fn write_snapshot(repo: &Repository, snapshot: &RecoverySnapshot) -> Result<()> {
    let path = snapshot_path(repo, &snapshot.record.operation_id)?;
    let data = serde_json::to_vec_pretty(snapshot)
        .context("Failed to serialize reset recovery snapshot")?;
    write_bytes_atomic(&path, &data)
}

fn validate_snapshot(repo: &Repository, snapshot: &RecoverySnapshot) -> Result<()> {
    ensure!(
        snapshot.schema_version == RECOVERY_SNAPSHOT_SCHEMA_VERSION,
        "Unsupported reset recovery snapshot schema {} (expected {})",
        snapshot.schema_version,
        RECOVERY_SNAPSHOT_SCHEMA_VERSION
    );
    let record = &snapshot.record;
    ensure!(
        record.schema_version == RESET_RECOVERY_SCHEMA_VERSION,
        "Unsupported reset recovery record schema {}",
        record.schema_version
    );
    validate_operation_id(&record.operation_id)?;
    ensure!(
        snapshot.plan.operation_id == record.operation_id,
        "Recovery snapshot operation id mismatch"
    );
    validate_object_hash(&record.to_commit)?;
    ensure_commit_object(repo, &record.to_commit)?;
    if let Some(from) = &record.from_commit {
        validate_object_hash(from)?;
        ensure_commit_object(repo, from)?;
    }
    if let Some(ref_name) = &record.ref_name {
        validate_branch_ref(ref_name)?;
    }
    ensure!(
        snapshot.plan.ref_update.as_ref().is_some_and(|update| {
            update.from_commit == record.from_commit
                && update.to_commit == record.to_commit
                && update.target_ref == record.ref_name
        }),
        "Recovery snapshot ref metadata is inconsistent"
    );

    if snapshot.index.existed {
        ensure!(
            snapshot.index.backup_path.as_deref() == Some("backups/index")
                && snapshot.index.checksum.is_some(),
            "Invalid recovery index backup metadata"
        );
    } else {
        ensure!(
            snapshot.index.backup_path.is_none() && snapshot.index.checksum.is_none(),
            "Invalid recovery index backup metadata"
        );
    }

    for entry in &snapshot.backups {
        validate_worktree_path(&entry.path)?;
        match entry.kind {
            OriginalKind::File => {
                let expected = format!("backups/files/{}", entry.path);
                ensure!(
                    entry.backup_path.as_deref() == Some(expected.as_str())
                        && entry.checksum.is_some(),
                    "Invalid recovery file backup metadata for '{}'",
                    entry.path
                );
            }
            OriginalKind::Absent | OriginalKind::EmptyDirectory => {
                ensure!(
                    entry.backup_path.is_none() && entry.checksum.is_none(),
                    "Invalid recovery backup metadata for '{}'",
                    entry.path
                );
            }
        }
    }
    Ok(())
}

pub fn load_snapshot(repo: &Repository, operation_id: &str) -> Result<Option<RecoverySnapshot>> {
    let dir = snapshot_dir(repo, operation_id)?;
    let Some(snapshot) = load_snapshot_raw(&dir)? else {
        return Ok(None);
    };
    ensure!(
        snapshot.record.operation_id == operation_id,
        "Recovery snapshot directory does not match operation id"
    );
    validate_snapshot(repo, &snapshot)?;
    Ok(Some(snapshot))
}

fn operation_order(operation_id: &str) -> u128 {
    operation_id
        .split('-')
        .next()
        .and_then(|part| part.parse::<u128>().ok())
        .unwrap_or(0)
}

pub fn list_snapshots(repo: &Repository) -> Result<Vec<RecoverySnapshot>> {
    let root = operations_root(repo)?;
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(e).with_context(|| format!("Failed to read '{}'", root.display()));
        }
    };
    let mut snapshots = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(snapshot) = load_snapshot(repo, &name)? {
            snapshots.push(snapshot);
        }
    }
    snapshots.sort_by(|a, b| {
        let a_key = (
            a.record.timestamp_unix_ms,
            operation_order(&a.record.operation_id),
        );
        let b_key = (
            b.record.timestamp_unix_ms,
            operation_order(&b.record.operation_id),
        );
        b_key
            .cmp(&a_key)
            .then_with(|| b.record.operation_id.cmp(&a.record.operation_id))
    });
    Ok(snapshots)
}

pub fn current_ref_state(record: &ResetRecoveryRecord, current: Option<&str>) -> &'static str {
    if current == record.from_commit.as_deref() {
        "already_restored"
    } else if current == Some(record.to_commit.as_str()) {
        "recoverable"
    } else {
        "stale"
    }
}

pub fn list_history(repo: &Repository) -> Result<Vec<RecoveryHistoryRow>> {
    let snapshots = list_snapshots(repo)?;
    let mut rows = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for snapshot in snapshots {
        let record = &snapshot.record;
        let current = crate::state::refs::current_ref_value(repo, record.ref_name.as_deref())?;
        rows.push(RecoveryHistoryRow {
            operation_id: record.operation_id.clone(),
            timestamp_unix_ms: record.timestamp_unix_ms,
            ref_name: record.ref_name.clone(),
            ref_label: record
                .ref_name
                .as_deref()
                .unwrap_or("HEAD (detached)")
                .to_string(),
            from_commit: record.from_commit.clone(),
            to_commit: record.to_commit.clone(),
            state: current_ref_state(record, current.as_deref()).to_string(),
            current_commit: current,
            recoveries: snapshot.recoveries,
            snapshot_available: true,
        });
        seen_ids.insert(record.operation_id.clone());
    }

    if let Some(record) = read_recovery_record(repo)?
        && !seen_ids.contains(&record.operation_id)
    {
        let current = crate::state::refs::current_ref_value(repo, record.ref_name.as_deref())?;
        rows.push(RecoveryHistoryRow {
            operation_id: record.operation_id.clone(),
            timestamp_unix_ms: record.timestamp_unix_ms,
            ref_name: record.ref_name.clone(),
            ref_label: record
                .ref_name
                .as_deref()
                .unwrap_or("HEAD (detached)")
                .to_string(),
            from_commit: record.from_commit.clone(),
            to_commit: record.to_commit.clone(),
            state: current_ref_state(&record, current.as_deref()).to_string(),
            current_commit: current,
            recoveries: Vec::new(),
            snapshot_available: false,
        });
    }

    rows.sort_by(|a, b| {
        let a_key = (a.timestamp_unix_ms, operation_order(&a.operation_id));
        let b_key = (b.timestamp_unix_ms, operation_order(&b.operation_id));
        b_key
            .cmp(&a_key)
            .then_with(|| b.operation_id.cmp(&a.operation_id))
    });
    Ok(rows)
}

pub fn record_recovery(
    repo: &Repository,
    snapshot: &mut RecoverySnapshot,
    event: RecoveryEvent,
) -> Result<()> {
    snapshot.recoveries.push(event);
    snapshot
        .recoveries
        .sort_by_key(|recovery| recovery.timestamp_unix_ms);
    write_snapshot(repo, snapshot)
}

pub fn recovery_event_now(
    destinations: ResetDestinations,
    changed_paths: Vec<String>,
    ref_restored: bool,
    index_restored: bool,
    worktree_restored: bool,
) -> RecoveryEvent {
    RecoveryEvent {
        timestamp_unix_ms: now_unix_ms(),
        destinations,
        changed_paths,
        ref_restored,
        index_restored,
        worktree_restored,
    }
}
