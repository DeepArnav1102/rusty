//! Symbol extraction and deltas for the semantic merge pre-check.
//!
//! Only committed tree blobs are read, never the working tree, so the check
//! describes exactly what each side of a merge would produce.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[cfg(test)]
use anyhow::Result;
use kg::{LanguageRegistry, NodeKind, SourceSpan};
use sha2::{Digest, Sha256};

#[cfg(test)]
use crate::tree::load_tree_files;

/// One definition, keyed by its symbol URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolInfo {
    pub uri: String,
    pub file_path: String,
    pub name: String,
    pub kind: NodeKind,
    pub signature: Option<String>,
    /// Hash of the exact definition body, not the whole file.
    pub body_hash: String,
}

/// Symbols added, removed, or modified between two trees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymbolDelta {
    pub added: BTreeSet<String>,
    pub removed: BTreeSet<String>,
    pub modified: BTreeSet<String>,
}

impl SymbolDelta {
    /// Every URI touched on this side.
    pub fn touched(&self) -> BTreeSet<String> {
        self.added
            .iter()
            .chain(&self.removed)
            .chain(&self.modified)
            .cloned()
            .collect()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }
}

/// Extract non-container definitions from the blobs of one committed tree.
///
/// Also returns the supported source files that could not be read, decoded, or
/// parsed.
///
/// Unsupported extensions are expected and are not reported; only files that
/// looked like source but failed to analyze appear in `skipped`. The merge
/// pre-check surfaces these so a user knows the symbol rules did not see them.
#[cfg(test)]
pub fn symbols_in_tree_with_skipped(
    repo_path: &Path,
    tree: &str,
    paths: &[String],
    registry: &LanguageRegistry,
    repo_name: &str,
) -> Result<(BTreeMap<String, SymbolInfo>, Vec<String>)> {
    let files = load_tree_files(repo_path, tree)?;
    Ok(symbols_in_tree_files_with_skipped(
        repo_path, &files, paths, registry, repo_name,
    ))
}

/// Variant of [`symbols_in_tree_with_skipped`] that reuses an already-loaded
/// `files` map.
pub fn symbols_in_tree_files_with_skipped(
    repo_path: &Path,
    files: &BTreeMap<String, String>,
    paths: &[String],
    registry: &LanguageRegistry,
    repo_name: &str,
) -> (BTreeMap<String, SymbolInfo>, Vec<String>) {
    let mut symbols = BTreeMap::new();
    let mut skipped = Vec::new();

    for path in paths {
        let Some(blob) = files.get(path) else {
            continue;
        };
        let Some(adapter) = registry.adapter_for_path(path) else {
            continue;
        };

        // A parse or encoding failure skips this file. The file-level overlap
        // rule still applies, and one bad file must not abort the merge check.
        let Ok(bytes) = fs::read(repo_path.join("objects").join("blobs").join(blob)) else {
            skipped.push(path.clone());
            continue;
        };
        let Ok(source) = String::from_utf8(bytes) else {
            skipped.push(path.clone());
            continue;
        };
        let Ok(parsed) = adapter.parse_file(repo_name, path, &source) else {
            skipped.push(path.clone());
            continue;
        };

        for node in parsed.nodes {
            if node.kind().is_container() {
                continue;
            }
            let info = SymbolInfo {
                uri: node.uri().to_string(),
                file_path: node.file_path().to_string(),
                name: node.name().to_string(),
                kind: node.kind(),
                signature: node.signature().map(str::to_string),
                body_hash: body_hash(&source, node.span()),
            };
            symbols.insert(info.uri.clone(), info);
        }
    }

    skipped.sort();
    skipped.dedup();
    (symbols, skipped)
}

/// Compare the base and one side for a set of changed paths.
pub fn delta(
    base: &BTreeMap<String, SymbolInfo>,
    side: &BTreeMap<String, SymbolInfo>,
) -> SymbolDelta {
    let mut delta = SymbolDelta::default();

    for (uri, info) in side {
        match base.get(uri) {
            None => {
                delta.added.insert(uri.clone());
            }
            Some(old)
                if old.signature != info.signature
                    || old.body_hash != info.body_hash
                    || old.kind != info.kind
                    || old.name != info.name =>
            {
                delta.modified.insert(uri.clone());
            }
            Some(_) => {}
        }
    }

    for uri in base.keys() {
        if !side.contains_key(uri) {
            delta.removed.insert(uri.clone());
        }
    }

    delta
}

fn body_hash(source: &str, span: SourceSpan) -> String {
    let start = span.byte_start().min(source.len());
    let end = span.byte_end().min(source.len());
    let bytes = source.as_bytes().get(start..end).unwrap_or_default();
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Tree, TreeEntry};
    use tempfile::tempdir;

    fn write_blob(repo_path: &Path, source: &str) -> String {
        let hash = hex::encode(Sha256::digest(source.as_bytes()));
        fs::create_dir_all(repo_path.join("objects").join("blobs")).unwrap();
        fs::write(repo_path.join("objects").join("blobs").join(&hash), source).unwrap();
        hash
    }

    fn write_tree(repo_path: &Path, files: &[(&str, String)]) -> String {
        let entries = files
            .iter()
            .map(|(name, hash)| TreeEntry {
                name: (*name).to_string(),
                object_hash: hash.clone(),
                object_type: "blob".to_string(),
            })
            .collect();
        let data = serde_json::to_vec(&Tree { entries }).unwrap();
        let hash = hex::encode(Sha256::digest(&data));
        fs::create_dir_all(repo_path.join("objects").join("trees")).unwrap();
        fs::write(repo_path.join("objects").join("trees").join(&hash), data).unwrap();
        hash
    }

    fn tree_with_source(repo_path: &Path, source: &str) -> String {
        let blob = write_blob(repo_path, source);
        write_tree(repo_path, &[("lib.rs", blob)])
    }

    fn extract(repo_path: &Path, tree: &str) -> BTreeMap<String, SymbolInfo> {
        let registry = LanguageRegistry::new().unwrap();
        symbols_in_tree_with_skipped(repo_path, tree, &["lib.rs".to_string()], &registry, "repo")
            .unwrap()
            .0
    }

    #[test]
    fn extracts_functions_and_skips_containers() {
        let dir = tempdir().unwrap();
        let tree = tree_with_source(dir.path(), "pub fn save() {}\npub fn load() {}\n");

        let symbols = extract(dir.path(), &tree);

        assert_eq!(symbols.len(), 2);
        assert!(symbols.values().any(|info| info.name == "save"));
        assert!(symbols.values().all(|info| info.kind != NodeKind::File));
    }

    #[test]
    fn delta_detects_added_removed_and_modified() {
        let dir = tempdir().unwrap();
        let base_tree = tree_with_source(
            dir.path(),
            "pub fn kept() {}\npub fn changed() {}\npub fn removed() {}\n",
        );
        let side_tree = tree_with_source(
            dir.path(),
            "pub fn kept() {}\npub fn changed() { work(); }\npub fn added() {}\n",
        );
        let base = extract(dir.path(), &base_tree);
        let side = extract(dir.path(), &side_tree);

        let delta = delta(&base, &side);

        assert_eq!(delta.added.len(), 1);
        assert_eq!(delta.removed.len(), 1);
        assert_eq!(delta.modified.len(), 1);
        assert!(delta.added.iter().any(|uri| uri.contains("added")));
        assert!(delta.removed.iter().any(|uri| uri.contains("removed")));
        assert!(delta.modified.iter().any(|uri| uri.contains("changed")));
        assert_eq!(delta.touched().len(), 3);
    }

    #[test]
    fn identical_tree_has_empty_delta() {
        let dir = tempdir().unwrap();
        let tree = tree_with_source(dir.path(), "pub fn save() {}\n");
        let base = extract(dir.path(), &tree);
        let side = extract(dir.path(), &tree);

        assert!(delta(&base, &side).is_empty());
    }

    #[test]
    fn comment_only_change_is_not_a_symbol_delta() {
        let dir = tempdir().unwrap();
        let base_tree = tree_with_source(dir.path(), "// one\npub fn save() {}\n");
        let side_tree = tree_with_source(dir.path(), "// two\npub fn save() {}\n");
        let base = extract(dir.path(), &base_tree);
        let side = extract(dir.path(), &side_tree);

        assert!(delta(&base, &side).is_empty());
    }

    #[test]
    fn non_source_and_missing_paths_are_skipped() {
        let dir = tempdir().unwrap();
        let tree = tree_with_source(dir.path(), "pub fn save() {}\n");
        let registry = LanguageRegistry::new().unwrap();

        let (symbols, skipped) = symbols_in_tree_with_skipped(
            dir.path(),
            &tree,
            &["README.md".to_string(), "missing.rs".to_string()],
            &registry,
            "repo",
        )
        .unwrap();

        assert!(symbols.is_empty());
        assert!(skipped.is_empty());
    }
}
