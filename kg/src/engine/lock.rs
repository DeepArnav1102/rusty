//! Advisory single-writer lock for one engine store.
//!
//! `redb` serializes individual write transactions, but two `Engine` instances
//! can still hold stale in-memory snapshots and overwrite each other's work.
//! An advisory file lock closes that gap without introducing a daemon. The
//! operating system releases the lock when the process exits, so a crashed
//! hook cannot leave a permanent lock behind.

use std::fs::{File, OpenOptions};
use std::path::Path;

use super::error::EngineError;

/// Lock file name inside the store directory.
pub const LOCK_FILE_NAME: &str = ".lock";

/// An exclusive advisory lock held for the lifetime of an [`super::Engine`].
pub(crate) struct StoreLock {
    // Closing the file releases the advisory lock.
    _file: File,
}

impl StoreLock {
    /// Acquire an exclusive writer lock for `store_dir`, creating the directory if needed.
    pub(crate) fn acquire(store_dir: &Path) -> Result<Self, EngineError> {
        Self::acquire_mode(store_dir, false, false)
    }

    /// Acquire a shared reader lock for `store_dir` (blocking until writers finish).
    pub(crate) fn acquire_shared(store_dir: &Path) -> Result<Self, EngineError> {
        Self::acquire_mode(store_dir, true, false)
    }

    /// Try to acquire a shared reader lock for `store_dir` without blocking.
    pub(crate) fn try_acquire_shared(store_dir: &Path) -> Result<Self, EngineError> {
        Self::acquire_mode(store_dir, true, true)
    }

    fn acquire_mode(store_dir: &Path, shared: bool, nonblocking: bool) -> Result<Self, EngineError> {
        std::fs::create_dir_all(store_dir).map_err(|source| EngineError::InspectFile {
            path: store_dir.display().to_string(),
            source,
        })?;

        let path = store_dir.join(LOCK_FILE_NAME);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| EngineError::InspectFile {
                path: path.display().to_string(),
                source,
            })?;

        if shared {
            let result = if nonblocking {
                fs2::FileExt::try_lock_shared(&file)
            } else {
                fs2::FileExt::lock_shared(&file)
            };
            result.map_err(|_| EngineError::StoreBusy {
                path: path.display().to_string(),
            })?;
        } else {
            fs2::FileExt::try_lock_exclusive(&file).map_err(|_| EngineError::StoreBusy {
                path: path.display().to_string(),
            })?;
        }

        Ok(Self { _file: file })
    }
}
