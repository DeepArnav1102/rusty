//! VCS lifecycle hooks that keep the knowledge graph in sync.
//!
//! Every hook runs **after** the durable VCS write (repository creation, commit
//! ref update, or checkout restore). By default a graph failure only prints a
//! warning; `kg.required = true` turns it into an error so CI notices. A panic
//! is caught at the boundary and can never unwind through the VCS operation.

use std::path::Path;

use anyhow::{Result, anyhow};

use super::changes;
use super::config::KgConfig;
use super::repo_root;

/// Run one integration entry point behind a panic boundary.
///
/// `required` mirrors `kg.required`: when true the original error (or a panic
/// description) is returned; otherwise it becomes a warning and `Ok(None)`.
pub fn guarded<T>(label: &str, required: bool, f: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(value)) => Ok(Some(value)),
        Ok(Err(error)) => handle(label, required, error),
        Err(_) => handle(label, required, anyhow!("knowledge graph panicked")),
    }
}

fn handle<T>(label: &str, required: bool, error: anyhow::Error) -> Result<Option<T>> {
    if required {
        Err(error.context(format!("knowledge graph {label} failed")))
    } else {
        eprintln!("warning: knowledge graph {label} failed: {error:#}");
        Ok(None)
    }
}

pub(super) fn open_engine(repo_root: &Path, config: &KgConfig) -> Result<kg::Engine> {
    Ok(kg::Engine::open_with_config(
        repo_root,
        config.engine_config(),
    )?)
}

/// Create the graph store after `.rusty` has been written.
pub fn on_init(repo_root: &Path, config: &KgConfig) -> Result<()> {
    let policy = config.policy();

    guarded("init", policy.required, || {
        if !policy.enabled {
            return Ok(());
        }

        match kg::init_kg_repository_with_store(repo_root, Some(config.store_dir.as_path())) {
            Ok(kg::InitOutcome::Created { kg_dir, .. }) => {
                println!("Initialized knowledge graph at {}", kg_dir.display());
            }
            Ok(kg::InitOutcome::AlreadyInitialized { .. }) => {}
            Err(error) => return Err(error),
        }

        // The init API writes the manifest; opening the engine creates
        // `graph.redb` and validates that the layout is usable.
        drop(open_engine(repo_root, config)?);
        Ok(())
    })
    .map(|_| ())
}

pub(super) fn stale_sentinel_path(repo_root: &Path, config: &KgConfig) -> std::path::PathBuf {
    config.engine_config().resolve_store_dir(repo_root).join("STALE")
}

fn record_stale_sentinel(repo_root: &Path, config: &KgConfig) {
    let path = stale_sentinel_path(repo_root, config);
    if path.parent().is_some_and(|dir| dir.is_dir()) {
        let _ = std::fs::write(&path, b"stale\n");
    }
}

fn clear_stale_sentinel(repo_root: &Path, config: &KgConfig) {
    let path = stale_sentinel_path(repo_root, config);
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
}

/// Single reconcile seam for every operation that moves `HEAD` to `target_hash`.
///
/// Always diffs committed trees and feeds committed blob contents to `kg`,
/// never reading untracked or uncommitted files from the working tree.
pub(super) fn reconcile_to_commit(
    repo_path: &Path,
    target_hash: &str,
    event: kg::HookEvent,
    config: &KgConfig,
) -> Result<()> {
    let root = repo_root(repo_path);
    let target = crate::commit::get_commit(repo_path, target_hash)?;
    let mut engine = match open_engine(root, config) {
        Ok(engine) => engine,
        Err(error) => {
            record_stale_sentinel(root, config);
            return Err(error);
        }
    };

    let cursor_tree = engine
        .store()
        .last_commit()
        .ok()
        .flatten()
        .and_then(|hash| crate::commit::get_commit(repo_path, &hash).ok())
        .map(|commit| commit.tree);

    let target_files = crate::tree::load_tree_files(repo_path, &target.tree)?;
    let cursor_files = match cursor_tree.as_deref() {
        Some(tree) => crate::tree::load_tree_files(repo_path, tree)?,
        None => std::collections::BTreeMap::new(),
    };

    let diff = changes::diff_tree_maps(&cursor_files, &target_files);
    if diff.is_empty() {
        if !changes::verify_tree_manifest_from_files(&engine, &target_files)? {
            engine.index_repository()?;
        }
        engine.store().set_last_commit(target_hash)?;
        engine.store().set_stale(false)?;
        clear_stale_sentinel(root, config);
    } else {
        let change_set = changes::build_hook_changes_from_files(
            &engine,
            repo_path,
            &diff,
            &target.tree,
            &target_files,
        )?;
        let has_non_utf8 = !change_set.skipped_non_utf8.is_empty();
        let has_changes = !change_set.changes.is_empty();
        let mut request =
            kg::HookRequest::new(kg::VcsKind::Rusty, event).with_changes(change_set.changes);
        if has_non_utf8 {
            eprintln!(
                "warning: knowledge graph skipped {} non-UTF-8 source file(s): {}",
                change_set.skipped_non_utf8.len(),
                change_set.skipped_non_utf8.join(", ")
            );
        } else {
            request = request.with_commit(target_hash);
        }
        let run_hook_failed = if has_changes {
            !engine.run_hook(&request)?.failures.is_empty()
        } else {
            false
        };
        let is_stale = has_non_utf8 || run_hook_failed;
        engine.store().set_stale(is_stale)?;
        if is_stale {
            record_stale_sentinel(root, config);
        } else {
            clear_stale_sentinel(root, config);
        }
    }

    Ok(())
}

/// Apply the files changed by a commit, then advance the `last_commit` cursor.
pub fn on_commit(repo_path: &Path, commit_hash: &str, config: &KgConfig) -> Result<()> {
    if !config.enabled {
        return Ok(());
    }

    guarded("commit", config.required, || {
        reconcile_to_commit(repo_path, commit_hash, kg::HookEvent::PostCommit, config)
    })
    .map(|_| ())
}

/// Apply the tree difference after checkout has restored files and moved HEAD.
pub fn on_checkout(
    repo_path: &Path,
    _old_head: Option<&str>,
    target_hash: &str,
    config: &KgConfig,
) -> Result<()> {
    if !config.enabled {
        return Ok(());
    }

    guarded("checkout", config.required, || {
        reconcile_to_commit(repo_path, target_hash, kg::HookEvent::PostCheckout, config)
    })
    .map(|_| ())
}

/// Reconcile the knowledge graph after `reset` or `recover reset` moves HEAD.
pub fn on_reset(repo_path: &Path, target_hash: Option<&str>, config: &KgConfig) -> Result<()> {
    if !config.enabled {
        return Ok(());
    }

    let Some(target_hash) = target_hash else {
        return Ok(());
    };

    guarded("reset", config.required, || {
        reconcile_to_commit(repo_path, target_hash, kg::HookEvent::PostCheckout, config)
    })
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Index;
    use crate::objects::hash_objects;
    use std::fs;
    use tempfile::tempdir;

    fn write_and_stage(repo_root: &Path, repo_path: &Path, rel: &str, content: &str) {
        let full = repo_root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, content).unwrap();

        let hash = hash_objects(&full, repo_path).unwrap();
        let mut index = Index::load(repo_path).unwrap();
        index.add(rel.to_string(), hash);
        index.save(repo_path).unwrap();
    }

    fn engine(repo_root: &Path, config: &KgConfig) -> kg::Engine {
        open_engine(repo_root, config).unwrap()
    }

    fn has_symbol(engine: &kg::Engine, file: &str, name: &str) -> bool {
        engine.graph().find_nodes_by_file(file).iter().any(|index| {
            engine
                .graph()
                .get_node(*index)
                .is_some_and(|node| node.name() == name)
        })
    }

    #[test]
    fn guarded_warns_and_continues_by_default() {
        let result: Result<Option<()>> = guarded("commit", false, || Err(anyhow!("boom")));
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn guarded_returns_error_when_required() {
        let result: Result<Option<()>> = guarded("commit", true, || Err(anyhow!("boom")));
        let error = result.unwrap_err();
        assert!(error.to_string().contains("knowledge graph commit failed"));
    }

    #[test]
    fn guarded_catches_panics() {
        let result: Result<Option<()>> = guarded("checkout", true, || panic!("kaboom"));
        let error = result.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("knowledge graph checkout failed")
        );
    }

    #[test]
    fn init_creates_store_and_manifest() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();

        assert!(repo_path.join("kg").join("manifest.json").is_file());
        assert!(repo_path.join("kg").join("graph.redb").is_file());
    }

    #[test]
    fn commit_indexes_new_files_and_advances_cursor() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        write_and_stage(dir.path(), &repo_path, "lib.rs", "pub fn save() {}\n");

        let commit = crate::commit::create_commit(&repo_path, "initial".to_string()).unwrap();

        let config = KgConfig::default();
        let engine = engine(dir.path(), &config);
        assert!(has_symbol(&engine, "lib.rs", "save"));
        assert_eq!(
            engine.store().last_commit().unwrap().as_deref(),
            Some(commit.as_str())
        );
    }

    #[test]
    fn checkout_moves_graph_to_the_target_tree() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();

        write_and_stage(dir.path(), &repo_path, "a.rs", "pub fn alpha() {}\n");
        let first = crate::commit::create_commit(&repo_path, "first".to_string()).unwrap();
        fs::write(repo_path.join("refs").join("heads").join("feature"), &first).unwrap();

        write_and_stage(dir.path(), &repo_path, "a.rs", "pub fn beta() {}\n");
        write_and_stage(dir.path(), &repo_path, "b.rs", "pub fn extra() {}\n");
        crate::commit::create_commit(&repo_path, "second".to_string()).unwrap();

        let config = KgConfig::default();
        {
            let engine = engine(dir.path(), &config);
            assert!(!engine.graph().find_nodes_by_file("b.rs").is_empty());
        }

        crate::checkout::checkout(&repo_path, "feature").unwrap();

        let engine = engine(dir.path(), &config);
        assert!(engine.graph().find_nodes_by_file("b.rs").is_empty());
        assert!(has_symbol(&engine, "a.rs", "alpha"));
        assert!(!has_symbol(&engine, "a.rs", "beta"));
        assert_eq!(
            engine.store().last_commit().unwrap().as_deref(),
            Some(first.as_str())
        );
    }

    #[test]
    fn empty_diff_recovers_drifted_manifest_before_stamping() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        write_and_stage(dir.path(), &repo_path, "a.rs", "pub fn alpha() {}\n");
        let first = crate::commit::create_commit(&repo_path, "first".to_string()).unwrap();

        // Drift the graph store directly while leaving last_commit at `first`.
        let config = KgConfig::default();
        {
            fs::write(dir.path().join("a.rs"), "pub fn drifted() {}\n").unwrap();
            let mut eng = open_engine(dir.path(), &config).unwrap();
            eng.update_file("a.rs").unwrap();
            assert!(has_symbol(&eng, "a.rs", "drifted"));
            assert!(!has_symbol(&eng, "a.rs", "alpha"));
        }

        // Restore working tree to `first`'s content and reconcile an empty-diff commit.
        fs::write(dir.path().join("a.rs"), "pub fn alpha() {}\n").unwrap();
        let first_commit = crate::commit::get_commit(&repo_path, &first).unwrap();
        let empty_commit = crate::commit::Commit {
            tree: first_commit.tree,
            message: "empty".to_string(),
            parents: vec![first.clone()],
        };
        let data = serde_json::to_vec(&empty_commit).unwrap();
        let empty_hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&data));
        fs::write(
            repo_path.join("objects").join("commits").join(&empty_hash),
            data,
        )
        .unwrap();

        reconcile_to_commit(&repo_path, &empty_hash, kg::HookEvent::PostCommit, &config).unwrap();

        let eng = engine(dir.path(), &config);
        assert!(has_symbol(&eng, "a.rs", "alpha"));
        assert!(!has_symbol(&eng, "a.rs", "drifted"));
        assert_eq!(
            eng.store().last_commit().unwrap().as_deref(),
            Some(empty_hash.as_str())
        );
        assert!(!eng.store().is_stale().unwrap());
    }

    #[test]
    fn non_utf8_commit_marks_stale_and_does_not_advance_cursor() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        write_and_stage(dir.path(), &repo_path, "good.rs", "pub fn ok() {}\n");
        let first = crate::commit::create_commit(&repo_path, "first".to_string()).unwrap();

        let bad = dir.path().join("bad.rs");
        fs::write(&bad, [0xff, 0xfe, 0xfd]).unwrap();
        let mut index = Index::load(&repo_path).unwrap();
        let hash = hash_objects(&bad, &repo_path).unwrap();
        index.add("bad.rs".to_string(), hash);
        index.save(&repo_path).unwrap();

        let second = crate::commit::create_commit(&repo_path, "add bad".to_string()).unwrap();
        assert_ne!(first, second);

        let config = KgConfig::default();
        let eng = engine(dir.path(), &config);
        assert_eq!(
            eng.store().last_commit().unwrap().as_deref(),
            Some(first.as_str())
        );
        assert!(eng.store().is_stale().unwrap());
    }

    #[test]
    fn on_init_respects_disabled_policy_inside_guarded() {
        let dir = tempdir().unwrap();
        let cfg = KgConfig {
            enabled: false,
            required: true,
            ..KgConfig::default()
        };
        on_init(dir.path(), &cfg).unwrap();
        assert!(!dir.path().join(".rusty").join("kg").exists());
    }
}
