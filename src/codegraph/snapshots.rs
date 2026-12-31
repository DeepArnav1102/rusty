//! Build from immutable commit objects, using the same ignore and coverage
//! rules for revision exports and published graph generations.
use super::{config::KgConfig, hooks, repo_root};
use anyhow::{Context, Result, ensure};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

pub(super) fn install(repo: &Path, config: &KgConfig, id: &str) -> Result<()> {
    let root = repo_root(repo);
    let commit = crate::commit::get_commit(repo, id)?;
    let files = crate::tree::load_tree_files(repo, &commit.tree)?;
    kg::init_kg_repository_with_store(root, Some(&config.store_dir))?;
    kg::Engine::rebuild_with(root, config.engine_config(), |engine| {
        hooks::sync_snapshot(engine, repo, config, id, &files, usize::MAX)
    })?;
    hooks::clear_stale_sentinel(root, config);
    Ok(())
}

pub(super) fn isolated(
    repo: &Path,
    config: &KgConfig,
    id: &str,
    scratch: &Path,
) -> Result<kg::Engine> {
    let commit = crate::commit::get_commit(repo, id)?;
    let files = crate::tree::load_tree_files(repo, &commit.tree)?;
    isolated_files(repo, config, id, &files, scratch)
}

pub(super) fn isolated_files(
    repo: &Path,
    config: &KgConfig,
    id: &str,
    files: &std::collections::BTreeMap<String, String>,
    scratch: &Path,
) -> Result<kg::Engine> {
    let mut settings = config.engine_config();
    settings.store_dir = scratch.canonicalize()?;
    let mut engine = kg::Engine::open_with_config(repo_root(repo), settings)?;
    hooks::sync_snapshot(&mut engine, repo, config, id, files, usize::MAX)?;
    engine.store().verify()?;
    Ok(engine)
}

/// Resolve paths relative to the command's current directory. Check the
/// canonical parent too, so a directory alias cannot redirect into the store.
pub(super) fn destination(repo: &Path, config: &KgConfig, path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("Expected an output filename")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .with_context(|| format!("Cannot access output directory {}", parent.display()))?;
    ensure!(parent.is_dir(), "Expected an output directory");
    let dest = parent.join(name);
    let root = repo_root(repo);
    let store = config.engine_config().resolve_store_dir(root);
    ensure!(
        !dest.starts_with(&store)
            && !parent.ancestors().any(crate::repository::bare_layout)
            && !dest.components().any(|part| {
                let part = part.as_os_str();
                part.eq_ignore_ascii_case(".git") || part.eq_ignore_ascii_case(".rusty")
            }),
        "Cannot export into repository metadata or the graph store"
    );
    ensure!(
        crate::state::worktree::file_type(&dest)?.is_none(),
        "Output already exists: {}",
        dest.display()
    );
    if let Ok(relative) = dest.strip_prefix(root) {
        let index = crate::index::Index::load(repo)?;
        ensure!(
            !index.entries.keys().any(|file| {
                let tracked = Path::new(file);
                tracked.starts_with(relative) || relative.starts_with(tracked)
            }),
            "Output overlaps a tracked path"
        );
    }
    Ok(dest)
}

/// Keep partial output private. A file created after validation must win.
pub(super) fn publish(
    path: &Path,
    render: impl FnOnce(&mut BufWriter<&mut std::fs::File>) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().context("Missing output directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(tmp.as_file_mut());
        render(&mut writer)?;
        writer.flush()?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .with_context(|| format!("Cannot publish export to {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_export_removes_temporary_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        publish(&out, |writer| {
            writer.write_all(b"partial")?;
            writer.flush()?;
            assert!(!out.exists());
            anyhow::bail!("interrupted export")
        })
        .unwrap_err();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    #[test]
    fn competing_file_is_preserved_at_publication() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        publish(&out, |writer| {
            writer.write_all(b"graph")?;
            std::fs::write(&out, b"other")?;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(std::fs::read(out).unwrap(), b"other");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
