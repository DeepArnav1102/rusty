//! Only a verified sibling is renamed over the active store. The engine lock
//! spans construction, retention of the old inode, and the publication rename.
use anyhow::{Context, ensure};
use std::fs;
use std::path::{Path, PathBuf};

use super::{Engine, EngineConfig, EngineError, GraphStore, lock::StoreLock};

/// The generation inspected by a preview or installed by recovery.
#[derive(Debug)]
pub struct RecoveryReport {
    pub source: PathBuf,
    pub records: crate::StoreReport,
    pub last_commit: Option<String>,
}

/// Keeps the selected path available to diagnostic clients when validation fails.
#[derive(Debug, thiserror::Error)]
#[error("cannot verify recovery source {}", .0.display())]
pub struct RecoverySourceError(pub PathBuf);

fn regular_file(path: &Path) -> anyhow::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "{} must be a regular file", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn inspect(path: &Path, source: &Path) -> anyhow::Result<RecoveryReport> {
    let store = GraphStore::open_existing(path)?;
    Ok(RecoveryReport {
        source: source.to_owned(),
        records: store.verify()?,
        last_commit: store.last_commit()?,
    })
}

pub(super) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub(super) fn publish(stage: &Path, live: &Path, verified_old: bool) -> Result<(), EngineError> {
    let dir = live.parent().ok_or_else(|| EngineError::InvalidConfig {
        reason: "missing graph store directory".into(),
    })?;
    fs::File::open(stage)?.sync_all()?;
    if live.try_exists()? {
        if !fs::symlink_metadata(live)?.is_file() {
            return Err(EngineError::InvalidPath {
                path: live.display().to_string(),
                reason: "expected a regular database file".into(),
            });
        }
        // Linking first avoids a window in which the active name is missing.
        // Never overwrite a good previous generation with an unreadable one.
        if verified_old {
            let link = stage.with_extension("old");
            fs::hard_link(live, &link)?;
            fs::rename(link, live.with_extension("redb.previous"))?;
        } else {
            fs::hard_link(live, super::rotated_backup_path(live))?;
        }
        sync_dir(dir)?;
    }
    fs::rename(stage, live)?;
    Ok(())
}

impl Engine {
    /// Build an independent generation even if the active database cannot open.
    /// The caller checks the intended snapshot before returning success.
    pub fn rebuild_with(
        root: &Path,
        config: EngineConfig,
        build: impl FnOnce(&mut Engine) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        Self::stage_generation(root, config, false, build)
    }

    /// Apply a group of incremental edits to a private copy. Keep the live
    /// generation intact until every edit and the final verification succeed.
    pub fn edit_with(
        root: &Path,
        config: EngineConfig,
        edit: impl FnOnce(&mut Engine) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        Self::stage_generation(root, config, true, edit)
    }

    fn stage_generation(
        root: &Path,
        config: EngineConfig,
        incremental: bool,
        build: impl FnOnce(&mut Engine) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        ensure!(
            config.graph_file.file_name() == Some(config.graph_file.as_os_str()),
            "expected a graph file name"
        );
        let dir = config.resolve_store_dir(root);
        let _lock = StoreLock::acquire(&dir)?;
        let live = config.resolve_graph_path(root);
        let stage = tempfile::tempdir_in(&dir)?;
        if incremental && regular_file(&live)? {
            fs::copy(&live, stage.path().join(&config.graph_file))?;
        }
        let mut staged = Engine::open_with_config(
            root,
            EngineConfig {
                store_dir: stage.path().canonicalize()?,
                ..config
            },
        )?;
        build(&mut staged)?;
        let path = staged.store_path();
        drop(staged);
        GraphStore::open_existing(&path)?.verify()?;
        // Preserve the original byte-for-byte without opening it for repair.
        let valid = GraphStore::open_existing(&live)
            .and_then(|s| s.verify())
            .is_ok();
        publish(&path, &live, valid)?;
        sync_dir(&dir)?;
        Ok(())
    }

    /// Save a verified, independent backup; never truncate a previous backup.
    pub fn backup(root: &Path, config: EngineConfig) -> anyhow::Result<PathBuf> {
        let dir = config.resolve_store_dir(root);
        let _lock = StoreLock::acquire(&dir)?;
        let live = config.resolve_graph_path(root);
        let stage = tempfile::tempdir_in(&dir)?;
        let path = stage.path().join("backup");
        fs::copy(&live, &path)?;
        GraphStore::open_existing(&path)?.verify()?;
        fs::File::open(&path)?.sync_all()?;
        let backup = live.with_extension("redb.backup");
        fs::rename(path, &backup)?;
        sync_dir(&dir)?;
        Ok(backup)
    }

    /// Restore the explicit backup, or the retained generation when no
    /// explicit backup exists. Leave the source available for another retry.
    pub fn recover(root: &Path, config: EngineConfig) -> anyhow::Result<PathBuf> {
        Ok(Self::recover_checked(root, config, false)?.source)
    }

    /// Preview reads the selected generation directly under a shared lock.
    /// Execution verifies the staged copy under the writer lock before publishing.
    pub fn recover_checked(
        root: &Path,
        config: EngineConfig,
        dry_run: bool,
    ) -> anyhow::Result<RecoveryReport> {
        let dir = config.resolve_store_dir(root);
        ensure!(
            fs::symlink_metadata(&dir)
                .with_context(|| format!("cannot inspect graph directory {}", dir.display()))?
                .is_dir(),
            "expected a graph directory at {}",
            dir.display()
        );
        let _lock = if dry_run {
            StoreLock::try_acquire_shared(&dir)?
        } else {
            StoreLock::acquire(&dir)?
        };
        let live = config.resolve_graph_path(root);
        regular_file(&live)?;
        let mut backup = live.with_extension("redb.backup");
        if !regular_file(&backup)? {
            backup = live.with_extension("redb.previous");
            ensure!(
                regular_file(&backup)?,
                "no graph backup or previous generation in {}",
                dir.display()
            );
        }
        let reason = || RecoverySourceError(backup.clone());
        if dry_run {
            return inspect(&backup, &backup).with_context(reason);
        }
        let stage = tempfile::tempdir_in(&dir)?;
        let path = stage.path().join("recovered");
        fs::copy(&backup, &path).with_context(reason)?;
        let report = inspect(&path, &backup).with_context(reason)?;
        publish(&path, &live, false)?;
        sync_dir(&dir)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_edit_discards_staged_changes_and_keeps_previous_generation() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let config = EngineConfig::default();
        let live = config.resolve_graph_path(root);
        let previous = live.with_extension("redb.previous");
        let mut engine = Engine::open(root).unwrap();
        engine
            .update_file_content("lib.rs", "fn original() {}")
            .unwrap();
        drop(engine);
        fs::write(&previous, b"retained").unwrap();
        let original = fs::read(&live).unwrap();
        let error = Engine::edit_with(root, config, |staged| {
            assert_eq!(
                staged.remove_file("lib.rs")?.status,
                crate::FileStatus::Removed
            );
            anyhow::bail!("interrupted batch")
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "interrupted batch");
        assert_eq!(fs::read(&live).unwrap(), original);
        assert_eq!(fs::read(&previous).unwrap(), b"retained");
        GraphStore::open_existing(live).unwrap().verify().unwrap();
    }
}
