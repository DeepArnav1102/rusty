//! Symbol extraction and deltas for the semantic merge pre-check.
//!
//! Only committed tree blobs are read, never the working tree, so the check
//! describes exactly what each side of a merge would produce.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(test)]
use anyhow::Result;
use kg::{LanguageRegistry, NodeKind, SourceSpan};
use rayon::prelude::*;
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

/// Cumulative hit/miss counters for one parse cache (shared across clones).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SymbolParseCacheStats {
    pub hits: usize,
    pub misses: usize,
}

#[derive(Debug, Default)]
struct CacheCounters {
    hits: AtomicUsize,
    misses: AtomicUsize,
}

/// Safe cross-commit parse cache keyed by blob hash and the path/repository
/// context embedded in symbol URIs.
///
/// A new blob content always has a new hash and therefore a new entry; the
/// cache never returns symbols parsed from different bytes. Path and repository
/// name are part of the key because they are part of every generated URI.
#[derive(Debug, Default, Clone)]
pub struct SymbolParseCache {
    entries: Arc<Mutex<HashMap<SymbolCacheKey, Arc<Vec<SymbolInfo>>>>>,
    counters: Arc<CacheCounters>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SymbolCacheKey {
    blob_hash: String,
    repo_name: String,
    file_path: String,
}

impl SymbolParseCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, key: &SymbolCacheKey) -> Option<Arc<Vec<SymbolInfo>>> {
        let found = self
            .entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(key)
            .cloned();
        if found.is_some() {
            self.counters.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.counters.misses.fetch_add(1, Ordering::Relaxed);
        }
        found
    }

    fn insert(&self, key: SymbolCacheKey, symbols: Arc<Vec<SymbolInfo>>) {
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(key, symbols);
    }

    /// Cumulative cache hits and misses since creation (or the last reset).
    pub fn stats(&self) -> SymbolParseCacheStats {
        SymbolParseCacheStats {
            hits: self.counters.hits.load(Ordering::Relaxed),
            misses: self.counters.misses.load(Ordering::Relaxed),
        }
    }

    /// Reset hit/miss counters without discarding cached entries.
    pub fn reset_stats(&self) {
        self.counters.hits.store(0, Ordering::Relaxed);
        self.counters.misses.store(0, Ordering::Relaxed);
    }
}

/// Variant of [`symbols_in_tree_with_skipped`] that reuses an already-loaded
/// `files` map and a per-merge parse cache.
pub fn symbols_in_tree_files_with_skipped_cached(
    repo_path: &Path,
    files: &BTreeMap<String, String>,
    paths: &[String],
    registry: &LanguageRegistry,
    repo_name: &str,
    cache: &SymbolParseCache,
) -> (BTreeMap<String, SymbolInfo>, Vec<String>) {
    // Read/parse blobs in parallel; merge in input order and keep the final
    // `symbols`/`skipped` containers sorted so output is deterministic.
    let results: Vec<(String, Arc<Vec<SymbolInfo>>, bool)> = paths
        .par_iter()
        .map(|path| {
            let Some(blob) = files.get(path) else {
                return (path.clone(), Arc::new(Vec::new()), false);
            };
            let Some(adapter) = registry.adapter_for_path(path) else {
                return (path.clone(), Arc::new(Vec::new()), false);
            };

            let key = SymbolCacheKey {
                blob_hash: blob.clone(),
                repo_name: repo_name.to_string(),
                file_path: path.clone(),
            };
            if let Some(cached) = cache.get(&key) {
                return (path.clone(), cached, false);
            }

            // A parse or encoding failure skips this file. The file-level
            // overlap rule still applies, and one bad file must not abort the
            // merge check.
            let Ok(bytes) = fs::read(repo_path.join("objects").join("blobs").join(blob)) else {
                return (path.clone(), Arc::new(Vec::new()), true);
            };
            let Ok(source) = String::from_utf8(bytes) else {
                return (path.clone(), Arc::new(Vec::new()), true);
            };
            let Ok(parsed) = adapter.parse_file(repo_name, path, &source) else {
                return (path.clone(), Arc::new(Vec::new()), true);
            };

            let mut infos = Vec::new();
            for node in parsed.nodes {
                if node.kind().is_container() {
                    continue;
                }
                infos.push(SymbolInfo {
                    uri: node.uri().to_string(),
                    file_path: node.file_path().to_string(),
                    name: node.name().to_string(),
                    kind: node.kind(),
                    signature: node.signature().map(str::to_string),
                    body_hash: body_hash(&source, node.span()),
                });
            }
            let infos = Arc::new(infos);
            cache.insert(key, Arc::clone(&infos));
            (path.clone(), infos, false)
        })
        .collect();

    let mut symbols = BTreeMap::new();
    let mut skipped = Vec::new();
    for (path, infos, failed) in results {
        if failed {
            skipped.push(path);
        }
        for info in infos.iter() {
            symbols.insert(info.uri.clone(), info.clone());
        }
    }

    skipped.sort();
    skipped.dedup();
    (symbols, skipped)
}

/// Variant of [`symbols_in_tree_with_skipped`] that reuses an already-loaded
/// `files` map.
#[allow(dead_code)]
pub fn symbols_in_tree_files_with_skipped(
    repo_path: &Path,
    files: &BTreeMap<String, String>,
    paths: &[String],
    registry: &LanguageRegistry,
    repo_name: &str,
) -> (BTreeMap<String, SymbolInfo>, Vec<String>) {
    let cache = SymbolParseCache::new();
    symbols_in_tree_files_with_skipped_cached(
        repo_path, files, paths, registry, repo_name, &cache,
    )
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

    #[test]
    fn parallel_symbol_extraction_is_deterministic_and_reports_skipped() {
        let dir = tempdir().unwrap();
        let blobs = dir.path().join("objects").join("blobs");
        fs::create_dir_all(&blobs).unwrap();

        let mut files = BTreeMap::new();
        for (path, source) in [
            ("src/z.rs", "pub fn zed() {}\n"),
            ("src/a.rs", "pub fn alpha() {}\n"),
            ("src/m.rs", "pub fn middle() {}\n"),
        ] {
            let hash = hex::encode(Sha256::digest(source.as_bytes()));
            fs::write(blobs.join(&hash), source).unwrap();
            files.insert(path.to_string(), hash);
        }
        let bad_bytes = [0xff_u8, 0xfe, 0xfd];
        let bad_hash = hex::encode(Sha256::digest(bad_bytes));
        fs::write(blobs.join(&bad_hash), bad_bytes).unwrap();
        files.insert("src/bad.rs".to_string(), bad_hash);
        files.insert("src/missing.rs".to_string(), "deadbeef".to_string());

        let registry = LanguageRegistry::new().unwrap();
        let paths: Vec<String> = [
            "src/z.rs",
            "README.md",
            "src/bad.rs",
            "src/a.rs",
            "src/missing.rs",
            "src/m.rs",
            "src/unknown.rs",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();

        let (first_symbols, first_skipped) = symbols_in_tree_files_with_skipped(
            dir.path(),
            &files,
            &paths,
            &registry,
            "repo",
        );
        let (second_symbols, second_skipped) = symbols_in_tree_files_with_skipped(
            dir.path(),
            &files,
            &paths,
            &registry,
            "repo",
        );

        assert_eq!(first_symbols, second_symbols);
        assert_eq!(first_skipped, second_skipped);
        assert_eq!(
            first_symbols
                .values()
                .map(|info| info.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "middle", "zed"]
        );
        assert_eq!(
            first_skipped,
            vec!["src/bad.rs".to_string(), "src/missing.rs".to_string()]
        );
    }

    #[test]
    fn parse_cache_reuses_blob_hash_across_commits() {
        let dir = tempdir().unwrap();
        let source = "pub fn cached() {}\n";
        let hash = write_blob(dir.path(), source);
        let files = BTreeMap::from([("src/lib.rs".to_string(), hash.clone())]);
        let paths = vec!["src/lib.rs".to_string()];
        let registry = LanguageRegistry::new().unwrap();
        let cache = SymbolParseCache::new();

        let (first_symbols, first_skipped) = symbols_in_tree_files_with_skipped_cached(
            dir.path(),
            &files,
            &paths,
            &registry,
            "repo",
            &cache,
        );
        assert!(first_symbols.values().any(|info| info.name == "cached"));
        assert!(first_skipped.is_empty());

        // Even if the blob object is gone, an identical tree entry with the
        // same hash and path is served from the cache.
        fs::remove_file(dir.path().join("objects").join("blobs").join(&hash)).unwrap();
        let (second_symbols, second_skipped) = symbols_in_tree_files_with_skipped_cached(
            dir.path(),
            &files,
            &paths,
            &registry,
            "repo",
            &cache,
        );
        assert_eq!(second_symbols, first_symbols);
        assert!(second_skipped.is_empty());

        // Without a cache the missing blob is reported as skipped.
        let (uncached_symbols, uncached_skipped) = symbols_in_tree_files_with_skipped(
            dir.path(),
            &files,
            &paths,
            &registry,
            "repo",
        );
        assert!(uncached_symbols.is_empty());
        assert_eq!(uncached_skipped, paths);
    }

    #[test]
    fn parse_cache_invalidates_when_blob_hash_changes() {
        let dir = tempdir().unwrap();
        let old_hash = write_blob(dir.path(), "pub fn old_symbol() {}\n");
        let new_hash = write_blob(dir.path(), "pub fn new_symbol() {}\n");
        assert_ne!(old_hash, new_hash);

        let registry = LanguageRegistry::new().unwrap();
        let cache = SymbolParseCache::new();
        let path = vec!["src/lib.rs".to_string()];

        let old_files = BTreeMap::from([("src/lib.rs".to_string(), old_hash)]);
        let (old_symbols, old_skipped) = symbols_in_tree_files_with_skipped_cached(
            dir.path(),
            &old_files,
            &path,
            &registry,
            "repo",
            &cache,
        );
        assert_eq!(
            old_symbols
                .values()
                .map(|info| info.name.as_str())
                .collect::<Vec<_>>(),
            vec!["old_symbol"]
        );
        assert!(old_skipped.is_empty());

        let new_files = BTreeMap::from([("src/lib.rs".to_string(), new_hash)]);
        let (new_symbols, new_skipped) = symbols_in_tree_files_with_skipped_cached(
            dir.path(),
            &new_files,
            &path,
            &registry,
            "repo",
            &cache,
        );
        assert_eq!(
            new_symbols
                .values()
                .map(|info| info.name.as_str())
                .collect::<Vec<_>>(),
            vec!["new_symbol"]
        );
        assert!(new_skipped.is_empty());
    }

    #[test]
    fn parse_cache_is_scoped_by_path_and_repository_uri_context() {
        let dir = tempdir().unwrap();
        let hash = write_blob(dir.path(), "pub fn shared() {}\n");
        let registry = LanguageRegistry::new().unwrap();
        let cache = SymbolParseCache::new();
        let files = BTreeMap::from([
            ("src/a.rs".to_string(), hash.clone()),
            ("src/b.rs".to_string(), hash.clone()),
        ]);
        let paths = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];

        let (symbols, skipped) = symbols_in_tree_files_with_skipped_cached(
            dir.path(),
            &files,
            &paths,
            &registry,
            "repo",
            &cache,
        );
        assert!(skipped.is_empty());
        let uris: BTreeSet<&str> = symbols.values().map(|info| info.uri.as_str()).collect();
        assert_eq!(uris.len(), 2);
        assert!(uris.iter().any(|uri| uri.contains("/src/a.rs#")));
        assert!(uris.iter().any(|uri| uri.contains("/src/b.rs#")));

        let (other_repo, skipped) = symbols_in_tree_files_with_skipped_cached(
            dir.path(),
            &files,
            &["src/a.rs".to_string()],
            &registry,
            "other",
            &cache,
        );
        assert!(skipped.is_empty());
        assert!(other_repo
            .values()
            .all(|info| info.uri.starts_with("sym://other/")));
    }
}
