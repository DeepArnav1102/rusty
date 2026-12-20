//! On-demand repository shape: languages, modules, core types, entrypoints.
//!
//! Nothing here is persisted. The report is rebuilt from the live graph so it
//! always reflects the latest incremental update.

use std::collections::{BTreeMap, HashMap, HashSet};

#[cfg(test)]
use crate::graph::MemoryGraph;
use crate::model::{EdgeKind, NodeKind};

use super::source::QuerySource;
use super::{QueryError, SymbolRef, is_entrypoint};

pub const DEFAULT_OVERVIEW_MODULES: usize = 20;
pub const HARD_MAX_OVERVIEW_MODULES: usize = 200;

const MAX_CORE_TYPES: usize = 20;
const MAX_ENTRYPOINTS: usize = 50;

/// Options for a repository overview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewOptions {
    pub max_modules: usize,
}

impl Default for OverviewOptions {
    fn default() -> Self {
        Self {
            max_modules: DEFAULT_OVERVIEW_MODULES,
        }
    }
}

/// File and symbol counts for one language.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LanguageSummary {
    pub language: String,
    pub files: usize,
    pub nodes: usize,
}

/// Per-file aggregation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModuleSummary {
    pub file_path: String,
    pub language: String,
    pub symbols: usize,
    pub incoming_calls: usize,
    pub outgoing_calls: usize,
}

/// A type definition ranked by incoming type/call relationships.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CoreTypeSummary {
    pub symbol: SymbolRef,
    pub incoming: usize,
}

/// Repository overview report.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OverviewReport {
    pub repo_name: String,
    pub files: usize,
    pub nodes: usize,
    pub edges: usize,
    pub languages: Vec<LanguageSummary>,
    pub modules: Vec<ModuleSummary>,
    pub core_types: Vec<CoreTypeSummary>,
    pub entrypoints: Vec<SymbolRef>,
    pub truncated: bool,
}

#[derive(Default)]
struct ModuleAccum {
    language: String,
    symbols: usize,
    incoming_calls: usize,
    outgoing_calls: usize,
}

#[cfg(test)]
pub(crate) fn build(
    graph: &MemoryGraph,
    repo_name: String,
    opts: OverviewOptions,
    module_cap: usize,
) -> OverviewReport {
    build_source(graph, repo_name, opts, module_cap)
        .expect("in-memory graph queries cannot fail")
}

pub(crate) fn build_source<S: QuerySource>(
    source: &S,
    repo_name: String,
    opts: OverviewOptions,
    module_cap: usize,
) -> Result<OverviewReport, QueryError> {
    let max_modules = opts
        .max_modules
        .clamp(1, module_cap.min(HARD_MAX_OVERVIEW_MODULES));
    let mut languages: BTreeMap<String, LanguageSummary> = BTreeMap::new();
    let mut modules: HashMap<String, ModuleAccum> = HashMap::new();
    let mut node_files: HashMap<String, String> = HashMap::new();
    let mut type_incoming: HashMap<String, usize> = HashMap::new();
    let mut core_type_nodes: HashMap<String, crate::model::CodeEntityNode> = HashMap::new();
    let mut entrypoints: Vec<SymbolRef> = Vec::new();
    let mut entrypoint_seen: HashSet<String> = HashSet::new();
    let mut node_count = 0usize;

    source.for_each_node(&mut |node| {
        node_count += 1;
        node_files.insert(
            node.uri().as_str().to_string(),
            node.file_path().to_string(),
        );

        if !node.language().is_empty() {
            let entry = languages
                .entry(node.language().to_string())
                .or_insert_with(|| LanguageSummary {
                    language: node.language().to_string(),
                    files: 0,
                    nodes: 0,
                });
            entry.nodes += 1;
            if node.kind() == NodeKind::File {
                entry.files += 1;
            }
        }

        let module = modules.entry(node.file_path().to_string()).or_default();
        if module.language.is_empty() && !node.language().is_empty() {
            module.language = node.language().to_string();
        }
        if !matches!(
            node.kind(),
            NodeKind::Repository | NodeKind::Directory | NodeKind::File
        ) {
            module.symbols += 1;
        }

        if node.kind().is_type_definition() && is_core_type_kind(node.kind()) {
            type_incoming
                .entry(node.uri().as_str().to_string())
                .or_insert(0);
            core_type_nodes.insert(node.uri().as_str().to_string(), node.clone());
        }

        if is_entrypoint(&node) && entrypoint_seen.insert(node.uri().as_str().to_string()) {
            entrypoints.push(SymbolRef::from_node(&node));
        }
        Ok(())
    })?;

    let total_edges = source.edge_count()?;
    let total_files = modules.len();

    source.for_each_edge(&mut |edge| {
        let kind = edge.kind();
        if kind == EdgeKind::Calls {
            if let Some(file_path) = node_files.get(edge.source_uri().as_str())
                && let Some(module) = modules.get_mut(file_path)
            {
                module.outgoing_calls += 1;
            }
            if let Some(file_path) = node_files.get(edge.target_uri().as_str())
                && let Some(module) = modules.get_mut(file_path)
            {
                module.incoming_calls += 1;
            }
        }

        if matches!(
            kind,
            EdgeKind::Calls
                | EdgeKind::Instantiates
                | EdgeKind::Implements
                | EdgeKind::Extends
                | EdgeKind::ReturnsType
                | EdgeKind::AcceptsType
                | EdgeKind::TypedAs
        ) && let Some(count) = type_incoming.get_mut(edge.target_uri().as_str())
        {
            *count += 1;
        }
        Ok(())
    })?;

    let mut languages: Vec<LanguageSummary> = languages.into_values().collect();
    languages.sort_by(|left, right| {
        right
            .nodes
            .cmp(&left.nodes)
            .then_with(|| left.language.cmp(&right.language))
    });

    let mut modules: Vec<ModuleSummary> = modules
        .into_iter()
        .map(|(file_path, accum)| ModuleSummary {
            file_path,
            language: accum.language,
            symbols: accum.symbols,
            incoming_calls: accum.incoming_calls,
            outgoing_calls: accum.outgoing_calls,
        })
        .collect();
    modules.sort_by(|left, right| {
        right
            .symbols
            .cmp(&left.symbols)
            .then_with(|| right.incoming_calls.cmp(&left.incoming_calls))
            .then_with(|| left.file_path.cmp(&right.file_path))
    });
    let mut truncated = modules.len() > max_modules;
    modules.truncate(max_modules);

    let total_core_types = type_incoming.len();
    let mut core_types: Vec<CoreTypeSummary> = type_incoming
        .into_iter()
        .filter_map(|(uri, incoming)| {
            core_type_nodes.get(&uri).map(|node| CoreTypeSummary {
                symbol: SymbolRef::from_node(node),
                incoming,
            })
        })
        .collect();
    core_types.sort_by(|left, right| {
        right
            .incoming
            .cmp(&left.incoming)
            .then_with(|| left.symbol.qualified_name.cmp(&right.symbol.qualified_name))
            .then_with(|| left.symbol.uri.cmp(&right.symbol.uri))
    });
    truncated |= total_core_types > MAX_CORE_TYPES;
    core_types.truncate(MAX_CORE_TYPES);

    entrypoints.sort_by(|left, right| {
        (&left.file_path, left.start_line, &left.uri).cmp(&(
            &right.file_path,
            right.start_line,
            &right.uri,
        ))
    });
    truncated |= entrypoints.len() > MAX_ENTRYPOINTS;
    entrypoints.truncate(MAX_ENTRYPOINTS);

    Ok(OverviewReport {
        repo_name,
        files: total_files,
        nodes: node_count,
        edges: total_edges,
        languages,
        modules,
        core_types,
        entrypoints,
        truncated,
    })
}

fn is_core_type_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Struct | NodeKind::Class | NodeKind::Trait | NodeKind::Interface | NodeKind::Enum
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::fixtures::Fixture;

    fn fixture() -> Fixture {
        let mut f = Fixture::new("kg");
        f.add_file("src/main.rs");
        f.add_file("src/lib.rs");
        f.add_file("src/store.py");

        let main = f.add("src/main.rs", None, "main", NodeKind::Function, 3);
        let load = f.add("src/lib.rs", None, "load", NodeKind::Function, 5);
        let save = f.add("src/store.py", None, "save", NodeKind::Function, 7);
        let item = f.add("src/lib.rs", None, "Item", NodeKind::Struct, 1);
        let store = f.add("src/store.py", None, "Store", NodeKind::Class, 1);

        f.edge(&main, &load, EdgeKind::Calls);
        f.edge(&load, &save, EdgeKind::Calls);
        f.edge(&load, &item, EdgeKind::ReturnsType);
        f.edge(&save, &store, EdgeKind::AcceptsType);
        f
    }

    fn report(f: &Fixture, max_modules: usize) -> OverviewReport {
        build(
            &f.graph,
            "kg".to_string(),
            OverviewOptions { max_modules },
            200,
        )
    }

    #[test]
    fn counts_nodes_edges_files_and_languages() {
        let f = fixture();
        let out = report(&f, 20);
        assert_eq!(out.repo_name, "kg");
        assert_eq!(out.files, 3);
        assert_eq!(out.nodes, f.graph.node_count());
        assert_eq!(out.edges, f.graph.edge_count());
        let rust = out
            .languages
            .iter()
            .find(|language| language.language == "rust")
            .unwrap();
        assert_eq!(rust.files, 2);
        let python = out
            .languages
            .iter()
            .find(|language| language.language == "python")
            .unwrap();
        assert_eq!(python.files, 1);
    }

    #[test]
    fn modules_rank_by_symbols_and_fan_in() {
        let f = fixture();
        let out = report(&f, 20);
        let lib = out
            .modules
            .iter()
            .find(|module| module.file_path == "src/lib.rs")
            .unwrap();
        assert_eq!(lib.symbols, 2);
        assert_eq!(lib.incoming_calls, 1);
        assert_eq!(lib.outgoing_calls, 1);
        assert_eq!(out.modules[0].file_path, "src/lib.rs");
    }

    #[test]
    fn core_types_are_ranked_by_incoming_relations() {
        let f = fixture();
        let out = report(&f, 20);
        assert_eq!(out.core_types.len(), 2);
        assert_eq!(out.core_types[0].symbol.name, "Item");
        assert_eq!(out.core_types[0].incoming, 1);
    }

    #[test]
    fn entrypoints_include_main_and_handler_names() {
        let mut f = fixture();
        f.add("src/api.rs", None, "handle", NodeKind::Method, 12);
        let out = report(&f, 20);
        let names: Vec<_> = out
            .entrypoints
            .iter()
            .map(|symbol| symbol.name.as_str())
            .collect();
        assert!(names.contains(&"main"));
        assert!(names.contains(&"handle"));
    }

    #[test]
    fn module_cap_sets_truncated() {
        let f = fixture();
        let out = report(&f, 1);
        assert_eq!(out.modules.len(), 1);
        assert!(out.truncated);
    }

    #[test]
    fn empty_graph_has_empty_sections() {
        let f = Fixture::new("kg");
        let out = report(&f, 20);
        assert_eq!(out.files, 0);
        assert_eq!(out.nodes, 0);
        assert!(out.languages.is_empty());
        assert!(out.modules.is_empty());
        assert!(out.core_types.is_empty());
        assert!(out.entrypoints.is_empty());
        assert!(!out.truncated);
    }
}
