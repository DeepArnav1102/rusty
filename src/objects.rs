use anyhow::Result;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

pub fn hash_file(file_path: &Path) -> Result<String> {
    let content = fs::read(file_path)?;

    let mut hasher = Sha256::new();
    hasher.update(&content);

    let hash256 = hasher.finalize();

    Ok(hex::encode(hash256))
}

pub fn hash_objects(file_path: &Path, repo_path: &Path) -> Result<String> {
    let content = fs::read(file_path)?;

    let hash = hash_bytes(&content);

    let blob_path = repo_path.join("objects").join("blobs").join(&hash);

    if !blob_path.exists() {
        fs::write(&blob_path, &content)?;
    }

    Ok(hash)
}

/// SHA-256 hex digest of arbitrary bytes (no object-store write).
pub fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}
