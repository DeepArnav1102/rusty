//! On-demand query engine over an in-memory graph.
//!
//! Phase 6 turns the stored graph into answers: symbol neighborhoods, blast
//! radius, repository overview, callchains, and deterministic text/JSON/graph
//! renderings. Everything is computed on demand from [`MemoryGraph`], so query
//! results are always consistent with the last committed incremental update.
//!
//! The public facade is [`QueryEngine`]. [`crate::Engine::query`] constructs one
//! for the active graph:
//!
//! ```no_run
//! # use kg::Engine;
//! # fn demo(engine: &Engine) -> Result<(), Box<dyn std::error::Error>> {
//! let query = engine.query();
//! let overview = query.overview(Default::default())?;
//! assert_eq!(overview.nodes, engine.graph().node_count());
//! # Ok(())
//! # }
//! ```

mod blast_radius;
mod callchain;
mod error;
mod export;
mod neighborhood;
mod overview;
mod serializers;
mod symbol;

use std::fmt;

use crate::graph::{GraphEdge, MemoryGraph};
use crate::model::{CodeEntityNode, EdgeKind, NodeKind, SourceSpan};

pub use blast_radius::{
    BlastRadiusOptions, BlastRadiusReport, DEFAULT_IMPACT_DEPTH, DEFAULT_IMPACT_NODES,
    HARD_MAX_IMPACT_DEPTH, HARD_MAX_IMPACT_NODES, RISK_DIRECT_CRITICAL_ABOVE, RISK_DIRECT_HIGH_MIN,
    RISK_DIRECT_MEDIUM_MIN, RISK_FILES_CRITICAL_ABOVE, RISK_FILES_HIGH_MIN, RISK_FILES_MEDIUM_MIN,
    RiskLevel,
};
pub use callchain::{
    CallchainOptions, CallchainPath, CallchainReport, DEFAULT_CALLCHAIN_DEPTH,
    DEFAULT_CALLCHAIN_PATHS, HARD_MAX_CALLCHAIN_DEPTH, HARD_MAX_CALLCHAIN_PATHS,
};
pub use error::QueryError;
pub use export::{ExportOptions, ExportReport};
pub use neighborhood::{
    DEFAULT_NEIGHBORHOOD_DEPTH, DEFAULT_NEIGHBORHOOD_NODES, HARD_MAX_NEIGHBORHOOD_DEPTH,
    HARD_MAX_NEIGHBORHOOD_NODES, NeighborhoodOptions, SubgraphResult,
};
pub use overview::{
    CoreTypeSummary, DEFAULT_OVERVIEW_MODULES, HARD_MAX_OVERVIEW_MODULES, LanguageSummary,
    ModuleSummary, OverviewOptions, OverviewReport,
};
pub use serializers::{
    JSON_SCHEMA_VERSION, OutputFormat, QueryOutput, RenderOptions, estimate_tokens,
    short_symbol_id,
};

/// A stable, presentation-ready reference to a graph node.
///
/// Reports never leak `petgraph` indices. The URI is the identity; the other
/// fields are copied so serializers do not need to borrow the graph.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SymbolRef {
    pub uri: String,
    pub repo: String,
    /// Unqualified definition name.
    pub name: String,
    /// `Scope::name` when the URI has a scope, otherwise `name`.
    pub qualified_name: String,
    pub kind: NodeKind,
    pub file_path: String,
    pub language: String,
    pub start_line: u32,
    pub end_line: u32,
    pub signature: Option<String>,
    pub docstring: Option<String>,
}

impl SymbolRef {
    /// Copy the presentation fields out of a graph node.
    pub(crate) fn from_node(node: &CodeEntityNode) -> Self {
        let (repo, qualified_name) = match node.uri().parse() {
            Ok(parsed) => {
                let qualified = match parsed.scope.as_deref() {
                    Some(scope) => format!("{scope}::{}", parsed.name),
                    None => parsed.name,
                };
                (parsed.repo, qualified)
            }
            Err(_) => (String::new(), node.name().to_string()),
        };

        Self {
            uri: node.uri().as_str().to_string(),
            repo,
            name: node.name().to_string(),
            qualified_name,
            kind: node.kind(),
            file_path: node.file_path().to_string(),
            language: node.language().to_string(),
            start_line: node.span().start_line(),
            end_line: node.span().end_line(),
            signature: node.signature().map(str::to_string),
            docstring: node.docstring().map(str::to_string),
        }
    }

    /// Short `name (file:line)` form used in compact output.
    pub fn short_location(&self) -> String {
        format!(
            "{} ({}:{})",
            self.qualified_name, self.file_path, self.start_line
        )
    }
}

/// A presentation-ready edge between two nodes in a query result.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SubgraphEdge {
    pub source_uri: String,
    pub target_uri: String,
    pub kind: EdgeKind,
    pub confidence: f32,
    pub call_site: Option<SourceSpan>,
}

impl SubgraphEdge {
    pub(crate) fn from_graph_edge(
        source: &CodeEntityNode,
        target: &CodeEntityNode,
        edge: &GraphEdge,
    ) -> Self {
        Self {
            source_uri: source.uri().as_str().to_string(),
            target_uri: target.uri().as_str().to_string(),
            kind: edge.kind(),
            confidence: edge.confidence().value(),
            call_site: edge.call_site(),
        }
    }
}

/// Direction of traversal for a neighborhood query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TraversalDirection {
    /// Callees, members, and dependencies.
    Outgoing,
    /// Callers, users, and dependents.
    Incoming,
    /// Both directions.
    Both,
}

impl TraversalDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            TraversalDirection::Outgoing => "outgoing",
            TraversalDirection::Incoming => "incoming",
            TraversalDirection::Both => "both",
        }
    }
}

impl fmt::Display for TraversalDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Engine-wide query configuration.
///
/// Option structs carry the user-facing defaults; these fields are the hard
/// limits a [`QueryEngine`] will enforce even when a caller asks for more.
/// Values are clamped rather than rejected so a script cannot accidentally turn
/// a query into an unbounded traversal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryConfig {
    /// Repository name used by overview output. Falls back to the first graph
    /// node's URI when absent.
    pub repo_name: Option<String>,
    pub max_neighborhood_depth: usize,
    pub max_neighborhood_nodes: usize,
    pub max_impact_depth: usize,
    pub max_impact_nodes: usize,
    pub max_overview_modules: usize,
    pub max_callchain_depth: usize,
    pub max_callchain_paths: usize,
}

impl Default for QueryConfig {
    fn default() -> Self {
        Self {
            repo_name: None,
            max_neighborhood_depth: HARD_MAX_NEIGHBORHOOD_DEPTH,
            max_neighborhood_nodes: HARD_MAX_NEIGHBORHOOD_NODES,
            max_impact_depth: HARD_MAX_IMPACT_DEPTH,
            max_impact_nodes: HARD_MAX_IMPACT_NODES,
            max_overview_modules: HARD_MAX_OVERVIEW_MODULES,
            max_callchain_depth: HARD_MAX_CALLCHAIN_DEPTH,
            max_callchain_paths: HARD_MAX_CALLCHAIN_PATHS,
        }
    }
}

/// Read-only query facade over a [`MemoryGraph`].
#[derive(Clone)]
pub struct QueryEngine<'g> {
    graph: &'g MemoryGraph,
    config: QueryConfig,
}

impl<'g> QueryEngine<'g> {
    /// Create a query engine with explicit limits.
    pub fn new(graph: &'g MemoryGraph, config: QueryConfig) -> Self {
        Self { graph, config }
    }

    /// The graph this engine reads.
    pub fn graph(&self) -> &'g MemoryGraph {
        self.graph
    }

    /// The limits applied by this engine.
    pub fn config(&self) -> &QueryConfig {
        &self.config
    }

    /// Resolve one symbol, failing on ambiguity.
    pub fn resolve_symbol(&self, query: &str) -> Result<SymbolRef, QueryError> {
        let _span = tracing::debug_span!("query.resolve_symbol", symbol = query).entered();
        let idx = symbol::resolve_one(self.graph, query)?;
        Ok(self.symbol_ref(idx))
    }

    /// Resolve every symbol matching a query.
    pub fn resolve_symbols(&self, query: &str) -> Result<Vec<SymbolRef>, QueryError> {
        let indices = symbol::resolve_all(self.graph, query)?;
        Ok(indices
            .into_iter()
            .map(|idx| self.symbol_ref(idx))
            .collect())
    }

    /// `k`-hop neighborhood around a single symbol.
    pub fn neighborhood(
        &self,
        query: &str,
        opts: NeighborhoodOptions,
    ) -> Result<SubgraphResult, QueryError> {
        let _span = tracing::debug_span!(
            "query.neighborhood",
            symbol = query,
            depth = opts.max_depth,
            direction = opts.direction.as_str()
        )
        .entered();
        let root = symbol::resolve_one(self.graph, query)?;
        Ok(neighborhood::build(
            self.graph,
            &[root],
            opts,
            self.config.max_neighborhood_depth,
            self.config.max_neighborhood_nodes,
        ))
    }

    /// Neighborhood around every symbol matched by the query (`--all`).
    pub fn neighborhood_all(
        &self,
        query: &str,
        opts: NeighborhoodOptions,
    ) -> Result<SubgraphResult, QueryError> {
        let _span = tracing::debug_span!(
            "query.neighborhood_all",
            symbol = query,
            depth = opts.max_depth
        )
        .entered();
        let roots = symbol::resolve_all(self.graph, query)?;
        Ok(neighborhood::build(
            self.graph,
            &roots,
            opts,
            self.config.max_neighborhood_depth,
            self.config.max_neighborhood_nodes,
        ))
    }

    /// Reverse dependency report for a single symbol.
    pub fn blast_radius(
        &self,
        query: &str,
        opts: BlastRadiusOptions,
    ) -> Result<BlastRadiusReport, QueryError> {
        let _span =
            tracing::debug_span!("query.blast_radius", symbol = query, depth = opts.max_depth)
                .entered();
        let root = symbol::resolve_one(self.graph, query)?;
        Ok(blast_radius::build(
            self.graph,
            &[root],
            opts,
            self.config.max_impact_depth,
            self.config.max_impact_nodes,
        ))
    }

    /// Blast radius for every symbol matched by the query (`--all`).
    pub fn blast_radius_all(
        &self,
        query: &str,
        opts: BlastRadiusOptions,
    ) -> Result<BlastRadiusReport, QueryError> {
        let _span = tracing::debug_span!(
            "query.blast_radius_all",
            symbol = query,
            depth = opts.max_depth
        )
        .entered();
        let roots = symbol::resolve_all(self.graph, query)?;
        Ok(blast_radius::build(
            self.graph,
            &roots,
            opts,
            self.config.max_impact_depth,
            self.config.max_impact_nodes,
        ))
    }

    /// Export every node and edge in the graph.
    ///
    /// Unlike the other queries this cannot fail on symbol resolution; the only
    /// limits are the optional node and edge caps in [`ExportOptions`].
    pub fn export(&self, opts: ExportOptions) -> ExportReport {
        let _span = tracing::debug_span!(
            "query.export",
            max_nodes = ?opts.max_nodes,
            max_edges = ?opts.max_edges
        )
        .entered();
        let repo_name = self
            .config
            .repo_name
            .clone()
            .or_else(|| graph_repo_name(self.graph))
            .unwrap_or_else(|| "unknown".to_string());
        export::build(self.graph, repo_name, opts)
    }

    /// Repository shape: languages, modules, core types, and entrypoints.
    pub fn overview(&self, opts: OverviewOptions) -> Result<OverviewReport, QueryError> {
        let _span =
            tracing::debug_span!("query.overview", max_modules = opts.max_modules).entered();
        let repo_name = self
            .config
            .repo_name
            .clone()
            .or_else(|| graph_repo_name(self.graph))
            .unwrap_or_else(|| "unknown".to_string());
        Ok(overview::build(
            self.graph,
            repo_name,
            opts,
            self.config.max_overview_modules,
        ))
    }

    /// Shortest call path(s) from one symbol to another.
    pub fn callchain(
        &self,
        from: &str,
        to: &str,
        opts: CallchainOptions,
    ) -> Result<CallchainReport, QueryError> {
        let _span = tracing::debug_span!(
            "query.callchain",
            from = from,
            to = to,
            max_depth = opts.max_depth
        )
        .entered();
        let from_idx = symbol::resolve_one(self.graph, from)?;
        let to_idx = symbol::resolve_one(self.graph, to)?;
        callchain::build(
            self.graph,
            from_idx,
            to_idx,
            opts,
            self.config.max_callchain_depth,
            self.config.max_callchain_paths,
        )
    }

    fn symbol_ref(&self, idx: petgraph::stable_graph::NodeIndex) -> SymbolRef {
        SymbolRef::from_node(
            self.graph
                .get_node(idx)
                .expect("resolved node index must exist in the graph"),
        )
    }
}

/// Best-effort repository name from the first node's URI.
pub(crate) fn graph_repo_name(graph: &MemoryGraph) -> Option<String> {
    graph
        .graph()
        .node_weights()
        .next()
        .and_then(|node| node.uri().parse().ok())
        .map(|parsed| parsed.repo)
}

/// Entrypoint heuristic shared by blast radius and overview.
///
/// A symbol is an entrypoint when its name is one of the conventional process
/// or handler names, or when it lives in a file whose stem is `main`.
pub(crate) fn is_entrypoint(node: &CodeEntityNode) -> bool {
    if !node.kind().is_callable() {
        return false;
    }

    if matches!(node.name(), "main" | "run" | "init" | "serve" | "handle") {
        return true;
    }

    std::path::Path::new(node.file_path())
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem == "main")
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::Engine;
    use tempfile::tempdir;

    #[test]
    fn queries_this_repository_graph() {
        let store = tempdir().unwrap();
        let config = crate::EngineConfig {
            store_dir: store.path().to_path_buf(),
            ..Default::default()
        };
        let mut engine = Engine::open_with_config(env!("CARGO_MANIFEST_DIR"), config).unwrap();
        let report = engine.index_repository().unwrap();
        assert!(report.nodes_written > 100);

        let query = engine.query();
        for symbol in ["Engine::open", "Linker::link", "MemoryGraph::add_node"] {
            let resolved = query
                .resolve_symbol(symbol)
                .unwrap_or_else(|error| panic!("failed to resolve {symbol}: {error}"));
            assert!(resolved.uri.starts_with("sym://"));
        }

        let neighborhood = query
            .neighborhood("MemoryGraph::add_node", NeighborhoodOptions::default())
            .unwrap();
        assert!(!neighborhood.nodes.is_empty());
    }

    #[test]
    fn engine_query_end_to_end_over_an_indexed_repository() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("main.rs"),
            "struct Store;\nfn save() -> Store { Store }\nfn load() -> Store { save() }\nfn main() { let _ = load(); }\n",
        )
        .unwrap();

        let mut engine = Engine::open(dir.path()).unwrap();
        let report = engine.index_repository().unwrap();
        assert!(report.nodes_written >= 4);

        let query = engine.query();
        let overview = query.overview(OverviewOptions::default()).unwrap();
        assert!(overview.nodes >= 4);
        assert!(
            overview
                .entrypoints
                .iter()
                .any(|symbol| symbol.name == "main")
        );

        let neighborhood = query
            .neighborhood("load", NeighborhoodOptions::default())
            .unwrap();
        assert!(
            neighborhood
                .nodes
                .iter()
                .any(|symbol| symbol.name == "load")
        );

        let impact = query
            .blast_radius("save", BlastRadiusOptions::default())
            .unwrap();
        assert!(
            impact
                .direct_callers
                .iter()
                .any(|symbol| symbol.name == "load")
        );

        let chain = query
            .callchain("main", "save", CallchainOptions::default())
            .unwrap();
        assert_eq!(chain.paths[0].symbols.first().unwrap().name, "main");
        assert_eq!(chain.paths[0].symbols.last().unwrap().name, "save");
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use crate::model::{CodeEdge, SourceSpan, SymbolUri};

    pub(crate) struct Fixture {
        pub graph: MemoryGraph,
        pub repo: String,
    }

    impl Fixture {
        pub(crate) fn new(repo: &str) -> Self {
            Self {
                graph: MemoryGraph::new(),
                repo: repo.to_string(),
            }
        }

        pub(crate) fn add(
            &mut self,
            file: &str,
            scope: Option<&str>,
            name: &str,
            kind: NodeKind,
            line: u32,
        ) -> SymbolUri {
            let language = language_for(file);
            let uri =
                SymbolUri::new(&self.repo, file, scope, name, kind.default_uri_suffix()).unwrap();
            let span = SourceSpan::new(line, 0, line, 0, 0, 0).unwrap();
            let node =
                CodeEntityNode::try_new(uri.clone(), name, kind, file, language, span).unwrap();
            self.graph.add_node(node).unwrap();
            uri
        }

        pub(crate) fn add_file(&mut self, file: &str) {
            self.add(file, None, "file", NodeKind::File, 1);
        }

        pub(crate) fn edge(&mut self, source: &SymbolUri, target: &SymbolUri, kind: EdgeKind) {
            self.graph
                .add_edge(CodeEdge::new(source.clone(), target.clone(), kind))
                .unwrap();
        }
    }

    fn language_for(file: &str) -> &'static str {
        match file.rsplit_once('.').map(|(_, ext)| ext) {
            Some("rs") => "rust",
            Some("py") => "python",
            Some("ts" | "tsx") => "typescript",
            Some("go") => "go",
            _ => "unknown",
        }
    }
}
