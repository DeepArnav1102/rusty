use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub blob_hash: String,
    /// Track only the owner's executable bit, never arbitrary permission bits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
}

impl IndexEntry {
    pub fn matches_disk(&self, path: &Path) -> Result<bool> {
        Ok(crate::objects::hash_file(path)? == self.blob_hash
            && executable(&fs::metadata(path)?).is_none_or(|x| x == self.executable))
    }

    /// Content and mode may change independently on opposite branches.
    pub fn merge_mode(&self, base: &Self, theirs: &Self) -> bool {
        if self.executable == base.executable {
            theirs.executable
        } else {
            self.executable
        }
    }

    pub fn merge_independent(&self, base: &Self, theirs: &Self) -> Option<Self> {
        let content = if self.blob_hash == base.blob_hash {
            theirs
        } else if theirs.blob_hash == base.blob_hash || self.blob_hash == theirs.blob_hash {
            self
        } else {
            return None;
        };
        Some(Self {
            blob_hash: content.blob_hash.clone(),
            executable: self.merge_mode(base, theirs),
        })
    }
}

pub fn executable(meta: &fs::Metadata) -> Option<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o100 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub entries: BTreeMap<String, IndexEntry>,
}

impl Index {
    pub fn validate(&self) -> Result<()> {
        for (path, entry) in &self.entries {
            crate::path_check::validate_worktree_path(path)?;
            crate::path_check::validate_object_hash(&entry.blob_hash)?;
            for (end, _) in path.match_indices('/') {
                if self.contains(&path[..end]) {
                    anyhow::bail!("Index file/directory collision at '{path}'");
                }
            }
        }
        Ok(())
    }
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub fn load(repo_path: &Path) -> Result<Self> {
        let index_path = crate::path_check::safe_join(repo_path, "index")?;

        if !index_path.try_exists()? {
            return Ok(Self::new());
        }
        if fs::metadata(&index_path)?.len() == 0 {
            return Ok(Self::new());
        }

        let data = fs::read_to_string(&index_path)?;
        let index: Index = serde_json::from_str(&data)?;
        index.validate()?;
        Ok(index)
    }

    #[cfg(any(test, feature = "knowledge-graph"))]
    pub fn save(&self, repo_path: &Path) -> Result<()> {
        self.validate()?;
        crate::state::index::save_index_atomic(self, repo_path)
    }

    #[cfg(test)]
    pub fn add(&mut self, path: String, blob_hash: String) {
        self.entries.insert(
            path,
            IndexEntry {
                blob_hash,
                executable: false,
            },
        );
    }

    /// Hash into the in-memory index; previews do not publish objects.
    pub fn stage_file(
        &mut self,
        path: &str,
        file: &Path,
        repo: &Path,
        dry_run: bool,
    ) -> Result<bool> {
        let blob_hash = if dry_run {
            crate::objects::hash_file(file)?
        } else {
            crate::objects::hash_objects(file, repo)?
        };
        let executable = executable(&fs::metadata(file)?)
            .unwrap_or_else(|| self.entries.get(path).is_some_and(|e| e.executable));
        let entry = IndexEntry {
            blob_hash,
            executable,
        };
        if self.entries.get(path) == Some(&entry) {
            return Ok(false);
        }
        self.entries.insert(path.into(), entry);
        Ok(true)
    }

    pub fn remove(&mut self, path: &str) {
        self.entries.remove(path);
    }

    pub fn contains(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }

    /// Descendants of a directory, including missing files. The slash keeps
    /// similarly named siblings out of the range; "" denotes the repository.
    pub fn descendants(&self, dir: &str) -> impl Iterator<Item = &String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        self.entries
            .range(prefix.clone()..)
            .take_while(move |(path, _)| path.starts_with(&prefix))
            .map(|(path, _)| path)
    }
}
