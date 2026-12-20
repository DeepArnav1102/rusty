//! Syntactic semantic edges added after parsing.
//!
//! The parser deliberately stops at definitions, containment, calls, and import
//! records. This module turns the import records into `Imports` edges and adds
//! conservative `ReturnsType` edges from callable signatures. Both are
//! best-effort and confidence-scored: a missing or ambiguous target is counted
//! as unresolved instead of inventing an edge.

use std::collections::{BTreeMap, BTreeSet};

use crate::graph::MemoryGraph;
use crate::model::{CodeEdge, EdgeKind, NodeKind, SymbolUri};
use crate::parser::ImportRecord;

use super::error::EngineError;

/// Result of enriching one file or a whole repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EnrichmentReport {
    /// `Imports` edges written.
    pub imports_linked: usize,
    /// Distinct import source paths that could not be resolved.
    pub unresolved_imports: usize,
    /// `ReturnsType` edges written.
    pub returns_linked: usize,
}

impl EnrichmentReport {
    /// Merge another report into this one.
    pub fn merge(&mut self, other: Self) {
        self.imports_linked += other.imports_linked;
        self.unresolved_imports += other.unresolved_imports;
        self.returns_linked += other.returns_linked;
    }
}

/// A deterministic index from module-path spellings to repository files.
///
/// Each file contributes several keys: the full path, every suffix of the path,
/// language-specific separator variants, and the bare stem. Resolution asks for
/// the most specific key first and only falls back to a broader suffix when the
/// specific key is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ModuleIndex {
    keys: BTreeMap<String, Vec<String>>,
}

impl ModuleIndex {
    /// Build the index from repository-relative file paths.
    pub(crate) fn build(files: impl IntoIterator<Item = String>) -> Self {
        let mut index = Self::default();
        for file_path in files {
            index.add_file(&file_path);
        }
        index
    }

    /// Build the index from the file paths already present in a graph.
    pub(crate) fn from_graph(graph: &MemoryGraph) -> Self {
        let mut files = BTreeSet::new();
        for node in graph.graph().node_weights() {
            if node.kind() == NodeKind::File {
                files.insert(node.file_path().to_string());
            }
        }
        Self::build(files)
    }

    /// Add one file path to the index. Idempotent.
    pub(crate) fn add_file(&mut self, file_path: &str) {
        let path = file_path.to_string();
        for key in module_keys(&path) {
            let paths = self.keys.entry(key).or_default();
            if let Err(position) = paths.binary_search(&path) {
                paths.insert(position, path.clone());
            }
        }
    }

    /// Remove one file path from every module key. Idempotent.
    pub(crate) fn remove_file(&mut self, file_path: &str) {
        let path = file_path.to_string();
        for key in module_keys(file_path) {
            let mut empty = false;
            if let Some(paths) = self.keys.get_mut(&key) {
                if let Ok(position) = paths.binary_search(&path) {
                    paths.remove(position);
                }
                empty = paths.is_empty();
            }
            if empty {
                self.keys.remove(&key);
            }
        }
    }

    /// True when this file path is currently represented in the index.
    pub(crate) fn contains_file(&self, file_path: &str) -> bool {
        let path = file_path.to_string();
        module_keys(file_path).into_iter().any(|key| {
            self.keys
                .get(&key)
                .is_some_and(|paths| paths.binary_search(&path).is_ok())
        })
    }

    /// Resolve one import source path for a file.
    ///
    /// Returns the target file path and a confidence value. `None` means the
    /// path is unknown or ambiguous after directory-proximity ranking.
    fn resolve(&self, importer: &str, source_path: &str) -> Option<(String, f32)> {
        let normalized = normalize_import_path(importer, source_path)?;

        // Try the most specific spelling first: exact, then progressively
        // shorter path suffixes, then the bare stem.
        let mut candidates: Vec<(String, f32)> = Vec::new();
        let mut keys = Vec::new();
        keys.push((normalized.clone(), 0.9));
        for suffix in path_suffixes(&normalized) {
            keys.push((suffix, 0.7));
        }
        if let Some(stem) = normalized.rsplit('/').next() {
            keys.push((stem.to_string(), 0.5));
        }

        let mut seen_keys = BTreeSet::new();
        for (key, confidence) in keys {
            if key.is_empty() || !seen_keys.insert(key.clone()) {
                continue;
            }
            let Some(paths) = self.keys.get(&key) else {
                continue;
            };
            for path in paths {
                candidates.push((path.clone(), confidence));
            }
            if !candidates.is_empty() {
                // A more specific key matched; do not dilute it with broader
                // suffix matches.
                break;
            }
        }

        rank_candidates(importer, candidates)
    }
}

fn rank_candidates(importer: &str, candidates: Vec<(String, f32)>) -> Option<(String, f32)> {
    if candidates.is_empty() {
        return None;
    }
    let mut candidates = candidates;
    candidates.sort_by(|left, right| {
        left.1
            .partial_cmp(&right.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .reverse()
            .then_with(|| left.0.cmp(&right.0))
    });

    let best_confidence = candidates[0].1;
    let best: Vec<&(String, f32)> = candidates
        .iter()
        .filter(|(_, confidence)| (*confidence - best_confidence).abs() < f32::EPSILON)
        .collect();
    if best.len() == 1 {
        return Some(best[0].clone());
    }

    // Prefer an import target in the importer's directory, then the shortest
    // path, then lexicographic order. This is deterministic and avoids a
    // silently wrong cross-directory edge.
    let importer_dir = importer.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let mut in_directory: Vec<&(String, f32)> = best
        .iter()
        .copied()
        .filter(|(path, _)| {
            path.rsplit_once('/')
                .map(|(dir, _)| dir == importer_dir)
                .unwrap_or(importer_dir.is_empty())
        })
        .collect();
    if in_directory.len() == 1 {
        return Some(in_directory.remove(0).clone());
    }

    let pool = if in_directory.is_empty() {
        &best
    } else {
        &in_directory
    };
    pool.iter()
        .min_by(|left, right| {
            left.0
                .matches('/')
                .count()
                .cmp(&right.0.matches('/').count())
                .then_with(|| left.0.cmp(&right.0))
        })
        .map(|candidate| (*candidate).clone())
}

fn module_keys(file_path: &str) -> Vec<String> {
    let normalized = file_path.replace('\\', "/");
    let without_extension = strip_extension(&normalized);
    let mut keys = BTreeSet::new();

    let mut variants = Vec::new();
    variants.push(without_extension.clone());
    if let Some(stem) = without_extension.rsplit('/').next()
        && stem != without_extension
    {
        variants.push(stem.to_string());
    }

    // `src/storage/mod.rs` is the `storage` module; `src/utils/index.ts` is
    // `utils`. Keep both the literal path and the trimmed module path.
    for value in variants.clone() {
        if let Some(trimmed) = value
            .strip_suffix("/mod")
            .or_else(|| value.strip_suffix("/index"))
            .or_else(|| value.strip_suffix("/__init__"))
        {
            variants.push(trimmed.to_string());
            if let Some(stem) = trimmed.rsplit('/').next() {
                variants.push(stem.to_string());
            }
        }
    }

    // Every path suffix makes `pkg/utils` reachable from an import written as
    // `utils` or `project/pkg/utils`.
    for value in variants.clone() {
        for suffix in path_suffixes(&value) {
            variants.push(suffix);
        }
    }

    for value in variants {
        if value.is_empty() {
            continue;
        }
        keys.insert(value.clone());
        keys.insert(value.replace('/', "::"));
        keys.insert(value.replace('/', "."));
    }
    keys.into_iter().collect()
}

fn path_suffixes(path: &str) -> Vec<String> {
    let mut suffixes = Vec::new();
    let mut current = path;
    while let Some((_, rest)) = current.split_once('/') {
        if !rest.is_empty() {
            suffixes.push(rest.to_string());
        }
        current = rest;
    }
    suffixes
}

fn strip_extension(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.contains('/') => stem.to_string(),
        _ => path.to_string(),
    }
}

fn normalize_import_path(importer: &str, source_path: &str) -> Option<String> {
    let mut text = source_path
        .trim()
        .trim_matches(['\'', '"'])
        .trim_end_matches(';')
        .to_string();
    if text.is_empty() {
        return None;
    }

    // Drop glob/selector tails: `crate::lib::*`, `./utils/*`.
    for suffix in ["::*", "/*", ".*"] {
        if let Some(stripped) = text.strip_suffix(suffix) {
            text = stripped.to_string();
            break;
        }
    }

    let relative = text.starts_with('.');
    let importer_dir = importer.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");

    if text.starts_with("./") || text.starts_with("../") || text.starts_with(".\\") {
        let mut base: Vec<String> = if importer_dir.is_empty() {
            Vec::new()
        } else {
            importer_dir.split('/').map(str::to_string).collect()
        };
        for part in text.replace('\\', "/").split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    base.pop();
                }
                other => base.push(other.to_string()),
            }
        }
        text = base.join("/");
    } else if relative {
        // Python `from .utils import x` and `from ..pkg import y`. Count dots.
        let dots = text
            .chars()
            .take_while(|character| *character == '.')
            .count();
        let rest = &text[dots..];
        let mut base: Vec<String> = if importer_dir.is_empty() {
            Vec::new()
        } else {
            importer_dir.split('/').map(str::to_string).collect()
        };
        for _ in 1..dots {
            base.pop();
        }
        text = if rest.is_empty() {
            base.join("/")
        } else if base.is_empty() {
            rest.to_string()
        } else {
            format!("{}/{}", base.join("/"), rest)
        };
    } else {
        text = text.replace("::", "/");
        // Python module paths (`pkg.utils`) use dots; Go import paths contain
        // slashes and may contain a domain, so only convert a slash-free value.
        if !text.contains('/') {
            text = text.replace('.', "/");
        }
        // Strip Rust crate-relative prefixes.
        for prefix in ["crate/", "self/", "super/"] {
            if let Some(stripped) = text.strip_prefix(prefix) {
                text = stripped.to_string();
                break;
            }
        }
        // A leading `@/` is a common TypeScript source alias.
        if let Some(stripped) = text.strip_prefix('@') {
            text = stripped.trim_start_matches('/').to_string();
        }
    }

    while let Some(stripped) = text.strip_prefix('/') {
        text = stripped.to_string();
    }
    text = strip_extension(&text);

    if text.is_empty() { None } else { Some(text) }
}

/// Add `Imports` edges for one file's import records.
pub(crate) fn link_imports(
    graph: &mut MemoryGraph,
    repo_name: &str,
    module_index: &ModuleIndex,
    file_path: &str,
    imports: &[ImportRecord],
) -> Result<EnrichmentReport, EngineError> {
    let mut report = EnrichmentReport::default();
    if imports.is_empty() {
        return Ok(report);
    }

    let source_uri = SymbolUri::for_file(repo_name, file_path)?;
    if graph.get_node_index(&source_uri).is_none() {
        return Ok(report);
    }

    let mut targets: BTreeMap<String, f32> = BTreeMap::new();
    let mut unresolved_sources: BTreeSet<String> = BTreeSet::new();

    for import in imports {
        match module_index.resolve(file_path, &import.source_path) {
            Some((target_path, confidence)) if target_path != file_path => {
                targets
                    .entry(target_path)
                    .and_modify(|existing| *existing = existing.max(confidence))
                    .or_insert(confidence);
            }
            Some(_) => {}
            None => {
                unresolved_sources.insert(import.source_path.clone());
            }
        }
    }

    report.unresolved_imports = unresolved_sources.len();

    for (target_path, confidence) in targets {
        let target_uri = SymbolUri::for_file(repo_name, &target_path)?;
        if graph.get_node_index(&target_uri).is_none() {
            report.unresolved_imports += 1;
            continue;
        }
        let already_present = graph
            .get_node_index(&source_uri)
            .is_some_and(|source_index| {
                graph.outgoing_edges(source_index).any(|(node, edge)| {
                    edge.kind() == EdgeKind::Imports && node.uri() == &target_uri
                })
            });
        if already_present {
            continue;
        }

        let edge = CodeEdge::new(source_uri.clone(), target_uri, EdgeKind::Imports)
            .with_confidence(confidence)?;
        graph.add_edge(edge)?;
        report.imports_linked += 1;
    }

    Ok(report)
}

/// Add conservative `ReturnsType` edges from callable signatures in one file.
pub(crate) fn link_return_types(
    graph: &mut MemoryGraph,
    file_path: &str,
) -> Result<usize, EngineError> {
    let indices = graph.find_nodes_by_file(file_path);
    let mut additions: Vec<(SymbolUri, SymbolUri)> = Vec::new();

    for index in indices.iter().copied() {
        let Some(node) = graph.get_node(index) else {
            continue;
        };
        if !node.kind().is_callable() {
            continue;
        }
        let Some(signature) = node.signature() else {
            continue;
        };
        let Some(type_name) = return_type_name(signature) else {
            continue;
        };
        if is_builtin_type(&type_name) || type_name == node.name() {
            continue;
        }

        let Some(target) = resolve_type_node(graph, file_path, &type_name) else {
            continue;
        };
        additions.push((node.uri().clone(), target));
    }

    additions.sort();
    additions.dedup();
    let mut linked = 0usize;
    for (source, target) in additions {
        if source == target {
            continue;
        }
        let edge = CodeEdge::new(source, target, EdgeKind::ReturnsType).with_confidence(0.7)?;
        graph.add_edge(edge)?;
        linked += 1;
    }
    Ok(linked)
}

fn resolve_type_node(graph: &MemoryGraph, file_path: &str, name: &str) -> Option<SymbolUri> {
    let candidates: Vec<&crate::model::CodeEntityNode> = graph
        .find_nodes_by_name(name)
        .iter()
        .filter_map(|index| graph.get_node(*index))
        .filter(|node| node.kind().is_type_definition())
        .collect();

    if candidates.len() == 1 {
        return Some(candidates[0].uri().clone());
    }
    let local: Vec<&crate::model::CodeEntityNode> = candidates
        .into_iter()
        .filter(|node| node.file_path() == file_path)
        .collect();
    if local.len() == 1 {
        return Some(local[0].uri().clone());
    }
    None
}

fn return_type_name(signature: &str) -> Option<String> {
    let compact = collapse_whitespace(signature);

    let raw = if let Some((_, rest)) = compact.split_once("->") {
        rest
    } else if compact.contains(')') {
        let after_parameters = compact.rsplit_once(')')?.1.trim();
        after_parameters.strip_prefix(':')?.trim()
    } else {
        return None;
    };

    let raw = raw
        .split(['{', ';', ','])
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_end_matches(':')
        .trim()
        .trim_start_matches("where ")
        .trim();
    if raw.is_empty() || raw.starts_with('(') {
        return None;
    }

    let mut token = raw.split_whitespace().next().unwrap_or(raw).trim();
    while let Some(stripped) = token.strip_prefix('&') {
        token = stripped.trim_start();
    }
    for prefix in ["mut ", "dyn ", "impl ", "'_ "] {
        if let Some(stripped) = token.strip_prefix(prefix) {
            token = stripped.trim_start();
        }
    }
    if token.starts_with('\'') {
        // A lifetime is not a type.
        if let Some((_, rest)) = token.split_once(' ') {
            token = rest.trim();
        } else {
            return None;
        }
    }

    let base = token.split(['<', '[', '(']).next().unwrap_or(token).trim();
    let last = base.rsplit("::").next().unwrap_or(base);
    let last = last.rsplit('.').next().unwrap_or(last);
    let last = last.trim_matches(|character: char| {
        character.is_whitespace() || matches!(character, '!' | '?' | '&' | '*')
    });
    if last.is_empty() || !last.chars().next()?.is_alphabetic() {
        return None;
    }
    Some(last.to_string())
}

fn is_builtin_type(name: &str) -> bool {
    matches!(
        name,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
            | "str"
            | "String"
            | "Self"
            | "self"
            | "void"
            | "null"
            | "undefined"
            | "any"
            | "unknown"
            | "never"
            | "number"
            | "string"
            | "boolean"
            | "object"
            | "error"
            | "int"
            | "float"
            | "bytes"
            | "None"
    )
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_module_index_resolves_rust_and_relative_imports() {
        let index = ModuleIndex::build(vec![
            "src/lib.rs".to_string(),
            "src/storage/db.rs".to_string(),
            "src/storage/mod.rs".to_string(),
            "web/utils.ts".to_string(),
            "web/app.ts".to_string(),
        ]);

        assert_eq!(
            index.resolve("src/main.rs", "crate::lib").unwrap().0,
            "src/lib.rs"
        );
        assert_eq!(
            index
                .resolve("src/main.rs", "crate::storage::db")
                .unwrap()
                .0,
            "src/storage/db.rs"
        );
        assert_eq!(
            index.resolve("web/app.ts", "./utils").unwrap().0,
            "web/utils.ts"
        );
        assert!(index.resolve("src/main.rs", "crate::missing").is_none());
    }

    #[test]
    fn test_return_type_extraction_is_conservative() {
        assert_eq!(
            return_type_name("pub fn load() -> Result<Item>").as_deref(),
            Some("Result")
        );
        assert_eq!(
            return_type_name("def load() -> Item:").as_deref(),
            Some("Item")
        );
        assert_eq!(
            return_type_name("function load(): Item {").as_deref(),
            Some("Item")
        );
        assert_eq!(return_type_name("function load() {"), None);
        assert!(is_builtin_type("u32"));
    }
}
