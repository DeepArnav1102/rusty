//! On-disk table definitions and record formats.
//!
//! The storage layer uses redb's borrowed key/value types (`&str` and `&[u8]`)
//! so reads can expose pages without first allocating an intermediate `String`
//! or `Vec<u8>`. Record bodies are still encoded through the validated codec in
//! [`crate::persistence`]; the borrowed bytes are the codec's versioned
//! envelope, not raw Serde output.
//!
//! Four tables make up a store:
//!
//! | Table | Key | Value |
//! |---|---|---|
//! | `TABLE_NODES` | canonical `SymbolUri` text | encoded [`crate::model::CodeEntityNode`] |
//! | `TABLE_EDGES` | [`edge_key`] | encoded [`crate::model::CodeEdge`] |
//! | `TABLE_FILE_INDEX` | repository-relative file path | encoded [`FileIndex`] |
//! | `TABLE_META` | metadata key | UTF-8 metadata value |
//!
//! Keys are canonical and deterministic. Nodes are keyed by their URI; edges by
//! a NUL-separated `(source, target, kind)` tuple. `SymbolUri` rejects control
//! characters, so a NUL separator cannot occur inside a URI and the edge key is
//! unambiguous without length prefixes.

use redb::TableDefinition;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::model::{CodeEdge, CodeEntityNode, EdgeKind, SymbolUri};
use crate::persistence::{CodecError, MAX_RECORD_BYTES, ValidateRecord, decode_record, encode_record};

/// Version of the physical table layout.
///
/// This is intentionally separate from the record [`crate::persistence::SCHEMA_VERSION`]:
/// the record envelope describes one value, while this version describes the
/// set of tables and their metadata. Bump it when a migration is required.
pub const STORAGE_SCHEMA_VERSION: u32 = 3;

/// Metadata key holding the physical schema version.
pub const META_SCHEMA_VERSION: &str = "schema_version";
/// Metadata key holding the repository name that produced the graph.
pub const META_REPO_NAME: &str = "repo_name";
/// Metadata key holding the last indexed VCS commit, maintained by Phase 5.
pub const META_LAST_COMMIT: &str = "last_commit";
/// Metadata key recording whether a hook failure left the graph stale.
pub const META_GRAPH_STALE: &str = "graph_stale";

pub(crate) const TABLE_NODES: TableDefinition<&str, &[u8]> = TableDefinition::new("kg.nodes");
pub(crate) const TABLE_EDGES: TableDefinition<&str, &[u8]> = TableDefinition::new("kg.edges");
pub(crate) const TABLE_NODE_EDGES: TableDefinition<(&str, &str), ()> =
    TableDefinition::new("kg.node_edges");
/// Edges keyed by source URI, then canonical edge key.
pub(crate) const TABLE_EDGE_SOURCES: TableDefinition<(&str, &str), ()> =
    TableDefinition::new("kg.edge_sources");
/// Edges keyed by target URI, then canonical edge key.
pub(crate) const TABLE_EDGE_TARGETS: TableDefinition<(&str, &str), ()> =
    TableDefinition::new("kg.edge_targets");
/// Edges incident to any node in a repository-relative file.
pub(crate) const TABLE_EDGE_FILES: TableDefinition<(&str, &str), ()> =
    TableDefinition::new("kg.edge_files");
/// Canonical edge display order `(source, kind, target)`, mapping to the
/// primary `edge_key`. Lets export stream edges in deterministic output order
/// without collecting and sorting the whole edge table.
pub(crate) const TABLE_EDGE_ORDER: TableDefinition<&str, &str> =
    TableDefinition::new("kg.edge_order");
/// Node names indexed by `(unqualified_name, uri)` so symbol resolution can
/// load only matching nodes from a read-only store.
pub(crate) const TABLE_NODE_NAMES: TableDefinition<(&str, &str), ()> =
    TableDefinition::new("kg.node_names");
pub(crate) const TABLE_FILE_INDEX: TableDefinition<&str, &[u8]> = TableDefinition::new("kg.files");
pub(crate) const TABLE_META: TableDefinition<&str, &[u8]> = TableDefinition::new("kg.meta");

/// Build the deterministic primary key for an edge.
///
/// The separator is `NUL`, which [`SymbolUri`] forbids in every component.
/// `EdgeKind::as_str` is the stable uppercase wire code, not `Debug` output, so
/// the key survives enum formatting changes.
pub fn edge_key(source: &SymbolUri, target: &SymbolUri, kind: EdgeKind) -> String {
    format!("{}\u{0}{}\u{0}{}", source, target, kind.as_str())
}

/// Deterministic export-order key for an edge.
///
/// The primary [`edge_key`] is ordered by `(source, target, kind)`; export
/// promises `(source, kind, target)`. Both separators are `NUL`, which cannot
/// appear in a URI or kind token.
pub fn edge_order_key(source: &SymbolUri, kind: EdgeKind, target: &SymbolUri) -> String {
    format!("{}\u{0}{}\u{0}{}", source, kind.as_str(), target)
}

/// The nodes stored for one repository-relative file.
///
/// The file index makes "remove this file" a bounded lookup instead of a full
/// node-table scan. It is stored as a validated record so a corrupt index is
/// rejected by the same trust boundary as nodes and edges.
///
/// `FileIndex::new` sorts and de-duplicates the node URIs. [`ValidateRecord`]
/// additionally requires a non-empty, strictly ordered list and that every URI
/// belongs to `file_path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIndex {
    file_path: String,
    nodes: Vec<SymbolUri>,
}

impl FileIndex {
    /// Create an index with sorted, de-duplicated node URIs.
    pub fn new(file_path: impl Into<String>, mut nodes: Vec<SymbolUri>) -> Self {
        nodes.sort();
        nodes.dedup();
        Self {
            file_path: file_path.into(),
            nodes,
        }
    }

    /// Repository-relative file path this index describes.
    pub fn file_path(&self) -> &str {
        &self.file_path
    }

    /// Sorted node URIs belonging to the file.
    pub fn nodes(&self) -> &[SymbolUri] {
        &self.nodes
    }

    /// Number of indexed nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// True when the index names no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

impl ValidateRecord for FileIndex {
    fn validate_record(&self) -> Result<(), String> {
        if self.nodes.is_empty() {
            return Err("file index must contain at least one node".to_string());
        }

        let mut previous: Option<&SymbolUri> = None;
        for uri in &self.nodes {
            let parsed = uri
                .parse()
                .map_err(|error| format!("invalid node URI in file index: {error}"))?;

            if parsed.file_path != self.file_path {
                return Err(format!(
                    "file index for '{}' contains a node from '{}'",
                    self.file_path, parsed.file_path
                ));
            }

            if let Some(previous) = previous
                && previous >= uri
            {
                return Err("file index node URIs must be strictly sorted and unique".to_string());
            }
            previous = Some(uri);
        }

        Ok(())
    }
}

const COMPRESSED_PREFIX: &[u8; 4] = b"KGZ1";
const MAX_MATCH: usize = 130;
const MAX_LITERAL: usize = 128;
const WINDOW: usize = u16::MAX as usize;

fn compress_bytes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 4 + input.len());
    out.extend_from_slice(COMPRESSED_PREFIX);
    out.extend_from_slice(&(input.len() as u32).to_le_bytes());

    let mut table: HashMap<[u8; 3], usize> = HashMap::new();
    let mut literals = Vec::new();
    let mut i = 0usize;

    let flush_literals = |out: &mut Vec<u8>, literals: &mut Vec<u8>| {
        for chunk in literals.chunks(MAX_LITERAL) {
            out.push((chunk.len() - 1) as u8);
            out.extend_from_slice(chunk);
        }
        literals.clear();
    };

    while i < input.len() {
        let mut matched = None;
        if i + 3 <= input.len() {
            let key = [input[i], input[i + 1], input[i + 2]];
            if let Some(&previous) = table.get(&key) {
                if i - previous <= WINDOW {
                    let mut length = 3usize;
                    while length < MAX_MATCH
                        && i + length < input.len()
                        && input[previous + length] == input[i + length]
                    {
                        length += 1;
                    }
                    matched = Some((i - previous, length));
                }
            }
            table.insert(key, i);
        }

        if let Some((offset, length)) = matched {
            flush_literals(&mut out, &mut literals);
            out.push(0x80 | ((length - 3) as u8));
            out.extend_from_slice(&(offset as u16).to_le_bytes());
            for position in i + 1..(i + length).min(input.len()) {
                if position + 3 <= input.len() {
                    table.insert(
                        [input[position], input[position + 1], input[position + 2]],
                        position,
                    );
                }
            }
            i += length;
        } else {
            literals.push(input[i]);
            if literals.len() == MAX_LITERAL {
                flush_literals(&mut out, &mut literals);
            }
            i += 1;
        }
    }
    flush_literals(&mut out, &mut literals);
    out
}

fn decompress_bytes(bytes: &[u8]) -> Result<Vec<u8>, CodecError> {
    if bytes.len() < 8 || &bytes[..4] != COMPRESSED_PREFIX {
        return Err(CodecError::InvalidRecord(
            "invalid compressed record header".to_string(),
        ));
    }
    let original_len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as u64;
    if original_len > MAX_RECORD_BYTES {
        return Err(CodecError::TooLarge {
            size: original_len,
            max: MAX_RECORD_BYTES,
        });
    }
    let mut out = Vec::with_capacity(original_len as usize);
    let mut i = 8usize;
    while i < bytes.len() {
        let control = bytes[i];
        i += 1;
        if control & 0x80 == 0 {
            let length = (control as usize) + 1;
            if i + length > bytes.len() {
                return Err(CodecError::InvalidRecord(
                    "truncated compressed literal run".to_string(),
                ));
            }
            out.extend_from_slice(&bytes[i..i + length]);
            i += length;
        } else {
            if i + 2 > bytes.len() {
                return Err(CodecError::InvalidRecord(
                    "truncated compressed match offset".to_string(),
                ));
            }
            let length = ((control & 0x7f) as usize) + 3;
            let offset = u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
            i += 2;
            if offset == 0 || offset > out.len() {
                return Err(CodecError::InvalidRecord(
                    "compressed match offset is out of range".to_string(),
                ));
            }
            if out.len() + length > original_len as usize {
                return Err(CodecError::InvalidRecord(
                    "compressed record expands beyond declared length".to_string(),
                ));
            }
            for _ in 0..length {
                let byte = out[out.len() - offset];
                out.push(byte);
            }
        }
        if out.len() > original_len as usize {
            return Err(CodecError::InvalidRecord(
                "compressed record expands beyond declared length".to_string(),
            ));
        }
    }
    if out.len() != original_len as usize {
        return Err(CodecError::InvalidRecord(format!(
            "compressed record decoded to {} bytes, expected {original_len}",
            out.len()
        )));
    }
    Ok(out)
}

fn encode_compressed_record<T>(payload: &T) -> Result<Vec<u8>, CodecError>
where
    T: Serialize + ValidateRecord,
{
    let raw = encode_record(payload)?;
    let compressed = compress_bytes(&raw);
    if compressed.len() + 4 < raw.len() {
        Ok(compressed)
    } else {
        Ok(raw)
    }
}

fn decode_compressed_record<T>(bytes: &[u8]) -> Result<T, CodecError>
where
    T: serde::de::DeserializeOwned + ValidateRecord,
{
    if bytes.starts_with(COMPRESSED_PREFIX) {
        let raw = decompress_bytes(bytes)?;
        decode_record(&raw)
    } else {
        decode_record(bytes)
    }
}

pub(crate) fn encode_node(node: &CodeEntityNode) -> Result<Vec<u8>, CodecError> {
    encode_compressed_record(node)
}

pub(crate) fn decode_node(bytes: &[u8]) -> Result<CodeEntityNode, CodecError> {
    decode_compressed_record(bytes)
}

pub(crate) fn encode_edge(edge: &CodeEdge) -> Result<Vec<u8>, CodecError> {
    encode_compressed_record(edge)
}

pub(crate) fn decode_edge(bytes: &[u8]) -> Result<CodeEdge, CodecError> {
    decode_compressed_record(bytes)
}

pub(crate) fn encode_file_index(index: &FileIndex) -> Result<Vec<u8>, CodecError> {
    encode_compressed_record(index)
}

pub(crate) fn decode_file_index(bytes: &[u8]) -> Result<FileIndex, CodecError> {
    decode_compressed_record(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NodeKind, SourceSpan};

    fn uri(file_path: &str, name: &str) -> SymbolUri {
        SymbolUri::new("repo", file_path, None, name, "fn").unwrap()
    }

    #[test]
    fn test_edge_key_uses_stable_kind_and_cannot_collide() {
        let source = SymbolUri::new("repo", "a.rs", None, "a", "fn").unwrap();
        let target = SymbolUri::new("repo", "b.rs", None, "b", "fn").unwrap();

        let calls = edge_key(&source, &target, EdgeKind::Calls);
        let imports = edge_key(&source, &target, EdgeKind::Imports);
        assert_ne!(calls, imports);
        assert!(calls.contains("\u{0}"));
        assert!(calls.ends_with("CALLS"));
        assert_eq!(calls, format!("{source}\u{0}{target}\u{0}CALLS"));
    }

    #[test]
    fn test_file_index_sorts_and_deduplicates() {
        let index = FileIndex::new(
            "src/a.rs",
            vec![
                uri("src/a.rs", "b"),
                uri("src/a.rs", "a"),
                uri("src/a.rs", "b"),
            ],
        );
        assert_eq!(index.len(), 2);
        assert!(!index.is_empty());
        assert!(index.validate_record().is_ok());
        assert!(index.nodes()[0].as_str().ends_with("#a:fn"));
        assert!(index.nodes()[1].as_str().ends_with("#b:fn"));
    }

    #[test]
    fn test_file_index_rejects_empty_duplicate_and_foreign_nodes() {
        let empty = FileIndex {
            file_path: "src/a.rs".to_string(),
            nodes: Vec::new(),
        };
        assert!(empty.validate_record().is_err());

        let duplicate = FileIndex {
            file_path: "src/a.rs".to_string(),
            nodes: vec![uri("src/a.rs", "a"), uri("src/a.rs", "a")],
        };
        assert!(duplicate.validate_record().is_err());

        let foreign = FileIndex {
            file_path: "src/a.rs".to_string(),
            nodes: vec![uri("src/b.rs", "a")],
        };
        assert!(foreign.validate_record().is_err());
    }

    #[test]
    fn test_file_index_roundtrips_through_codec() {
        let index = FileIndex::new("src/a.rs", vec![uri("src/a.rs", "load")]);
        let bytes = encode_file_index(&index).unwrap();
        let decoded = decode_file_index(&bytes).unwrap();
        assert_eq!(index, decoded);
    }

    #[test]
    fn test_node_record_roundtrips_through_schema() {
        let node = CodeEntityNode::try_new(
            uri("src/a.rs", "load"),
            "load",
            NodeKind::Function,
            "src/a.rs",
            "rust",
            SourceSpan::zero(),
        )
        .unwrap();
        let bytes = encode_node(&node).unwrap();
        assert_eq!(decode_node(&bytes).unwrap(), node);
    }

    #[test]
    fn test_compressed_record_roundtrip_and_reduces_size() {
        let repeating = "repeated_signature_segment_".repeat(64);
        let node = CodeEntityNode::try_new(
            uri("src/a.rs", "load"),
            "load",
            NodeKind::Function,
            "src/a.rs",
            "rust",
            SourceSpan::zero(),
        )
        .unwrap()
        .with_signature(repeating.clone())
        .with_docstring(repeating);
        let raw = encode_record(&node).unwrap();
        let encoded = encode_node(&node).unwrap();
        assert!(encoded.starts_with(COMPRESSED_PREFIX));
        assert!(encoded.len() < raw.len());
        assert_eq!(decode_node(&encoded).unwrap(), node);

        let edge = CodeEdge::new(
            uri("src/a.rs", "load"),
            uri("src/b.rs", "save"),
            EdgeKind::Calls,
        );
        let edge_bytes = encode_edge(&edge).unwrap();
        assert_eq!(decode_edge(&edge_bytes).unwrap(), edge);
    }

    #[test]
    fn test_legacy_uncompressed_record_still_decodes() {
        let node = CodeEntityNode::try_new(
            uri("src/a.rs", "load"),
            "load",
            NodeKind::Function,
            "src/a.rs",
            "rust",
            SourceSpan::zero(),
        )
        .unwrap();
        let raw = encode_record(&node).unwrap();
        assert!(!raw.starts_with(COMPRESSED_PREFIX));
        assert_eq!(decode_node(&raw).unwrap(), node);
    }

    #[test]
    fn test_corrupt_or_truncated_compressed_record_is_rejected() {
        let repeating = "abcdefghij".repeat(128);
        let node = CodeEntityNode::try_new(
            uri("src/a.rs", "load"),
            "load",
            NodeKind::Function,
            "src/a.rs",
            "rust",
            SourceSpan::zero(),
        )
        .unwrap()
        .with_docstring(repeating);
        let encoded = encode_node(&node).unwrap();
        assert!(encoded.starts_with(COMPRESSED_PREFIX));

        for cut in [0usize, 4, 7, 9, encoded.len() / 2, encoded.len() - 1] {
            assert!(
                decode_node(&encoded[..cut]).is_err(),
                "truncation at {cut} must fail"
            );
        }

        let mut bad_header = encoded.clone();
        bad_header[0] = b'X';
        assert!(decode_node(&bad_header).is_err());

        let mut bad_offset = encoded.clone();
        if bad_offset.len() > 10 {
            // Corrupt the first control byte to force an out-of-range match offset.
            let control_at = 8;
            bad_offset[control_at] = 0x80;
            bad_offset[control_at + 1] = 0;
            bad_offset[control_at + 2] = 0;
            assert!(decode_node(&bad_offset).is_err());
        }

        let mut oversized = encoded.clone();
        oversized[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            decode_node(&oversized),
            Err(CodecError::TooLarge { .. })
        ));
    }
}
