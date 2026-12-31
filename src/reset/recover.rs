//! `rusty recover reset`: inspect, list, or restore state changed by completed
//! resets.
//!
//! By default the ref moved by the selected reset is restored. `--index` and
//! `--worktree` (or `--hard`) additionally restore the pre-reset index and
//! working tree from the checksummed snapshot retained when the reset
//! completed. Recovery refuses to overwrite files it cannot prove are safe to
//! replace, and refuses to overwrite newer history when the ref has moved.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs;

use crate::index::Index;
use crate::path_check::safe_join;
use crate::reset::confirm_action;
use crate::reset::history::{
    RecoveryEvent, RecoverySnapshot, current_ref_state, list_history, load_snapshot,
    record_recovery, recovery_event_now,
};
use crate::reset::plan::{
    ChangeKind, IndexUpdatePlan, ResetDestinations, SafetyConflict, WorktreeChange,
};
use crate::state::index::{parse_index_bytes, read_index_bytes, write_bytes_atomic};
use crate::state::operation::{
    LEDGER_SCHEMA_VERSION, LedgerRecord, OriginalKind, append_ledger,
    cleanup_orphan_operation_dirs, now_unix_ms, recover_if_needed, restore_original,
    validate_operation_id,
};
use crate::state::refs::{
    ResetRecoveryRecord, current_ref_value, read_recovery_record, restore_recovery_record,
};
use crate::state::repository::Repository;
use crate::state::worktree::{PathState, inspect_path, list_files_under};

#[derive(Debug, Clone)]
pub struct RecoverOptions {
    pub dry_run: bool,
    pub json: bool,
    pub yes: bool,
    pub list: bool,
    pub operation: Option<String>,
    pub restore_index: bool,
    pub restore_worktree: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RecoveryResult {
    ref_restored: bool,
    index_restored: bool,
    worktree_restored: bool,
    changed_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RestorePlanView {
    destinations: ResetDestinations,
    target_commit: Option<String>,
    index_update: Option<IndexUpdatePlan>,
    worktree_changes: Vec<WorktreeChange>,
    conflicts: Vec<SafetyConflict>,
}

impl RestorePlanView {
    fn has_fatal_conflicts(&self) -> bool {
        self.conflicts.iter().any(|conflict| conflict.fatal)
    }

    fn fatal_message(&self) -> String {
        self.conflicts
            .iter()
            .filter(|conflict| conflict.fatal)
            .map(|conflict| match &conflict.path {
                Some(path) => format!("{path}: {}", conflict.message),
                None => conflict.message.clone(),
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn has_mutations(&self) -> bool {
        let index_changed = self.index_update.as_ref().is_some_and(|update| {
            !update.entries_to_add_or_update.is_empty() || !update.entries_to_remove.is_empty()
        });
        index_changed || !self.worktree_changes.is_empty()
    }

    fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str("Restore plan:\n");
        out.push_str("  Destinations : ");
        let mut dests = Vec::new();
        if self.destinations.move_ref {
            dests.push("move-ref");
        }
        if self.destinations.index {
            dests.push("index");
        }
        if self.destinations.worktree {
            dests.push("worktree");
        }
        out.push_str(&dests.join(", "));
        out.push('\n');
        if let Some(update) = &self.index_update {
            out.push_str(&format!(
                "  Index        : {} add/update, {} remove\n",
                update.entries_to_add_or_update.len(),
                update.entries_to_remove.len()
            ));
        }
        if self.destinations.worktree {
            out.push_str(&format!(
                "  Worktree     : {} file(s)\n",
                self.worktree_changes.len()
            ));
            for change in &self.worktree_changes {
                let marker = match change.kind {
                    ChangeKind::Create => "+ [create]",
                    ChangeKind::Modify => "* [modify]",
                    ChangeKind::Delete => "- [delete]",
                };
                out.push_str(&format!("    {marker} {}\n", change.path));
            }
        }
        if !self.conflicts.is_empty() {
            out.push_str("  Safety conflicts:\n");
            for conflict in &self.conflicts {
                let prefix = if conflict.fatal {
                    "[FATAL]"
                } else {
                    "[WARNING]"
                };
                match &conflict.path {
                    Some(path) => {
                        out.push_str(&format!("    {prefix} {path}: {}\n", conflict.message))
                    }
                    None => out.push_str(&format!("    {prefix} {}\n", conflict.message)),
                }
            }
        }
        out
    }
}

#[derive(Debug, Serialize)]
struct RecoverReport {
    status: String,
    dry_run: bool,
    executed: bool,
    operation_id: String,
    timestamp_unix_ms: u64,
    ref_name: Option<String>,
    ref_label: String,
    from_commit: Option<String>,
    to_commit: String,
    current_commit: Option<String>,
    already_restored: bool,
    action: String,
    restore_plan: RestorePlanView,
    result: Option<RecoveryResult>,
}

impl RecoverReport {
    fn render_text_header(&self) -> String {
        let mut out = String::new();
        out.push_str("============ Rusty Reset Recovery ============\n");
        out.push_str(&format!("Operation ID : {}\n", self.operation_id));
        out.push_str(&format!("Ref          : {}\n", self.ref_label));
        out.push_str(&format!(
            "Reset From   : {}\n",
            self.from_commit.as_deref().unwrap_or("<unborn>")
        ));
        out.push_str(&format!("Reset To     : {}\n", self.to_commit));
        out.push_str(&format!(
            "Current      : {}\n",
            self.current_commit.as_deref().unwrap_or("<unborn>")
        ));
        out.push_str(&format!("Action       : {}\n", self.action));
        out.push_str("==============================================\n");
        out.push_str(&self.restore_plan.render_text());
        out
    }
}

#[derive(Debug)]
struct SelectedRecovery {
    snapshot: Option<RecoverySnapshot>,
    record: ResetRecoveryRecord,
}

fn select_recovery(repo: &Repository, operation: Option<&str>) -> Result<SelectedRecovery> {
    if let Some(operation_id) = operation {
        validate_operation_id(operation_id)?;
        if let Some(snapshot) = load_snapshot(repo, operation_id)? {
            let record = snapshot.record.clone();
            return Ok(SelectedRecovery {
                snapshot: Some(snapshot),
                record,
            });
        }
        if let Some(record) = read_recovery_record(repo)?
            && record.operation_id == operation_id
        {
            return Ok(SelectedRecovery {
                snapshot: None,
                record,
            });
        }
        bail!("No recorded reset operation with id '{operation_id}' was found");
    }

    let record = read_recovery_record(repo)?.context(
        "No completed ref-moving reset was found. \
         Only resets that moved a branch ref or detached HEAD can be recovered.",
    )?;
    let snapshot = load_snapshot(repo, &record.operation_id)?;
    Ok(SelectedRecovery { snapshot, record })
}

fn snapshot_index_bytes(repo: &Repository, snapshot: &RecoverySnapshot) -> Result<Option<Vec<u8>>> {
    if !snapshot.index.existed {
        return Ok(None);
    }
    let dir = crate::reset::history::snapshot_dir(repo, &snapshot.record.operation_id)?;
    let rel = snapshot
        .index
        .backup_path
        .as_deref()
        .context("Recovery index backup has no path")?;
    let data = fs::read(safe_join(&dir, rel)?).with_context(|| {
        format!(
            "Missing recovery index backup for '{}'",
            snapshot.record.operation_id
        )
    })?;
    if let Some(expected) = &snapshot.index.checksum {
        let actual = crate::objects::hash_bytes(&data);
        if &actual != expected {
            bail!("Checksum mismatch for recovery index backup");
        }
    }
    let index = parse_index_bytes(&data)?;
    index.validate()?;
    Ok(Some(data))
}

fn verify_worktree_backups(
    repo: &Repository,
    snapshot: &RecoverySnapshot,
    planned_paths: &HashSet<&str>,
) -> Result<()> {
    let dir = crate::reset::history::snapshot_dir(repo, &snapshot.record.operation_id)?;
    for entry in &snapshot.backups {
        if !planned_paths.contains(entry.path.as_str()) || entry.kind != OriginalKind::File {
            continue;
        }
        let rel = entry
            .backup_path
            .as_deref()
            .context("Recovery file backup has no path")?;
        let data = fs::read(safe_join(&dir, rel)?).with_context(|| {
            format!(
                "Missing recovery backup for '{}' in operation {}",
                entry.path, snapshot.record.operation_id
            )
        })?;
        if let Some(expected) = &entry.checksum {
            let actual = crate::objects::hash_bytes(&data);
            if &actual != expected {
                bail!(
                    "Checksum mismatch for recovery file backup of '{}'",
                    entry.path
                );
            }
        }
    }
    Ok(())
}

fn inspect_ancestors_for_file(
    repo: &Repository,
    path: &str,
    changes_deleting: &HashSet<&str>,
) -> Option<String> {
    let components: Vec<&str> = path.split('/').collect();
    for end in 1..components.len() {
        let ancestor = components[..end].join("/");
        if changes_deleting.contains(ancestor.as_str()) {
            continue;
        }
        match inspect_path(&repo.root, &ancestor) {
            Ok(PathState::File { .. }) => {
                return Some(format!(
                    "Cannot restore '{}': ancestor '{}' is a file",
                    path, ancestor
                ));
            }
            Ok(PathState::Absent)
            | Ok(PathState::EmptyDirectory)
            | Ok(PathState::NonEmptyDirectory) => {}
            Err(error) => {
                return Some(format!("Cannot inspect ancestor '{}': {}", ancestor, error));
            }
        }
    }
    None
}

fn build_restore_plan(
    repo: &Repository,
    snapshot: Option<&RecoverySnapshot>,
    restore_index: bool,
    restore_worktree: bool,
    already_restored: bool,
) -> Result<RestorePlanView> {
    if (restore_index || restore_worktree) && snapshot.is_none() {
        bail!(
            "This reset has no retained snapshot; only the reference can be restored. \
             Index and working-tree restoration requires a reset recorded by this Rusty version."
        );
    }

    let current_index = Index::load(&repo.rusty_dir)?;
    let mut conflicts = Vec::new();
    let mut index_update = None;
    let mut worktree_changes = Vec::new();

    if let Some(snapshot) = snapshot {
        if restore_index {
            let desired_bytes = snapshot_index_bytes(repo, snapshot)?;
            let desired_entries = match &desired_bytes {
                Some(bytes) => parse_index_bytes(bytes)?.entries,
                None => std::collections::BTreeMap::new(),
            };
            let mut add = Vec::new();
            let mut remove = Vec::new();
            for (path, entry) in &desired_entries {
                if current_index.entries.get(path) != Some(entry) {
                    add.push((path.clone(), entry.blob_hash.clone()));
                }
            }
            for path in current_index.entries.keys() {
                if !desired_entries.contains_key(path) {
                    remove.push(path.clone());
                }
            }
            index_update = Some(IndexUpdatePlan {
                entries_to_add_or_update: add,
                entries_to_remove: remove,
            });
        }

        if restore_worktree {
            // Paths whose original state was absent will be removed first.
            let deleting: HashSet<&str> = snapshot
                .backups
                .iter()
                .filter(|entry| entry.kind == OriginalKind::Absent)
                .map(|entry| entry.path.as_str())
                .collect();

            for backup in &snapshot.backups {
                let path = backup.path.as_str();
                let post_reset_blob = snapshot
                    .plan
                    .worktree_changes
                    .iter()
                    .find(|change| change.path == path)
                    .and_then(|change| change.new_blob.as_deref());

                let path_state = match inspect_path(&repo.root, path) {
                    Ok(state) => state,
                    Err(error) => {
                        conflicts.push(SafetyConflict {
                            path: Some(path.to_string()),
                            message: format!("Unsafe or unreadable path: {error}"),
                            fatal: true,
                        });
                        continue;
                    }
                };

                match backup.kind {
                    OriginalKind::File => {
                        let desired_hash = backup
                            .checksum
                            .as_deref()
                            .context("Recovery file backup has no checksum")?;
                        let desired_exec = backup.mode.map(|mode| mode & 0o100 != 0);
                        let matches = matches!(
                            &path_state,
                            PathState::File { hash, mode }
                                if hash == desired_hash
                                    && desired_exec.is_none_or(|exec| {
                                        mode.is_some_and(|mode| (mode & 0o100 != 0) == exec)
                                    })
                        );
                        if matches {
                            continue;
                        }

                        match &path_state {
                            PathState::Absent => {
                                if let Some(message) =
                                    inspect_ancestors_for_file(repo, path, &deleting)
                                {
                                    conflicts.push(SafetyConflict {
                                        path: Some(path.to_string()),
                                        message,
                                        fatal: true,
                                    });
                                    continue;
                                }
                                worktree_changes.push(WorktreeChange {
                                    path: path.to_string(),
                                    kind: ChangeKind::Create,
                                    old_blob: None,
                                    new_blob: Some(desired_hash.to_string()),
                                });
                            }
                            PathState::EmptyDirectory => {
                                if let Some(message) =
                                    inspect_ancestors_for_file(repo, path, &deleting)
                                {
                                    conflicts.push(SafetyConflict {
                                        path: Some(path.to_string()),
                                        message,
                                        fatal: true,
                                    });
                                    continue;
                                }
                                worktree_changes.push(WorktreeChange {
                                    path: path.to_string(),
                                    kind: ChangeKind::Create,
                                    old_blob: None,
                                    new_blob: Some(desired_hash.to_string()),
                                });
                            }
                            PathState::NonEmptyDirectory => {
                                conflicts.push(SafetyConflict {
                                    path: Some(path.to_string()),
                                    message: "A non-empty directory would be replaced by a file during recovery"
                                        .to_string(),
                                    fatal: true,
                                });
                            }
                            PathState::File { hash, .. } => {
                                if !current_index.contains(path) {
                                    conflicts.push(SafetyConflict {
                                        path: Some(path.to_string()),
                                        message: "Untracked file would be overwritten by recovery"
                                            .to_string(),
                                        fatal: true,
                                    });
                                } else if post_reset_blob != Some(hash.as_str()) {
                                    conflicts.push(SafetyConflict {
                                        path: Some(path.to_string()),
                                        message: "Local tracked changes would be overwritten"
                                            .to_string(),
                                        fatal: false,
                                    });
                                }
                                worktree_changes.push(WorktreeChange {
                                    path: path.to_string(),
                                    kind: ChangeKind::Modify,
                                    old_blob: Some(hash.clone()),
                                    new_blob: Some(desired_hash.to_string()),
                                });
                            }
                        }
                    }
                    OriginalKind::Absent => match &path_state {
                        PathState::Absent => {}
                        PathState::EmptyDirectory => {
                            worktree_changes.push(WorktreeChange {
                                path: path.to_string(),
                                kind: ChangeKind::Delete,
                                old_blob: None,
                                new_blob: None,
                            });
                        }
                        PathState::File { hash, .. } => {
                            if !current_index.contains(path) {
                                conflicts.push(SafetyConflict {
                                    path: Some(path.to_string()),
                                    message: "Untracked file would be removed by recovery"
                                        .to_string(),
                                    fatal: true,
                                });
                            } else if post_reset_blob != Some(hash.as_str()) {
                                conflicts.push(SafetyConflict {
                                    path: Some(path.to_string()),
                                    message: "Local tracked changes would be overwritten"
                                        .to_string(),
                                    fatal: false,
                                });
                            }
                            worktree_changes.push(WorktreeChange {
                                path: path.to_string(),
                                kind: ChangeKind::Delete,
                                old_blob: Some(hash.clone()),
                                new_blob: None,
                            });
                        }
                        PathState::NonEmptyDirectory => {
                            conflicts.push(SafetyConflict {
                                path: Some(path.to_string()),
                                message: "A non-empty directory would be removed during recovery"
                                    .to_string(),
                                fatal: true,
                            });
                        }
                    },
                    OriginalKind::EmptyDirectory => match &path_state {
                        PathState::EmptyDirectory => {}
                        PathState::Absent => {
                            worktree_changes.push(WorktreeChange {
                                path: path.to_string(),
                                kind: ChangeKind::Create,
                                old_blob: None,
                                new_blob: None,
                            });
                        }
                        PathState::File { hash, .. } => {
                            if !current_index.contains(path) {
                                conflicts.push(SafetyConflict {
                                    path: Some(path.to_string()),
                                    message: "Untracked file would be overwritten by recovery"
                                        .to_string(),
                                    fatal: true,
                                });
                            }
                            worktree_changes.push(WorktreeChange {
                                path: path.to_string(),
                                kind: ChangeKind::Modify,
                                old_blob: Some(hash.clone()),
                                new_blob: None,
                            });
                        }
                        PathState::NonEmptyDirectory => {
                            if !list_files_under(&repo.root, path)
                                .map(|files| files.is_empty())
                                .unwrap_or(false)
                            {
                                conflicts.push(SafetyConflict {
                                    path: Some(path.to_string()),
                                    message:
                                        "A non-empty directory would be replaced during recovery"
                                            .to_string(),
                                    fatal: true,
                                });
                            }
                        }
                    },
                }
            }
            worktree_changes.sort_by(|a, b| a.path.cmp(&b.path));
        }
    }

    Ok(RestorePlanView {
        destinations: ResetDestinations {
            move_ref: !already_restored,
            index: restore_index,
            worktree: restore_worktree,
        },
        target_commit: snapshot
            .map(|snapshot| snapshot.record.from_commit.clone())
            .unwrap_or(None),
        index_update,
        worktree_changes,
        conflicts,
    })
}

fn preflight_restore(
    repo: &Repository,
    snapshot: Option<&RecoverySnapshot>,
    plan: &RestorePlanView,
    restore_index: bool,
    restore_worktree: bool,
) -> Result<()> {
    if restore_index {
        let snapshot = snapshot.context("Missing recovery snapshot")?;
        let _ = snapshot_index_bytes(repo, snapshot)?;
    }
    if restore_worktree {
        let snapshot = snapshot.context("Missing recovery snapshot")?;
        let planned_paths: HashSet<&str> = plan
            .worktree_changes
            .iter()
            .map(|change| change.path.as_str())
            .collect();
        verify_worktree_backups(repo, snapshot, &planned_paths)?;

        for change in &plan.worktree_changes {
            let current = inspect_path(&repo.root, &change.path)?;
            match (&change.old_blob, current) {
                (Some(expected), PathState::File { hash, .. }) if &hash == expected => {}
                (None, PathState::Absent) | (None, PathState::EmptyDirectory) => {}
                (None, PathState::File { hash, .. })
                    if change.new_blob.as_deref() == Some(hash.as_str()) => {}
                _ => bail!(
                    "Worktree changed after recovery plan was made: '{}'. \
                     Re-run recovery to plan against the new state.",
                    change.path
                ),
            }
        }
    }
    Ok(())
}

fn apply_restore(
    repo: &Repository,
    snapshot: Option<&mut RecoverySnapshot>,
    record: &ResetRecoveryRecord,
    plan: &RestorePlanView,
    already_restored: bool,
    restore_index: bool,
    restore_worktree: bool,
) -> Result<RecoveryResult> {
    let mut ref_restored = false;
    let mut index_restored = false;
    let mut worktree_restored = false;

    if restore_worktree {
        let snapshot_ref = snapshot.as_deref().context("Missing recovery snapshot")?;
        let package_dir = crate::reset::history::snapshot_dir(repo, &record.operation_id)?;
        let planned_paths: HashSet<&str> = plan
            .worktree_changes
            .iter()
            .map(|change| change.path.as_str())
            .collect();

        // Restore absences deepest-first so a parent file can be removed before
        // child files are recreated, then restore pre-reset files parents-first.
        let mut entries: Vec<_> = snapshot_ref
            .backups
            .iter()
            .filter(|entry| planned_paths.contains(entry.path.as_str()))
            .collect();
        entries.sort_by(|a, b| {
            let a_depth = a.path.matches('/').count();
            let b_depth = b.path.matches('/').count();
            b_depth.cmp(&a_depth).then_with(|| b.path.cmp(&a.path))
        });
        for entry in &entries {
            if entry.kind == OriginalKind::Absent {
                restore_original(repo, &package_dir, entry)?;
            }
        }

        let mut restore_entries: Vec<_> = entries
            .into_iter()
            .filter(|entry| entry.kind != OriginalKind::Absent)
            .collect();
        restore_entries.sort_by(|a, b| {
            let a_depth = a.path.matches('/').count();
            let b_depth = b.path.matches('/').count();
            a_depth.cmp(&b_depth).then_with(|| a.path.cmp(&b.path))
        });
        for entry in restore_entries {
            restore_original(repo, &package_dir, entry)?;
        }
        worktree_restored = !plan.worktree_changes.is_empty();
    }

    if restore_index {
        let snapshot_ref = snapshot.as_deref().context("Missing recovery snapshot")?;
        let desired = snapshot_index_bytes(repo, snapshot_ref)?;
        let current = read_index_bytes(&repo.rusty_dir)?;
        if desired != current {
            match desired {
                Some(bytes) => {
                    write_bytes_atomic(&safe_join(&repo.rusty_dir, "index")?, &bytes)?;
                }
                None => {
                    let path = safe_join(&repo.rusty_dir, "index")?;
                    match fs::remove_file(&path) {
                        Ok(()) => crate::state::index::fsync_dir_best_effort(&repo.rusty_dir),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(error).with_context(|| {
                                format!("Failed to remove index '{}'", path.display())
                            });
                        }
                    }
                }
            }
            index_restored = true;
        }
    }

    if !already_restored {
        restore_recovery_record(repo, record).context("Failed to restore ref")?;
        ref_restored = true;
    }

    let mut changed_paths = BTreeSet::new();
    if worktree_restored {
        for change in &plan.worktree_changes {
            changed_paths.insert(change.path.clone());
        }
    }
    if index_restored && let Some(update) = &plan.index_update {
        for (path, _) in &update.entries_to_add_or_update {
            changed_paths.insert(path.clone());
        }
        for path in &update.entries_to_remove {
            changed_paths.insert(path.clone());
        }
    }

    Ok(RecoveryResult {
        ref_restored,
        index_restored,
        worktree_restored,
        changed_paths: changed_paths.into_iter().collect(),
    })
}

pub fn run_recover_reset(repo: &Repository, options: &RecoverOptions) -> Result<()> {
    if options.list {
        let _lock =
            crate::state::lock::begin(&repo.rusty_dir, crate::state::lock::Mutation::Normal)?;
        let rows = list_history(repo)?;
        if options.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&rows)
                    .context("Failed to serialize reset recovery history to JSON")?
            );
            return Ok(());
        }
        if rows.is_empty() {
            println!("No completed reset operations recorded.");
            return Ok(());
        }
        for row in &rows {
            println!(
                "{}  {}  {} -> {}  [{}]",
                row.operation_id,
                row.ref_label,
                row.from_commit.as_deref().unwrap_or("<unborn>"),
                row.to_commit,
                row.state
            );
            if !row.snapshot_available {
                println!("  snapshot: unavailable (ref-only recovery)");
            }
            if !row.recoveries.is_empty() {
                println!(
                    "  recovers: {} recorded recovery action(s)",
                    row.recoveries.len()
                );
            }
        }
        return Ok(());
    }

    if options.yes
        && !options.dry_run
        && let Some(outcome) = recover_if_needed(repo)?
    {
        eprintln!("Recovery: {}.", outcome);
    }

    let _lock = crate::state::lock::begin(&repo.rusty_dir, crate::state::lock::Mutation::Normal)?;

    let mut selected = select_recovery(repo, options.operation.as_deref())?;
    let record = selected.record.clone();

    // The ref must still have the shape it had when the reset completed.
    let current_symbolic = repo.current_symbolic_ref()?;
    if current_symbolic != record.ref_name {
        bail!(
            "Ref layout changed since the reset: expected {}, found {}. \
             Refusing to restore a ref that is no longer the one the reset moved.",
            describe_ref(record.ref_name.as_deref()),
            describe_ref(current_symbolic.as_deref())
        );
    }

    if record.ref_name.is_none() && record.from_commit.is_none() {
        bail!(
            "Cannot recover this reset: it started from an unborn detached HEAD, \
             which has no ref value to restore."
        );
    }

    let current_value = current_ref_value(repo, record.ref_name.as_deref())?;
    let already_restored = current_value == record.from_commit;

    if !already_restored && current_value.as_deref() != Some(record.to_commit.as_str()) {
        bail!(
            "Ref '{}' has moved since the reset (currently {}, expected {}). \
             Refusing to overwrite newer history.",
            describe_ref(record.ref_name.as_deref()),
            current_value.as_deref().unwrap_or("<unborn>"),
            record.to_commit
        );
    }

    let restore_plan = build_restore_plan(
        repo,
        selected.snapshot.as_ref(),
        options.restore_index,
        options.restore_worktree,
        already_restored,
    )?;

    if !options.dry_run && restore_plan.has_fatal_conflicts() {
        bail!(
            "Refusing recovery because of safety conflicts: {}",
            restore_plan.fatal_message()
        );
    }

    let mut index_mutation = false;
    if options.restore_index
        && let Some(snapshot) = selected.snapshot.as_ref()
    {
        let desired = snapshot_index_bytes(repo, snapshot)?;
        index_mutation = desired != read_index_bytes(&repo.rusty_dir)?;
    }
    let has_mutations = !already_restored || index_mutation || restore_plan.has_mutations();

    let state = current_ref_state(&record, current_value.as_deref());
    let action = if has_mutations {
        let mut parts = Vec::new();
        if !already_restored {
            parts.push("restore ref to its pre-reset value".to_string());
        }
        if options.restore_index {
            parts.push("restore index".to_string());
        }
        if options.restore_worktree {
            parts.push("restore working tree".to_string());
        }
        parts.join("; ")
    } else {
        format!("nothing to do ({state})")
    };

    let mut report = RecoverReport {
        status: "preview".to_string(),
        dry_run: options.dry_run,
        executed: false,
        operation_id: record.operation_id.clone(),
        timestamp_unix_ms: record.timestamp_unix_ms,
        ref_name: record.ref_name.clone(),
        ref_label: describe_ref(record.ref_name.as_deref()).to_string(),
        from_commit: record.from_commit.clone(),
        to_commit: record.to_commit.clone(),
        current_commit: current_value,
        already_restored,
        action,
        restore_plan,
        result: None,
    };

    if options.dry_run {
        if options.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .context("Failed to serialize recovery preview to JSON")?
            );
        } else {
            print!("{}", report.render_text_header());
        }
        return Ok(());
    }

    if !has_mutations {
        report.status = "noop".to_string();
        report.result = Some(RecoveryResult::default());
        if options.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report)
                    .context("Failed to serialize recovery result to JSON")?
            );
        } else {
            print!("{}", report.render_text_header());
            println!("Nothing to do: the selected state already matches its pre-reset snapshot.");
        }
        return Ok(());
    }

    if !options.json {
        print!("{}", report.render_text_header());
    }

    preflight_restore(
        repo,
        selected.snapshot.as_ref(),
        &report.restore_plan,
        options.restore_index,
        options.restore_worktree,
    )?;

    let mut warnings = Vec::new();
    for conflict in report
        .restore_plan
        .conflicts
        .iter()
        .filter(|conflict| !conflict.fatal)
    {
        if let Some(path) = &conflict.path {
            warnings.push(format!("  - {}: {}", path, conflict.message));
        } else {
            warnings.push(format!("  - {}", conflict.message));
        }
    }
    if options.restore_worktree {
        warnings
            .push("working-tree files will be restored from the pre-reset snapshot.".to_string());
    }
    if options.restore_index {
        warnings
            .push("the staging index will be restored from the pre-reset snapshot.".to_string());
    }
    if options.json && !options.yes && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprint!("{}", report.render_text_header());
    }
    confirm_action(
        options.yes,
        "Restore the selected reset operation to its pre-reset state?",
        &warnings,
    )?;

    cleanup_orphan_operation_dirs(repo, None)?;
    let result = apply_restore(
        repo,
        selected.snapshot.as_mut(),
        &record,
        &report.restore_plan,
        already_restored,
        options.restore_index,
        options.restore_worktree,
    )?;

    let event = recovery_event_now(
        ResetDestinations {
            move_ref: result.ref_restored,
            index: result.index_restored,
            worktree: result.worktree_restored,
        },
        result.changed_paths.clone(),
        result.ref_restored,
        result.index_restored,
        result.worktree_restored,
    );
    if let Some(snapshot) = selected.snapshot.as_mut() {
        record_recovery(repo, snapshot, event.clone())?;
    }
    append_recovery_ledger(repo, &record, &event)?;

    if result.ref_restored {
        let kg_config = crate::codegraph::requested_config(&repo.rusty_dir);
        crate::codegraph::on_reset(&repo.rusty_dir, record.from_commit.as_deref(), &kg_config)?;
    }

    report.status = "completed".to_string();
    report.executed = true;
    report.result = Some(result.clone());

    if options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .context("Failed to serialize recovery result to JSON")?
        );
    } else {
        let mut summary = Vec::new();
        if result.ref_restored {
            summary.push(format!(
                "restored {} to {} (was {})",
                describe_ref(record.ref_name.as_deref()),
                record.from_commit.as_deref().unwrap_or("<unborn>"),
                record.to_commit
            ));
        }
        if result.index_restored {
            summary.push("restored the index".to_string());
        }
        if result.worktree_restored {
            summary.push(format!(
                "restored {} working-tree file(s)",
                report.restore_plan.worktree_changes.len()
            ));
        }
        println!("Recovery completed: {}.", summary.join("; "));
    }
    Ok(())
}

fn append_recovery_ledger(
    repo: &Repository,
    record: &ResetRecoveryRecord,
    event: &RecoveryEvent,
) -> Result<()> {
    let (from_commit, to_commit) = if event.ref_restored {
        (
            Some(record.to_commit.clone()),
            record
                .from_commit
                .clone()
                .unwrap_or_else(|| "<unborn>".to_string()),
        )
    } else {
        (
            record.from_commit.clone(),
            record
                .from_commit
                .clone()
                .unwrap_or_else(|| "<unborn>".to_string()),
        )
    };
    let ledger = LedgerRecord {
        schema_version: LEDGER_SCHEMA_VERSION,
        operation_id: record.operation_id.clone(),
        timestamp_unix_ms: now_unix_ms(),
        command_args: std::env::args().skip(1).collect(),
        from_commit,
        to_commit,
        branch_ref: record.ref_name.clone(),
        destinations: event.destinations,
        changed_paths: event.changed_paths.clone(),
        status: "recovery_restored".to_string(),
        recovered: true,
    };

    append_ledger(repo, &ledger)
}

fn describe_ref(ref_name: Option<&str>) -> &str {
    ref_name.unwrap_or("HEAD (detached)")
}
