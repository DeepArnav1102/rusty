use crate::path_check::{safe_join, validate_object_hash};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

pub fn hash_input(file: Option<String>, kind: &str, hash_only: bool) -> Result<String> {
    let bytes = if let Some(file) = file {
        fs::read(file)?
    } else {
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut data)?;
        data
    };
    if hash_only {
        return Ok(hash_bytes(&bytes));
    }
    let p = crate::find_repo_path()?;
    let _guard = crate::repository::write_lock(&p)?;
    match kind {
        "tree" => {
            let tree: crate::tree::Tree = serde_json::from_slice(&bytes)?;
            let mut names = std::collections::HashSet::new();
            for e in tree.entries {
                crate::path_check::validate_component(&e.name)?;
                crate::path_check::validate_worktree_path(&e.name)?;
                ensure!(
                    names.insert(e.name) && matches!(e.object_type.as_str(), "tree" | "blob"),
                    "Invalid tree entry"
                );
                verify(&p, &format!("{}s", e.object_type), &e.object_hash)?;
            }
        }
        "commit" => {
            let (c, _) = crate::commit::parse_commit(&bytes, &hash_bytes(&bytes))?;
            ensure!(!c.message.trim().is_empty(), "Invalid commit message");
            verify(&p, "trees", &c.tree)?;
            for id in c.parents {
                verify(&p, "commits", &id)?;
            }
        }
        "blob" => {}
        _ => anyhow::bail!("Invalid object type"),
    }
    publish(&p, &format!("{kind}s"), &bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectType {
    Commit,
    Tree,
    Blob,
}

impl ObjectType {
    pub fn name(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Tree => "tree",
            Self::Blob => "blob",
        }
    }
}

impl std::fmt::Display for ObjectType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

pub fn verify(repo: &Path, dir: &str, hash: &str) -> Result<()> {
    validate_object_hash(hash)?;
    let path = safe_join(repo, &format!("objects/{dir}/{hash}"))?;
    ensure!(
        path.is_file() && hash_file(&path)? == hash,
        "Missing or corrupt object {dir}/{hash}"
    );
    Ok(())
}

/// Object names are immutable. Never cover up pre-existing corruption.
pub fn publish(repo: &Path, dir: &str, bytes: &[u8]) -> Result<String> {
    ensure!(
        matches!(dir, "blobs" | "trees" | "commits"),
        "Unknown object store"
    );
    let hash = hash_bytes(bytes);
    let path = safe_join(repo, &format!("objects/{dir}/{hash}"))?;
    if path.try_exists()? {
        verify(repo, dir, &hash)?;
    } else {
        crate::state::index::write_bytes_atomic(&path, bytes)?;
    }
    Ok(hash)
}

pub fn hash_file(file_path: &Path) -> Result<String> {
    use std::io::{BufRead, BufReader};
    let mut reader = BufReader::new(fs::File::open(file_path)?);
    let mut hasher = Sha256::new();
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            break;
        }
        hasher.update(bytes);
        let len = bytes.len();
        reader.consume(len);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn hash_objects(file_path: &Path, repo_path: &Path) -> Result<String> {
    let content = fs::read(file_path)?;

    publish(repo_path, "blobs", &content)
}

/// SHA-256 hex digest of arbitrary bytes (no object-store write).
pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}
