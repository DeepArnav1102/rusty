//! Property-based coverage for the persistence, URI, graph, and serializer
//! contracts introduced in Phases 2–7.
//!
//! These tests complement the hand-picked unit cases with generated inputs. A
//! failure prints the seed and the minimal counterexample from `proptest`.

use kg::{
    CodeEdge, CodeEntityNode, EdgeKind, FileIndex, GraphStore, MemoryGraph, NodeKind,
    STORAGE_SCHEMA_VERSION, SourceSpan, SubgraphEdge, SymbolRef, SymbolUri, ValidateRecord,
    decode_record, encode_record,
};
use proptest::prelude::*;

fn component() -> impl Strategy<Value = String> {
    "[A-Za-z_][A-Za-z0-9_]{0,24}".prop_map(String::from)
}

fn path() -> impl Strategy<Value = String> {
    prop::collection::vec(component(), 1..4).prop_map(|segments| segments.join("/"))
}

fn kind() -> impl Strategy<Value = NodeKind> {
    prop::sample::select(vec![
        NodeKind::Function,
        NodeKind::Method,
        NodeKind::Struct,
        NodeKind::Trait,
        NodeKind::Module,
        NodeKind::Constant,
    ])
}

fn edge_kind() -> impl Strategy<Value = EdgeKind> {
    prop::sample::select(vec![
        EdgeKind::Calls,
        EdgeKind::Imports,
        EdgeKind::Contains,
        EdgeKind::ReturnsType,
        EdgeKind::CoChangedWith,
    ])
}

fn span() -> impl Strategy<Value = SourceSpan> {
    (0u32..2_000, 0u32..100, 0u32..100).prop_map(|(start, delta, end_col)| {
        let end = start.saturating_add(delta);
        SourceSpan::new(
            start,
            0,
            end,
            end_col,
            start as usize * 16,
            end as usize * 16 + end_col as usize,
        )
        .expect("generated span must be ordered")
    })
}

fn node() -> impl Strategy<Value = CodeEntityNode> {
    (
        component(),
        path(),
        component(),
        prop::option::of(component()),
        kind(),
        span(),
        prop::sample::select(vec!["rust", "python", "typescript", "go"]),
    )
        .prop_map(|(repo, file_path, name, scope, kind, span, language)| {
            let uri = SymbolUri::new(
                &repo,
                &file_path,
                scope.as_deref(),
                &name,
                kind.default_uri_suffix(),
            )
            .expect("generated URI must be valid");
            CodeEntityNode::try_new(uri, name, kind, file_path, language, span)
                .expect("generated node must be valid")
        })
}

fn edge() -> impl Strategy<Value = CodeEdge> {
    (
        node(),
        node(),
        edge_kind(),
        0.0f32..=1.0f32,
        prop::option::of(span()),
    )
        .prop_map(|(source, target, kind, confidence, call_site)| {
            let mut edge = CodeEdge::new(source.uri().clone(), target.uri().clone(), kind)
                .with_confidence(confidence)
                .expect("generated confidence is in range");
            if let Some(span) = call_site {
                edge = edge.with_call_site(span);
            }
            edge
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn uri_roundtrips_through_canonical_text(
        repo in component(),
        file_path in path(),
        name in component(),
        scope in prop::option::of(component()),
        kind_suffix in "[a-z][a-z0-9_]{0,8}",
    ) {
        let uri = SymbolUri::new(&repo, &file_path, scope.as_deref(), &name, &kind_suffix)
            .expect("generated URI must be valid");
        let reparsed: SymbolUri = uri.as_str().parse().expect("canonical URI must parse");
        prop_assert_eq!(&reparsed, &uri);

        let parsed = uri.parse().expect("canonical URI must expose components");
        prop_assert_eq!(parsed.repo, repo);
        prop_assert_eq!(parsed.file_path, file_path);
        prop_assert_eq!(parsed.name, name);
        prop_assert_eq!(parsed.scope, scope);
        prop_assert_eq!(parsed.kind_suffix, kind_suffix.to_ascii_lowercase());
    }

    #[test]
    fn arbitrary_strings_never_panic_and_roundtrip_when_valid(raw in ".{0,200}") {
        if let Ok(uri) = raw.parse::<SymbolUri>() {
            let reparsed: SymbolUri = uri.as_str().parse().expect("valid URI must reparse");
            prop_assert_eq!(reparsed, uri);
        }
    }

    #[test]
    fn node_codec_roundtrips(node in node()) {
        let bytes = encode_record(&node).expect("node must encode");
        let decoded: CodeEntityNode = decode_record(&bytes).expect("node must decode");
        prop_assert_eq!(decoded, node);
    }

    #[test]
    fn edge_codec_roundtrips(edge in edge()) {
        let bytes = encode_record(&edge).expect("edge must encode");
        let decoded: CodeEdge = decode_record(&bytes).expect("edge must decode");
        prop_assert_eq!(decoded, edge);
    }

    #[test]
    fn file_index_roundtrips_and_stays_sorted(
        file_path in path(),
        names in prop::collection::vec(component(), 1..12),
    ) {
        let uris = names
            .iter()
            .map(|name| {
                SymbolUri::new("repo", &file_path, None, name, "fn")
                    .expect("generated file index URI must be valid")
            })
            .collect::<Vec<_>>();
        let index = FileIndex::new(&file_path, uris);
        prop_assert!(index.validate_record().is_ok());
        prop_assert!(index.nodes().windows(2).all(|pair| pair[0] < pair[1]));

        let bytes = kg::encode_record(&index).expect("file index must encode");
        let decoded: FileIndex = decode_record(&bytes).expect("file index must decode");
        prop_assert_eq!(decoded, index);
    }

    #[test]
    fn graph_add_and_remove_preserves_integrity(count in 0usize..40) {
        let mut graph = MemoryGraph::new();
        let mut uris = Vec::with_capacity(count);
        for index in 0..count {
            let file_path = format!("src/f{}.rs", index % 7);
            let name = format!("fn_{index}");
            let uri = SymbolUri::new("repo", &file_path, None, &name, "fn").unwrap();
            let node = CodeEntityNode::try_new(
                uri.clone(),
                name,
                NodeKind::Function,
                file_path,
                "rust",
                SourceSpan::zero(),
            )
            .unwrap();
            graph.add_node(node).unwrap();
            uris.push(uri);
        }

        for index in 0..count.saturating_sub(1) {
            graph
                .add_edge(CodeEdge::new(
                    uris[index].clone(),
                    uris[index + 1].clone(),
                    EdgeKind::Calls,
                ))
                .unwrap();
        }
        prop_assert!(graph.validate_integrity().is_ok());

        for uri in uris.iter().step_by(2) {
            graph.remove_node_by_uri(uri);
        }
        prop_assert!(graph.validate_integrity().is_ok());
    }

    #[test]
    fn presentation_types_roundtrip_through_json(
        repo in component(),
        file_path in path(),
        name in component(),
        start_line in 0u32..10_000,
        end_line in 0u32..10_000,
    ) {
        let (start_line, end_line) = if start_line <= end_line {
            (start_line, end_line)
        } else {
            (end_line, start_line)
        };
        let symbol = SymbolRef {
            uri: format!("sym://{repo}/{file_path}#{name}:fn"),
            repo: repo.clone(),
            name: name.clone(),
            qualified_name: name.clone(),
            kind: NodeKind::Function,
            file_path: file_path.clone(),
            language: "rust".to_string(),
            start_line,
            end_line,
            signature: Some(format!("fn {name}()")),
            docstring: None,
        };
        let json = serde_json::to_string(&symbol).unwrap();
        let decoded: SymbolRef = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(decoded, symbol);

        let edge = SubgraphEdge {
            source_uri: format!("sym://{repo}/{file_path}#a:fn"),
            target_uri: format!("sym://{repo}/{file_path}#b:fn"),
            kind: EdgeKind::Calls,
            confidence: 0.5,
            call_site: None,
        };
        let json = serde_json::to_string(&edge).unwrap();
        let decoded: SubgraphEdge = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(decoded, edge);
    }
}

#[test]
fn store_load_order_is_independent_of_insertion_order() {
    for count in [1usize, 2, 5, 10, 20] {
        let directory = tempfile::tempdir().unwrap();
        let store = GraphStore::open(directory.path().join("graph.redb")).unwrap();

        let mut nodes = Vec::with_capacity(count);
        for index in 0..count {
            let file_path = format!("src/f{index:03}.rs");
            let name = format!("fn_{index:03}");
            let uri = SymbolUri::new("repo", &file_path, None, &name, "fn").unwrap();
            nodes.push(
                CodeEntityNode::try_new(
                    uri,
                    name,
                    NodeKind::Function,
                    file_path,
                    "rust",
                    SourceSpan::zero(),
                )
                .unwrap(),
            );
        }

        // Insert in reverse order; the store must still return canonical order.
        for node in nodes.iter().rev() {
            store.save_batch(std::slice::from_ref(node), &[]).unwrap();
        }
        let (loaded, _) = store.load_all().unwrap();
        assert_eq!(loaded.len(), nodes.len());
        assert!(loaded.windows(2).all(|pair| pair[0].uri() <= pair[1].uri()));
        assert_eq!(store.verify().unwrap().nodes, nodes.len());
        assert_eq!(store.schema_version().unwrap(), STORAGE_SCHEMA_VERSION);
    }
}
