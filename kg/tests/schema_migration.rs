//! Public-API coverage for the physical schema migration policy.
//!
//! The policy is:
//! - a store at the current version opens read-only or writable;
//! - an older store is refused by `open_existing` and migrated by `open` after
//!   writing a byte-for-byte backup;
//! - a newer store is refused by both paths with a clear upgrade message;
//! - corrupt version metadata is reported, never guessed.

use kg::{
    CodeEntityNode, GraphStore, META_SCHEMA_VERSION, NodeKind, STORAGE_SCHEMA_VERSION, SourceSpan,
    StorageError, SymbolUri, migration_backup_path,
};

fn seed_store(path: &std::path::Path) -> SymbolUri {
    let store = GraphStore::open(path).unwrap();
    let uri = SymbolUri::new("migrate", "src/a.rs", None, "run", "fn").unwrap();
    let node = CodeEntityNode::try_new(
        uri.clone(),
        "run",
        NodeKind::Function,
        "src/a.rs",
        "rust",
        SourceSpan::zero(),
    )
    .unwrap();
    store.save_batch(&[node], &[]).unwrap();
    store.set_meta(META_SCHEMA_VERSION, "0").unwrap();
    uri
}

#[test]
fn current_store_opens_read_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.redb");
    {
        let store = GraphStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), STORAGE_SCHEMA_VERSION);
    }

    let store = GraphStore::open_existing(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), STORAGE_SCHEMA_VERSION);
    store.verify().unwrap();
}

#[test]
fn older_store_is_refused_by_read_only_open_and_migrated_by_writer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.redb");
    let uri = seed_store(&path);

    let error = GraphStore::open_existing(&path).unwrap_err();
    assert!(matches!(
        error,
        StorageError::SchemaTooOld {
            found: 0,
            supported: STORAGE_SCHEMA_VERSION
        }
    ));
    assert!(
        error
            .to_string()
            .contains("run a writer command to migrate")
    );

    let backup = migration_backup_path(&path, 0);
    assert!(!backup.exists());

    let migrated = GraphStore::open(&path).unwrap();
    assert_eq!(migrated.schema_version().unwrap(), STORAGE_SCHEMA_VERSION);
    assert_eq!(migrated.node_count().unwrap(), 1);
    assert!(migrated.get_node(&uri).unwrap().is_some());
    assert!(backup.is_file(), "migration must leave a backup");
    assert!(std::fs::metadata(&backup).unwrap().len() > 0);
    migrated.verify().unwrap();
}

#[test]
fn newer_store_is_refused_by_both_paths() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.redb");
    {
        let store = GraphStore::open(&path).unwrap();
        store
            .set_meta(
                META_SCHEMA_VERSION,
                &(STORAGE_SCHEMA_VERSION + 1).to_string(),
            )
            .unwrap();
    }

    let write_error = GraphStore::open(&path).unwrap_err();
    assert!(matches!(
        write_error,
        StorageError::SchemaTooNew {
            found,
            supported: STORAGE_SCHEMA_VERSION
        } if found == STORAGE_SCHEMA_VERSION + 1
    ));
    assert!(write_error.to_string().contains("upgrade kg"));

    let read_error = GraphStore::open_existing(&path).unwrap_err();
    assert!(matches!(read_error, StorageError::SchemaTooNew { .. }));
}

#[test]
fn corrupt_version_text_is_reported() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.redb");
    {
        let store = GraphStore::open(&path).unwrap();
        store.set_meta(META_SCHEMA_VERSION, "one").unwrap();
    }

    for error in [
        GraphStore::open(&path).unwrap_err(),
        GraphStore::open_existing(&path).unwrap_err(),
    ] {
        assert!(matches!(
            error,
            StorageError::CorruptMetadata { ref key, .. } if key == META_SCHEMA_VERSION
        ));
    }
}
