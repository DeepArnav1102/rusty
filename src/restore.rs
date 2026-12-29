use crate::{
    index::Index,
    objects,
    path_check::safe_join,
    repository::{self, relative_path, resolve, snapshot, write_lock},
    state::{Repository, transaction::Transaction},
};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

pub fn restore(
    repo: &Repository,
    source: Option<String>,
    staged: bool,
    disk: bool,
    paths: Vec<String>,
) -> Result<()> {
    let p = &repo.rusty_dir;
    let _lock = write_lock(p)?;
    let mut index = Index::load(p)?;
    let from = if let Some(rev) = source {
        snapshot(p, &resolve(p, &rev)?)?
    } else if staged {
        repository::get_head_commit(p)?
            .map(|id| snapshot(p, &id))
            .transpose()?
            .unwrap_or_default()
    } else {
        index
            .entries
            .iter()
            .map(|(path, e)| (path.clone(), e.blob_hash.clone()))
            .collect()
    };
    let all: BTreeSet<_> = index.entries.keys().chain(from.keys()).cloned().collect();
    let mut selected = BTreeSet::new();
    for raw in paths {
        let path = relative_path(repo, &raw)?;
        let matches: Vec<_> = all
            .iter()
            .filter(|s| path.is_empty() || **s == path || s.starts_with(&format!("{path}/")))
            .cloned()
            .collect();
        ensure!(!matches.is_empty(), "Path not tracked: {raw}");
        selected.extend(matches);
    }
    let mut tx = Transaction::new(p, "restore");
    for path in selected {
        let blob = from.get(&path);
        if let Some(id) = blob {
            objects::verify(p, "blobs", id)?;
        }
        if disk {
            let file = safe_join(&repo.root, &path)?;
            ensure!(
                index.contains(&path) || !file.try_exists()?,
                "Would overwrite {path}"
            );
            tx.file(&path, blob);
        }
        if staged {
            if let Some(id) = blob {
                index.add(path, id.clone());
            } else {
                index.remove(&path);
            }
        }
    }
    if staged {
        tx.index(&index)?;
    }
    tx.commit()
}
