//! Deterministic symbol resolution.
//!
//! Users type full URIs, qualified names (`Linker::link`), repository-qualified
//! names (`kg::Linker::link`), or bare names (`link`). Resolution is ordered:
//! exact URI, qualified suffix, unqualified name. More than one match is an
//! error unless the caller explicitly asked for `--all`.

#[cfg(test)]
use petgraph::stable_graph::NodeIndex;

#[cfg(test)]
use crate::graph::MemoryGraph;
use crate::model::{CodeEntityNode, SymbolUri};

use super::source::QuerySource;
use super::{QueryError, SymbolRef};

/// Parsed user query: `[repo::][scope::...]name[:kind]`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NameQuery {
    segments: Vec<String>,
    name: String,
    kind: Option<String>,
}

impl NameQuery {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        let mut parts: Vec<String> = trimmed
            .split("::")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();

        let mut kind = None;
        if let Some(last) = parts.last_mut() {
            let replacement = last.rsplit_once(':').and_then(|(name, suffix)| {
                if !name.is_empty() && is_kind_token(suffix) {
                    Some((name.to_string(), suffix.to_ascii_lowercase()))
                } else {
                    None
                }
            });
            if let Some((name, suffix)) = replacement {
                *last = name;
                kind = Some(suffix);
            }
        }

        let name = parts.pop().unwrap_or_else(|| trimmed.to_string());
        Self {
            segments: parts,
            name,
            kind,
        }
    }

    /// True when the query has enough structure to use the all-node scan.
    fn is_qualified(&self) -> bool {
        !self.segments.is_empty()
    }
}

fn is_kind_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

#[cfg(test)]
/// Resolve exactly one node or fail with [`QueryError`].
pub(crate) fn resolve_one(graph: &MemoryGraph, query: &str) -> Result<NodeIndex, QueryError> {
    let uri = resolve_one_source(graph, query)?;
    Ok(graph
        .get_node_index(&uri)
        .expect("resolved URI must exist in the graph"))
}

#[cfg(test)]
/// Resolve every matching node or fail with [`QueryError::UnknownSymbol`].
pub(crate) fn resolve_all(graph: &MemoryGraph, query: &str) -> Result<Vec<NodeIndex>, QueryError> {
    let uris = resolve_all_source(graph, query)?;
    Ok(uris
        .into_iter()
        .map(|uri| {
            graph
                .get_node_index(&uri)
                .expect("resolved URI must exist in the graph")
        })
        .collect())
}

/// Store-backed variant of [`resolve_one`] returning the canonical URI.
pub(crate) fn resolve_one_source<S: QuerySource>(
    source: &S,
    query: &str,
) -> Result<SymbolUri, QueryError> {
    let mut matches = resolve_internal_source(source, query)?;
    match matches.len() {
        0 => Err(unknown_source(source, query)?),
        1 => Ok(matches.remove(0)),
        _ => {
            matches.sort_by(|left, right| left.as_str().cmp(right.as_str()));
            let mut candidates = Vec::with_capacity(matches.len());
            for uri in matches {
                if let Some(node) = source.get_node(&uri)? {
                    candidates.push(SymbolRef::from_node(&node));
                }
            }
            Err(QueryError::AmbiguousSymbol {
                query: query.trim().to_string(),
                candidates,
            })
        }
    }
}

/// Store-backed variant of [`resolve_all`] returning canonical URIs.
pub(crate) fn resolve_all_source<S: QuerySource>(
    source: &S,
    query: &str,
) -> Result<Vec<SymbolUri>, QueryError> {
    let mut matches = resolve_internal_source(source, query)?;
    if matches.is_empty() {
        return Err(unknown_source(source, query)?);
    }
    matches.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    matches.dedup();
    Ok(matches)
}

fn resolve_internal_source<S: QuerySource>(
    source: &S,
    query: &str,
) -> Result<Vec<SymbolUri>, QueryError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(QueryError::UnknownSymbol {
            query: String::new(),
            suggestions: Vec::new(),
        });
    }

    // 1. Exact canonical URI.
    if trimmed.starts_with("sym://") {
        let uri: SymbolUri = match trimmed.parse() {
            Ok(uri) => uri,
            Err(_) => return Err(unknown_source(source, trimmed)?),
        };
        return Ok(if source.get_node(&uri)?.is_some() {
            vec![uri]
        } else {
            Vec::new()
        });
    }

    // 1b. Short symbol ID (`sym:ab12cd34`).
    if trimmed.starts_with("sym:") && !trimmed.starts_with("sym://") {
        let mut matches = Vec::new();
        source.for_each_node(&mut |node| {
            if super::serializers::short_symbol_id(node.uri().as_str()) == trimmed {
                matches.push(node.uri().clone());
            }
            Ok(())
        })?;
        return Ok(matches);
    }

    let name_query = NameQuery::parse(trimmed);
    if name_query.name.is_empty() {
        return Ok(Vec::new());
    }

    let nodes = source.nodes_by_name(&name_query.name)?;
    let mut matches = Vec::new();
    for node in nodes {
        let matched = if name_query.is_qualified() {
            node_matches(&node, &name_query)
        } else {
            kind_matches(&node, &name_query)
        };
        if matched {
            matches.push(node.uri().clone());
        }
    }
    Ok(matches)
}

fn node_matches(node: &CodeEntityNode, query: &NameQuery) -> bool {
    if node.name() != query.name || !kind_matches(node, query) {
        return false;
    }

    let Ok(parsed) = node.uri().parse() else {
        return false;
    };

    let mut path: Vec<&str> = Vec::new();
    path.push(parsed.repo.as_str());
    if let Some(scope) = parsed.scope.as_deref() {
        path.extend(scope.split("::"));
    }
    path.push(parsed.name.as_str());

    // Match a trailing run of components so both `Linker::link` and
    // `kg::Linker::link` select the same node without a repo-wide scan by name.
    let mut wanted: Vec<&str> = query.segments.iter().map(String::as_str).collect();
    wanted.push(query.name.as_str());
    if wanted.len() > path.len() {
        return false;
    }

    let tail = &path[path.len() - wanted.len()..];
    tail == wanted.as_slice()
}

fn kind_matches(node: &CodeEntityNode, query: &NameQuery) -> bool {
    match query.kind.as_deref() {
        None => true,
        Some(kind) => {
            let kind = kind.to_ascii_lowercase();
            kind == node.kind().default_uri_suffix() || kind == node.kind().as_str()
        }
    }
}

#[cfg(test)]
fn node_uri(graph: &MemoryGraph, idx: NodeIndex) -> &str {
    graph
        .get_node(idx)
        .map(|node| node.uri().as_str())
        .unwrap_or("")
}

fn unknown_source<S: QuerySource>(source: &S, query: &str) -> Result<QueryError, QueryError> {
    Ok(QueryError::UnknownSymbol {
        query: query.to_string(),
        suggestions: suggestions_source(source, query)?,
    })
}

/// Deterministic near matches: case-insensitive name/URI containment, then URI
/// order. The list is intentionally small (five) so the CLI stays readable.
fn suggestions_source<S: QuerySource>(source: &S, query: &str) -> Result<Vec<String>, QueryError> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok(Vec::new());
    }

    let mut matches = Vec::new();
    source.for_each_node(&mut |node| {
        if node.name().to_ascii_lowercase().contains(&needle)
            || node.uri().as_str().to_ascii_lowercase().contains(&needle)
        {
            matches.push(node.uri().as_str().to_string());
        }
        Ok(())
    })?;
    matches.sort_unstable();
    matches.dedup();
    matches.truncate(5);
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EdgeKind, NodeKind};

    fn sample() -> (MemoryGraph, SymbolUri, SymbolUri) {
        let mut f = super::super::fixtures::Fixture::new("kg");
        let link = f.add(
            "src/resolver/linker.rs",
            Some("Linker"),
            "link",
            NodeKind::Method,
            20,
        );
        let link_with_scope = f.add(
            "src/resolver/linker.rs",
            Some("Linker"),
            "link_with_scope",
            NodeKind::Method,
            40,
        );
        let engine_link = f.add(
            "src/engine/mod.rs",
            Some("Engine"),
            "link",
            NodeKind::Method,
            80,
        );
        f.edge(&link, &link_with_scope, EdgeKind::Calls);
        f.edge(&engine_link, &link, EdgeKind::Calls);
        (f.graph, link, engine_link)
    }

    #[test]
    fn resolves_exact_uri_first() {
        let (graph, link, _) = sample();
        assert_eq!(
            resolve_one(&graph, link.as_str()).unwrap(),
            graph.get_node_index(&link).unwrap()
        );
    }

    #[test]
    fn resolves_qualified_name_suffix() {
        let (graph, link, _) = sample();
        assert_eq!(
            resolve_one(&graph, "Linker::link").unwrap(),
            graph.get_node_index(&link).unwrap()
        );
    }

    #[test]
    fn resolves_repository_qualified_name() {
        let (graph, link, _) = sample();
        assert_eq!(
            resolve_one(&graph, "kg::Linker::link").unwrap(),
            graph.get_node_index(&link).unwrap()
        );
    }

    #[test]
    fn resolves_unqualified_name_when_unique() {
        let mut f = super::super::fixtures::Fixture::new("kg");
        let save = f.add("src/store.rs", None, "save", NodeKind::Function, 3);
        assert_eq!(
            resolve_one(&f.graph, "save").unwrap(),
            f.graph.get_node_index(&save).unwrap()
        );
    }

    #[test]
    fn ambiguous_unqualified_name_lists_candidates() {
        let (graph, _, _) = sample();
        let err = resolve_one(&graph, "link").unwrap_err();
        match err {
            QueryError::AmbiguousSymbol { query, candidates } => {
                assert_eq!(query, "link");
                assert_eq!(candidates.len(), 2);
                assert!(candidates.windows(2).all(|pair| pair[0].uri <= pair[1].uri));
            }
            other => panic!("expected ambiguity, got {other:?}"),
        }
    }

    #[test]
    fn kind_suffix_disambiguates() {
        let mut f = super::super::fixtures::Fixture::new("kg");
        let getter = f.add("src/a.rs", None, "item", NodeKind::Function, 1);
        f.add("src/a.rs", None, "item", NodeKind::Struct, 5);
        assert_eq!(
            resolve_one(&f.graph, "item:fn").unwrap(),
            f.graph.get_node_index(&getter).unwrap()
        );
    }

    #[test]
    fn unknown_symbol_has_deterministic_suggestions() {
        let (graph, _, _) = sample();
        let err = resolve_one(&graph, "linker").unwrap_err();
        match err {
            QueryError::UnknownSymbol { query, suggestions } => {
                assert_eq!(query, "linker");
                assert!(!suggestions.is_empty());
                assert!(suggestions.windows(2).all(|pair| pair[0] <= pair[1]));
            }
            other => panic!("expected unknown symbol, got {other:?}"),
        }
    }

    #[test]
    fn resolve_all_returns_every_match_sorted() {
        let (graph, _, _) = sample();
        let all = resolve_all(&graph, "link").unwrap();
        assert_eq!(all.len(), 2);
        let uris: Vec<_> = all.iter().map(|idx| node_uri(&graph, *idx)).collect();
        assert!(uris.windows(2).all(|pair| pair[0] <= pair[1]));
    }
}
