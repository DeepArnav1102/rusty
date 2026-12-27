//! Narrow CLI inventory. Use indexed file and call facts, not a full graph
//! traversal. Cargo target declarations are read from the current checkout.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Engine, EngineError, invalidator};
use crate::{CallSeparator, CallShape, CodeEntityNode, NodeKind, PendingCallSite, StorageError};

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct InventoryEntry {
    pub file_path: String,
    pub start_line: u32,
    pub name: String,
}

impl From<&CodeEntityNode> for InventoryEntry {
    fn from(node: &CodeEntityNode) -> Self {
        Self {
            file_path: node.file_path().into(),
            start_line: node.span().start_line(),
            name: node.name().into(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct InventoryReport {
    /// Number of indexed files per language, independent of pagination.
    pub languages: BTreeMap<String, usize>,
    pub entrypoints: Vec<InventoryEntry>,
    pub next_offset: Option<usize>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    autobins: Option<bool>,
}

#[derive(Deserialize, Default)]
struct Target {
    name: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    package: Option<Package>,
    #[serde(default)]
    bin: Vec<Target>,
    #[serde(default)]
    lib: Target,
}

fn conventional_bin(path: &Path) -> bool {
    if path == Path::new("src/main.rs") {
        return true;
    }
    path.strip_prefix("src/bin").is_ok_and(|rel| {
        rel.components().count() == 1 || (rel.components().count() == 2 && rel.ends_with("main.rs"))
    })
}

impl Manifest {
    fn is_binary(&self, path: &Path) -> bool {
        let Some(package) = &self.package else {
            return false;
        };
        self.bin.iter().any(|bin| {
            if let Some(explicit) = &bin.path {
                return Path::new(explicit) == path;
            }
            let name = bin.name.as_ref().unwrap_or(&package.name);
            (name == &package.name && path == Path::new("src/main.rs"))
                || path == Path::new(&format!("src/bin/{name}.rs"))
                || path == Path::new(&format!("src/bin/{name}/main.rs"))
        }) || (package.autobins.unwrap_or(true) && conventional_bin(path))
    }
}

fn top_level(node: &CodeEntityNode) -> bool {
    node.kind() == NodeKind::Function && node.uri().parse().is_ok_and(|uri| uri.scope.is_none())
}

impl Engine {
    /// List executable roots and direct calls into the same package's library.
    /// Reading the stored call expressions also works for ambiguous short names
    /// such as `run` where the linker did not produce a resolved edge.
    pub fn inventory(&self, offset: usize, limit: usize) -> Result<InventoryReport, EngineError> {
        self.query().inventory(offset, limit)
    }
}

impl crate::QueryEngine<'_> {
    /// Resolve inventory against the same locked store as the other queries.
    pub fn inventory(&self, offset: usize, limit: usize) -> Result<InventoryReport, EngineError> {
        let (repo_root, store) = self.repository.ok_or_else(|| EngineError::InvalidConfig {
            reason: "inventory requires a repository snapshot".into(),
        })?;
        if !(1..=200).contains(&limit) {
            return Err(EngineError::InvalidConfig {
                reason: "max-entries must be between 1 and 200".into(),
            });
        }
        let mut languages = BTreeMap::new();
        for file in store.file_manifest()?.keys() {
            if let Some(language) = crate::parser::LanguageRegistry::language_for_path(file) {
                *languages.entry(language.to_string()).or_default() += 1;
            }
        }
        let mut entries = BTreeSet::new();
        let root = repo_root.canonicalize()?;
        let mut manifests = BTreeMap::new();
        for main in store.nodes_by_name("main")?.iter().filter(|n| top_level(n)) {
            let path = Path::new(main.file_path());
            if main.language() != "rust" {
                if main.language() == "go" || path.ends_with("__main__.py") {
                    entries.insert(InventoryEntry::from(main));
                }
                continue;
            }
            let package = path
                .ancestors()
                .skip(1)
                .find(|dir| root.join(dir).join("Cargo.toml").is_file());
            let Some(dir) = package else {
                if conventional_bin(path) || path == Path::new("main.rs") {
                    entries.insert(InventoryEntry::from(main));
                }
                continue;
            };
            if !manifests.contains_key(dir) {
                let file = root.join(dir).join("Cargo.toml").canonicalize()?;
                if !file.starts_with(&root) {
                    return Err(EngineError::InvalidConfig {
                        reason: "Cargo manifest is outside the repository".into(),
                    });
                }
                let manifest: Manifest =
                    toml::from_str(&std::fs::read_to_string(&file)?).map_err(|err| {
                        EngineError::InvalidConfig {
                            reason: format!("{}: {err}", file.display()),
                        }
                    })?;
                manifests.insert(dir.to_owned(), manifest);
            }
            let manifest = &manifests[dir];
            if !manifest.is_binary(path.strip_prefix(dir).expect("ancestor")) {
                continue;
            }
            entries.insert(InventoryEntry::from(main));
            Self::library_entries(store, main, dir, manifest, &mut entries)?;
        }
        let end = offset.saturating_add(limit);
        Ok(InventoryReport {
            languages,
            next_offset: (end < entries.len()).then_some(end),
            entrypoints: entries.into_iter().skip(offset).take(limit).collect(),
        })
    }

    fn library_entries(
        store: &crate::GraphStore,
        main: &CodeEntityNode,
        dir: &Path,
        manifest: &Manifest,
        entries: &mut BTreeSet<InventoryEntry>,
    ) -> Result<(), EngineError> {
        let package = manifest.package.as_ref().expect("binary has a package");
        let lib = &manifest.lib;
        let name = lib.name.as_ref().unwrap_or(&package.name).replace('-', "_");
        let file = dir.join(lib.path.as_deref().unwrap_or("src/lib.rs"));
        let key = invalidator::facts_key(main.file_path());
        let Some(facts) = store.get_meta(&key)? else {
            return Ok(());
        };
        let (calls, _): (Vec<PendingCallSite>, serde::de::IgnoredAny) =
            serde_json::from_str(&facts).map_err(|err| StorageError::CorruptMetadata {
                key,
                reason: err.to_string(),
            })?;
        let targets: BTreeSet<_> = calls
            .iter()
            .filter(|site| site.caller_uri == main.uri().as_str())
            .filter_map(|site| CallShape::parse(&site.call_expr))
            .filter(|shape| {
                shape.separator() == CallSeparator::Path && shape.qualifier() == Some(&name)
            })
            .map(|shape| shape.name().to_owned())
            .collect();
        if !targets.is_empty() {
            for node in store.nodes_for_file(&file.to_string_lossy().replace('\\', "/"))? {
                if top_level(&node) && targets.contains(node.name()) {
                    entries.insert(InventoryEntry::from(&node));
                }
            }
        }
        Ok(())
    }
}
