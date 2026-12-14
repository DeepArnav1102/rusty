//! Binary-file detection and safe summaries.
//!
//! A file is treated as binary if it contains a NUL byte. Binary content is
//! never written raw to a terminal; instead a size/hash summary is emitted.

use crate::diff::ir::BinarySummary;
use crate::objects;

/// Detect whether `bytes` look like binary (contains a NUL byte in the first
/// 8 KiB, which is cheap and reliable for the common case).
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|b| *b == 0)
}

/// Build a `BinarySummary` for a file, given optional old/new content.
pub fn summarize(path: &str, old: Option<&[u8]>, new: Option<&[u8]>) -> BinarySummary {
    BinarySummary {
        path: path.to_string(),
        old_size: old.map(|b| b.len()),
        new_size: new.map(|b| b.len()),
        old_hash: old.map(objects::hash_bytes),
        new_hash: new.map(objects::hash_bytes),
    }
}
