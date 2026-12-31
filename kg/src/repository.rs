//! Public knowledge-graph repository lifecycle.
//!
//! A host application such as Rusty needs to create, inspect, and validate a
//! store without duplicating the manifest format or spawning the `kg` binary.
//! This module owns the on-disk manifest contract and the init/status
//! operations. The CLI in `src/main.rs` is a thin wrapper over these functions.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::engine::DEFAULT_STORE_DIR;
use crate::persistence::SCHEMA_VERSION;

pub const MANIFEST_FILE_NAME: &str = "manifest.json";
pub const MANIFEST_MAGIC: &str = "KG_STORE";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub magic: String,
    pub schema_version: u16,
    pub generator: String,
}

impl Manifest {
    pub fn new(schema_version: u16) -> Self {
        Self {
            magic: MANIFEST_MAGIC.to_string(),
            schema_version,
            generator: format!("kg {}", env!("CARGO_PKG_VERSION")),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.magic != MANIFEST_MAGIC {
            bail!(
                "invalid knowledge graph magic: expected '{}', found '{}'",
                MANIFEST_MAGIC,
                self.magic
            );
        }
        if self.schema_version != SCHEMA_VERSION {
            bail!(
                "unsupported schema version: expected {}, found {}",
                SCHEMA_VERSION,
                self.schema_version
            );
        }
        Ok(())
    }
}

pub fn resolve_repo_dir(repo: &Path) -> Result<PathBuf> {
    let canonical = repo
        .canonicalize()
        .with_context(|| format!("repository path does not exist: {}", repo.display()))?;
    if !canonical.is_dir() {
        bail!(
            "repository path is not a directory: {}",
            canonical.display()
        );
    }
    if is_bare_repository(&canonical) {
        bail!(
            "repository '{}' is bare (no working tree); the knowledge graph requires a checked-out working tree",
            canonical.display()
        );
    }
    Ok(canonical)
}

/// True when `repo_dir` is itself a VCS metadata directory (bare Git or Rusty
/// layout) rather than a working tree.
///
/// Bare layouts keep `HEAD`, `objects/`, and `refs/` directly at the root.
/// There are no working-tree source files to index, so the engine refuses
/// them instead of reporting a misleading successful empty index.
pub(crate) fn is_bare_repository(repo_dir: &Path) -> bool {
    repo_dir.join("HEAD").is_file()
        && repo_dir.join("objects").is_dir()
        && repo_dir.join("refs").is_dir()
        && !repo_dir.join(".git").exists()
        && !repo_dir.join(".rusty").exists()
}

/// Resolve a store directory option against an already-canonicalized root.
pub fn resolve_store_dir(repo_dir: &Path, store_dir: Option<&Path>) -> PathBuf {
    match store_dir {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => repo_dir.join(path),
        None => repo_dir.join(DEFAULT_STORE_DIR),
    }
}

/// Try to tighten a store path to the recommended private mode.
///
/// Some filesystems (notably WSL DrvFs mounts under `/mnt`) accept `chmod` but
/// do not persist POSIX mode bits. In that case the path stays permissive, so
/// this logs at debug level instead of warning on every command.
#[cfg(unix)]
fn tighten_permissions(path: &Path, desired_mode: u32) {
    use std::os::unix::fs::PermissionsExt;

    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    let current = meta.permissions().mode() & 0o777;
    if current & 0o077 == 0 {
        return;
    }

    let mut permissions = meta.permissions();
    permissions.set_mode(desired_mode);
    if let Err(error) = std::fs::set_permissions(path, permissions) {
        tracing::debug!(
            "could not tighten permissions on {} to {:04o}: {}",
            path.display(),
            desired_mode,
            error
        );
        return;
    }

    let effective = std::fs::symlink_metadata(path)
        .map(|meta| meta.permissions().mode() & 0o777)
        .unwrap_or(current);
    if effective & 0o077 != 0 {
        tracing::debug!(
            "filesystem does not enforce POSIX permissions on {} (mode {:04o}); recommended is {:04o}",
            path.display(),
            effective,
            desired_mode
        );
    } else if effective != current {
        tracing::debug!(
            "tightened permissions on {} from {:04o} to {:04o}",
            path.display(),
            current,
            effective
        );
    }
}

#[cfg(not(unix))]
fn tighten_permissions(_path: &Path, _desired_mode: u32) {}

pub fn read_and_validate_manifest(kg_dir: &Path) -> Result<Manifest> {
    read_manifest(kg_dir, true)
}

/// Validate an existing manifest without changing permissions during inspection.
pub fn inspect_manifest(kg_dir: &Path) -> Result<Manifest> {
    read_manifest(kg_dir, false)
}

fn read_manifest(kg_dir: &Path, tighten: bool) -> Result<Manifest> {
    let manifest_path = kg_dir.join(MANIFEST_FILE_NAME);
    let meta = match std::fs::symlink_metadata(&manifest_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "knowledge graph directory at {} is missing manifest ({})",
                kg_dir.display(),
                MANIFEST_FILE_NAME
            );
        }
        Err(e) => {
            return Err(e).with_context(|| {
                format!("cannot inspect manifest at {}", manifest_path.display())
            });
        }
    };

    if meta.file_type().is_symlink() {
        bail!(
            "manifest at {} must not be a symlink",
            manifest_path.display()
        );
    }
    if !meta.is_file() {
        bail!(
            "manifest at {} is not a regular file",
            manifest_path.display()
        );
    }

    if tighten {
        tighten_permissions(&manifest_path, 0o600);
    }

    let contents = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read manifest at {}", manifest_path.display()))?;

    let manifest: Manifest = serde_json::from_str(&contents).with_context(|| {
        format!(
            "corrupted manifest at {}: invalid JSON",
            manifest_path.display()
        )
    })?;

    manifest
        .validate()
        .with_context(|| format!("invalid manifest at {}", manifest_path.display()))?;

    Ok(manifest)
}

#[derive(Debug, PartialEq, Eq)]
pub enum InitOutcome {
    Created { kg_dir: PathBuf, manifest: Manifest },
    AlreadyInitialized { kg_dir: PathBuf, manifest: Manifest },
}

pub fn init_kg_repository(repo: &Path) -> Result<InitOutcome> {
    init_kg_repository_with_store(repo, None)
}

/// Initialize a knowledge graph store in an explicit directory.
///
/// A relative `store_dir` is resolved against the repository root; the default
/// is `.kg`. The manifest travels with the store.
pub fn init_kg_repository_with_store(repo: &Path, store_dir: Option<&Path>) -> Result<InitOutcome> {
    let repo_dir = resolve_repo_dir(repo)?;
    let kg_dir = resolve_store_dir(&repo_dir, store_dir);

    match std::fs::symlink_metadata(&kg_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!("{} must not be a symlink", kg_dir.display());
            }
            if !meta.is_dir() {
                bail!("{} exists but is not a directory", kg_dir.display());
            }

            tighten_permissions(&kg_dir, 0o700);

            let manifest = read_and_validate_manifest(&kg_dir)?;
            Ok(InitOutcome::AlreadyInitialized { kg_dir, manifest })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&kg_dir).with_context(|| {
                format!(
                    "failed to create knowledge graph directory at {}",
                    kg_dir.display()
                )
            })?;

            let manifest = Manifest::new(SCHEMA_VERSION);
            let manifest_bytes = serde_json::to_vec_pretty(&manifest)
                .context("failed to serialize repository manifest")?;

            let manifest_path = kg_dir.join(MANIFEST_FILE_NAME);
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }

            let mut file = options.open(&manifest_path).with_context(|| {
                format!("failed to create manifest at {}", manifest_path.display())
            })?;
            file.write_all(&manifest_bytes).with_context(|| {
                format!("failed to write manifest at {}", manifest_path.display())
            })?;

            Ok(InitOutcome::Created { kg_dir, manifest })
        }
        Err(e) => Err(e).with_context(|| {
            format!(
                "cannot inspect knowledge graph directory at {}",
                kg_dir.display()
            )
        }),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum StatusOutcome {
    NotInitialized { repo_dir: PathBuf },
    Active { kg_dir: PathBuf, manifest: Manifest },
}

pub fn status_kg_repository(repo: &Path) -> Result<StatusOutcome> {
    status_kg_repository_with_store(repo, None)
}

/// Report the status of a knowledge graph store in an explicit directory.
pub fn status_kg_repository_with_store(
    repo: &Path,
    store_dir: Option<&Path>,
) -> Result<StatusOutcome> {
    let repo_dir = resolve_repo_dir(repo)?;
    let kg_dir = resolve_store_dir(&repo_dir, store_dir);

    match std::fs::symlink_metadata(&kg_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!("{} must not be a symlink", kg_dir.display());
            }
            if !meta.is_dir() {
                bail!("{} exists but is not a directory", kg_dir.display());
            }

            tighten_permissions(&kg_dir, 0o700);

            let manifest = read_and_validate_manifest(&kg_dir)?;
            Ok(StatusOutcome::Active { kg_dir, manifest })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(StatusOutcome::NotInitialized { repo_dir })
        }
        Err(e) => Err(e).with_context(|| {
            format!(
                "cannot inspect knowledge graph directory at {}",
                kg_dir.display()
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_init_with_custom_store_dir_writes_manifest_there() {
        let dir = tempdir().unwrap();
        let store = dir.path().join(".rusty/kg");
        let outcome =
            init_kg_repository_with_store(dir.path(), Some(Path::new(".rusty/kg"))).unwrap();

        match outcome {
            InitOutcome::Created { kg_dir, .. } => assert_eq!(kg_dir, store),
            InitOutcome::AlreadyInitialized { .. } => panic!("expected Created outcome"),
        }
        assert!(store.join(MANIFEST_FILE_NAME).is_file());

        let status =
            status_kg_repository_with_store(dir.path(), Some(Path::new(".rusty/kg"))).unwrap();
        assert!(matches!(status, StatusOutcome::Active { .. }));
        assert!(matches!(
            status_kg_repository(dir.path()).unwrap(),
            StatusOutcome::NotInitialized { .. }
        ));
    }

    #[test]
    fn test_resolve_repo_dir_rejects_missing_path() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("does_not_exist");
        let err = resolve_repo_dir(&missing).unwrap_err();
        assert!(err.to_string().contains("repository path does not exist"));
    }

    #[test]
    fn test_resolve_repo_dir_rejects_file() {
        let dir = tempdir().unwrap();
        let file_path = dir.path().join("repo_file");
        std::fs::write(&file_path, "not a dir").unwrap();
        let err = resolve_repo_dir(&file_path).unwrap_err();
        assert!(
            err.to_string()
                .contains("repository path is not a directory")
        );
    }

    #[test]
    fn test_resolve_repo_dir_rejects_bare_layout() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir(dir.path().join("objects")).unwrap();
        std::fs::create_dir(dir.path().join("refs")).unwrap();

        let err = resolve_repo_dir(dir.path()).unwrap_err();
        assert!(err.to_string().contains("bare"));
        assert!(err.to_string().contains("working tree"));
    }

    #[test]
    fn test_resolve_repo_dir_accepts_working_tree_with_metadata_dir() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir(dir.path().join("objects")).unwrap();
        std::fs::create_dir(dir.path().join("refs")).unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();

        assert_eq!(
            resolve_repo_dir(dir.path()).unwrap(),
            dir.path().canonicalize().unwrap()
        );
    }

    #[test]
    fn test_init_creates_kg_and_manifest_with_restrictive_permissions() {
        let dir = tempdir().unwrap();
        let outcome = init_kg_repository(dir.path()).unwrap();

        let kg_dir = match outcome {
            InitOutcome::Created { kg_dir, manifest } => {
                assert_eq!(manifest.magic, MANIFEST_MAGIC);
                assert_eq!(manifest.schema_version, SCHEMA_VERSION);
                kg_dir
            }
            InitOutcome::AlreadyInitialized { .. } => panic!("expected Created outcome"),
        };

        assert!(kg_dir.is_dir());
        let manifest_path = kg_dir.join(MANIFEST_FILE_NAME);
        assert!(manifest_path.is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::symlink_metadata(&kg_dir)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                dir_mode & 0o777,
                0o700,
                "expected 0700 dir permissions, got {:04o}",
                dir_mode & 0o777
            );

            let file_mode = std::fs::symlink_metadata(&manifest_path)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                file_mode & 0o777,
                0o600,
                "expected 0600 file permissions, got {:04o}",
                file_mode & 0o777
            );
        }

        // Idempotent second init
        let outcome2 = init_kg_repository(dir.path()).unwrap();
        match outcome2 {
            InitOutcome::AlreadyInitialized {
                kg_dir: k2,
                manifest: m2,
            } => {
                assert_eq!(k2, kg_dir);
                assert_eq!(m2.schema_version, SCHEMA_VERSION);
            }
            InitOutcome::Created { .. } => panic!("expected AlreadyInitialized outcome"),
        }
    }

    #[test]
    #[cfg(unix)]
    fn test_init_tightens_existing_permissive_store() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let kg_dir = match init_kg_repository(dir.path()).unwrap() {
            InitOutcome::Created { kg_dir, .. } => kg_dir,
            InitOutcome::AlreadyInitialized { .. } => panic!("expected Created outcome"),
        };
        let manifest_path = kg_dir.join(MANIFEST_FILE_NAME);

        std::fs::set_permissions(&kg_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::set_permissions(&manifest_path, std::fs::Permissions::from_mode(0o666)).unwrap();

        let _ = init_kg_repository(dir.path()).unwrap();

        let dir_mode = std::fs::symlink_metadata(&kg_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = std::fs::symlink_metadata(&manifest_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode, 0o700,
            "expected tightened dir mode, got {dir_mode:04o}"
        );
        assert_eq!(
            file_mode, 0o600,
            "expected tightened manifest mode, got {file_mode:04o}"
        );
    }

    #[test]
    fn test_init_and_status_reject_symlink_kg() {
        let dir = tempdir().unwrap();
        let target_dir = tempdir().unwrap();
        let kg_symlink = dir.path().join(".kg");

        #[cfg(unix)]
        std::os::unix::fs::symlink(target_dir.path(), &kg_symlink).unwrap();

        #[cfg(unix)]
        {
            let init_err = init_kg_repository(dir.path()).unwrap_err();
            assert!(init_err.to_string().contains(".kg must not be a symlink"));

            let status_err = status_kg_repository(dir.path()).unwrap_err();
            assert!(status_err.to_string().contains(".kg must not be a symlink"));
        }
    }

    #[test]
    fn test_init_and_status_reject_file_kg() {
        let dir = tempdir().unwrap();
        let kg_file = dir.path().join(".kg");
        std::fs::write(&kg_file, "regular file").unwrap();

        let init_err = init_kg_repository(dir.path()).unwrap_err();
        assert!(
            init_err
                .to_string()
                .contains(".kg exists but is not a directory")
        );

        let status_err = status_kg_repository(dir.path()).unwrap_err();
        assert!(
            status_err
                .to_string()
                .contains(".kg exists but is not a directory")
        );
    }

    #[test]
    fn test_status_reports_not_initialized() {
        let dir = tempdir().unwrap();
        let outcome = status_kg_repository(dir.path()).unwrap();
        match outcome {
            StatusOutcome::NotInitialized { repo_dir } => {
                assert_eq!(repo_dir, dir.path().canonicalize().unwrap());
            }
            StatusOutcome::Active { .. } => panic!("expected NotInitialized outcome"),
        }
    }

    #[test]
    fn test_status_active_after_init() {
        let dir = tempdir().unwrap();
        init_kg_repository(dir.path()).unwrap();

        let outcome = status_kg_repository(dir.path()).unwrap();
        match outcome {
            StatusOutcome::Active { kg_dir, manifest } => {
                assert_eq!(kg_dir, dir.path().canonicalize().unwrap().join(".kg"));
                assert_eq!(manifest.magic, MANIFEST_MAGIC);
                assert_eq!(manifest.schema_version, SCHEMA_VERSION);
            }
            StatusOutcome::NotInitialized { .. } => panic!("expected Active outcome"),
        }
    }

    #[test]
    fn test_status_detects_missing_manifest() {
        let dir = tempdir().unwrap();
        let kg = dir.path().join(".kg");
        std::fs::create_dir(&kg).unwrap();

        let err = status_kg_repository(dir.path()).unwrap_err();
        assert!(err.to_string().contains("missing manifest"));
    }

    #[test]
    fn test_status_rejects_symlink_manifest() {
        let dir = tempdir().unwrap();
        let kg = dir.path().join(".kg");
        std::fs::create_dir(&kg).unwrap();

        let outside_dir = tempdir().unwrap();
        let outside_manifest = outside_dir.path().join("ext_manifest.json");
        std::fs::write(&outside_manifest, "{}").unwrap();

        let manifest_path = kg.join(MANIFEST_FILE_NAME);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_manifest, &manifest_path).unwrap();
            let err = status_kg_repository(dir.path()).unwrap_err();
            assert!(
                err.to_string().contains("manifest at")
                    && err.to_string().contains("must not be a symlink")
            );
        }
    }

    #[test]
    fn test_status_rejects_corrupted_manifest_json() {
        let dir = tempdir().unwrap();
        let kg = dir.path().join(".kg");
        std::fs::create_dir(&kg).unwrap();
        let manifest_path = kg.join(MANIFEST_FILE_NAME);
        std::fs::write(&manifest_path, "{ not valid json").unwrap();

        let err = status_kg_repository(dir.path()).unwrap_err();
        assert!(err.to_string().contains("corrupted manifest"));
    }

    #[test]
    fn test_status_rejects_invalid_magic() {
        let dir = tempdir().unwrap();
        let kg = dir.path().join(".kg");
        std::fs::create_dir(&kg).unwrap();
        let manifest_path = kg.join(MANIFEST_FILE_NAME);
        let bad_manifest = Manifest {
            magic: "WRONG_MAGIC".to_string(),
            schema_version: SCHEMA_VERSION,
            generator: "kg 0.1.0".to_string(),
        };
        std::fs::write(
            &manifest_path,
            serde_json::to_string(&bad_manifest).unwrap(),
        )
        .unwrap();

        let err = status_kg_repository(dir.path()).unwrap_err();
        assert!(format!("{err:#}").contains("invalid knowledge graph magic"));
    }

    #[test]
    fn test_status_rejects_unsupported_schema_version() {
        let dir = tempdir().unwrap();
        let kg = dir.path().join(".kg");
        std::fs::create_dir(&kg).unwrap();
        let manifest_path = kg.join(MANIFEST_FILE_NAME);
        let bad_manifest = Manifest {
            magic: MANIFEST_MAGIC.to_string(),
            schema_version: 999,
            generator: "kg 0.1.0".to_string(),
        };
        std::fs::write(
            &manifest_path,
            serde_json::to_string(&bad_manifest).unwrap(),
        )
        .unwrap();

        let err = status_kg_repository(dir.path()).unwrap_err();
        assert!(format!("{err:#}").contains("unsupported schema version"));
    }
}
