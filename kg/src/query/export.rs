//! Whole-graph export.
//!
//! Unlike the symbol-centric queries, an export copies every node and edge out
//! of the store into a presentation-ready report. The report is deterministic:
//! nodes are sorted by URI and edges by `(source, kind, target)`, so the same
//! store always produces byte-identical JSON, DOT, or Mermaid output.

use std::collections::HashSet;

use crate::graph::MemoryGraph;
use crate::model::EdgeKind;

use super::{SubgraphEdge, SymbolRef};

/// Options for a whole-graph export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOptions {
    /// `None` exports every edge kind.
    pub edge_kinds: Option<Vec<EdgeKind>>,
    /// Maximum nodes to emit. `usize::MAX` means no limit.
    pub max_nodes: usize,
    /// Maximum edges to emit. `usize::MAX` means no limit.
    pub max_edges: usize,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            edge_kinds: None,
            max_nodes: usize::MAX,
            max_edges: usize::MAX,
        }
    }
}

/// A complete, presentation-ready snapshot of the graph.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportReport {
    /// Repository name used in the report.
    pub repo: String,
    /// Emitted nodes, sorted by URI.
    pub nodes: Vec<SymbolRef>,
    /// Emitted edges, sorted by `(source, kind, target)`.
    pub edges: Vec<SubgraphEdge>,
    /// Number of nodes in the store before any cap was applied.
    pub total_nodes: usize,
    /// Number of edges in the store before any cap was applied.
    pub total_edges: usize,
    /// True when `max_nodes` or `max_edges` dropped part of the graph.
    pub truncated: bool,
}

/// Build an export report from an in-memory graph.
pub(crate) fn build(graph: &MemoryGraph, repo: String, opts: ExportOptions) -> ExportReport {
    let total_nodes = graph.node_count();
    let total_edges = graph.edge_count();

    let max_nodes = opts.max_nodes.max(1);
    let max_edges = opts.max_edges.max(1);

    let mut nodes: Vec<SymbolRef> = graph
        .graph()
        .node_weights()
        .map(SymbolRef::from_node)
        .collect();
    nodes.sort_by(|left, right| left.uri.cmp(&right.uri));

    let truncated_nodes = nodes.len() > max_nodes;
    if truncated_nodes {
        nodes.truncate(max_nodes);
    }
    let included: HashSet<&str> = nodes.iter().map(|node| node.uri.as_str()).collect();

    let mut edges = Vec::new();
    for edge_index in graph.graph().edge_indices() {
        let Some((source_index, target_index)) = graph.graph().edge_endpoints(edge_index) else {
            continue;
        };
        let Some(edge) = graph.graph().edge_weight(edge_index) else {
            continue;
        };
        if let Some(allowed) = opts.edge_kinds.as_deref()
            && !allowed.contains(&edge.kind())
        {
            continue;
        }
        let (Some(source), Some(target)) =
            (graph.get_node(source_index), graph.get_node(target_index))
        else {
            continue;
        };
        if !included.contains(source.uri().as_str()) || !included.contains(target.uri().as_str()) {
            continue;
        }
        edges.push(SubgraphEdge::from_graph_edge(source, target, edge));
    }
    edges.sort_by(|left, right| {
        left.source_uri
            .cmp(&right.source_uri)
            .then_with(|| left.kind.as_str().cmp(right.kind.as_str()))
            .then_with(|| left.target_uri.cmp(&right.target_uri))
    });

    let truncated_edges = edges.len() > max_edges;
    if truncated_edges {
        edges.truncate(max_edges);
    }

    ExportReport {
        repo,
        nodes,
        edges,
        total_nodes,
        total_edges,
        truncated: truncated_nodes || truncated_edges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;
    use crate::query::fixtures::Fixture;

    fn fixture() -> Fixture {
        let mut f = Fixture::new("kg");
        let entry = f.add("src/main.rs", None, "main", NodeKind::Function, 1);
        let load = f.add("src/lib.rs", None, "load", NodeKind::Function, 3);
        let save = f.add("src/store.rs", None, "save", NodeKind::Function, 7);
        f.edge(&entry, &load, EdgeKind::Calls);
        f.edge(&load, &save, EdgeKind::Calls);
        f.edge(&entry, &load, EdgeKind::Contains);
        f
    }

    #[test]
    fn exports_every_node_and_edge_sorted() {
        let f = fixture();
        let report = build(&f.graph, f.repo.clone(), ExportOptions::default());

        assert_eq!(report.nodes.len(), 3);
        assert_eq!(report.edges.len(), 3);
        assert_eq!(report.total_nodes, 3);
        assert_eq!(report.total_edges, 3);
        assert!(!report.truncated);

        let uris: Vec<_> = report.nodes.iter().map(|node| node.uri.as_str()).collect();
        let mut sorted = uris.clone();
        sorted.sort_unstable();
        assert_eq!(uris, sorted);
    }

    #[test]
    fn edge_filter_keeps_all_nodes() {
        let f = fixture();
        let report = build(
            &f.graph,
            f.repo.clone(),
            ExportOptions {
                edge_kinds: Some(vec![EdgeKind::Calls]),
                ..Default::default()
            },
        );

        assert_eq!(report.nodes.len(), 3);
        assert_eq!(report.edges.len(), 2);
        assert!(report.edges.iter().all(|edge| edge.kind == EdgeKind::Calls));
    }

    #[test]
    fn node_cap_drops_edges_with_missing_endpoints() {
        let f = fixture();
        let report = build(
            &f.graph,
            f.repo.clone(),
            ExportOptions {
                max_nodes: 1,
                ..Default::default()
            },
        );

        assert_eq!(report.nodes.len(), 1);
        assert_eq!(report.edges.len(), 0);
        assert!(report.truncated);
        assert_eq!(report.total_nodes, 3);
    }

    #[test]
    fn edge_cap_marks_truncation() {
        let f = fixture();
        let report = build(
            &f.graph,
            f.repo.clone(),
            ExportOptions {
                max_edges: 1,
                ..Default::default()
            },
        );

        assert_eq!(report.nodes.len(), 3);
        assert_eq!(report.edges.len(), 1);
        assert!(report.truncated);
        assert_eq!(report.total_edges, 3);
    }
}
