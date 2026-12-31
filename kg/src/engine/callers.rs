//! Snapshot-bound, opt-in caller navigation. No worktree reads.

use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};

use super::{Engine, file_hash_key, invalidator};
use crate::query::QueryError;

pub(super) const REVISION: &str = "graph_revision";

fn invalid(field: &str, reason: &str) -> QueryError {
    QueryError::InvalidOption {
        field: field.into(),
        reason: reason.into(),
    }
}

impl Engine {
    /// List named callers, collapse proven tests to locations, or expand only
    /// selected `file:line` entries from a previous location response.
    pub fn query_callers(
        &self,
        symbol: &str,
        max_nodes: usize,
        locations: bool,
        snapshot: Option<&str>,
        expand: &[String],
    ) -> Result<String, QueryError> {
        Ok(self
            .query()
            .caller_view(symbol, max_nodes, locations, snapshot, expand)?
            .render())
    }
}

/// Selected declarations, with any location-only group bound to its snapshot.
pub struct CallerView {
    report: crate::BlastRadiusReport,
    token: String,
    tests: HashSet<String>,
}

impl CallerView {
    /// Preserve location-only tests without exposing their names or URIs.
    pub fn render_json(&self) -> String {
        let mut named = Vec::new();
        let mut locations = Vec::new();
        for caller in &self.report.direct_callers {
            if self.tests.contains(&caller.uri) {
                locations.push(serde_json::json!({
                    "file_path": caller.file_path, "start_line": caller.start_line
                }));
            } else {
                named.push(caller);
            }
        }
        crate::query::json_envelope(
            "callers",
            serde_json::json!({
                "root": self.report.root,
                "direct_callers": named,
                "test_locations": locations,
                "snapshot": (!self.token.is_empty()).then_some(&self.token),
                "truncated": self.report.truncated,
            }),
            false,
        )
    }

    pub fn render(&self) -> String {
        self.report.render_test_locations(&self.token, &self.tests)
    }
}

impl crate::QueryEngine<'_> {
    pub fn caller_view(
        &self,
        symbol: &str,
        max_nodes: usize,
        locations: bool,
        snapshot: Option<&str>,
        expand: &[String],
    ) -> Result<CallerView, QueryError> {
        if snapshot.is_none() != expand.is_empty() {
            return Err(invalid("expand", "supply --snapshot and --expand together"));
        }
        let mut report = self.direct_callers(symbol, max_nodes)?;
        let named = |report| CallerView {
            report,
            token: String::new(),
            tests: HashSet::new(),
        };
        if !locations && snapshot.is_none() {
            return Ok(named(report));
        }

        let meta = |key: &str| {
            self.repository
                .map(|(_, store)| {
                    store
                        .get_meta(key)
                        .map_err(|e| QueryError::Storage(e.to_string()))
                })
                .transpose()
                .map(Option::flatten)
        };
        let mut hidden = HashMap::new();
        let mut digest = Sha256::new();
        // With a capped list we cannot rule out another caller on the same
        // line beyond the cap. Fall back to names and the truncation marker.
        if !report.truncated
            && let Some(revision) = meta(REVISION)?
        {
            digest.update(revision);
            digest.update(report.root.uri.as_bytes());
            for group in report
                .direct_callers
                .chunk_by(|a, b| a.file_path == b.file_path)
            {
                let file = &group[0].file_path;
                // Never require a caller to reverse text escaping to expand
                // a printed location. Keep such unusual paths named.
                if file.contains('\\') || file.chars().any(char::is_control) {
                    continue;
                }
                let Some(data) = meta(&invalidator::tests_key(file))? else {
                    continue;
                };
                let (hash, tests): (String, HashSet<String>) =
                    serde_json::from_str(&data).map_err(|e| QueryError::Storage(e.to_string()))?;
                if meta(&file_hash_key(file))?.as_ref() != Some(&hash) {
                    continue;
                }
                for line in group.chunk_by(|a, b| a.start_line == b.start_line) {
                    if let [caller] = line
                        && tests.contains(&caller.uri)
                    {
                        let location = format!("{file}:{}", caller.start_line);
                        digest.update([0]);
                        digest.update(caller.uri.as_bytes());
                        digest.update(caller.start_line.to_be_bytes());
                        hidden.insert(location, caller.uri.clone());
                    }
                }
            }
        }
        // Fixed-width decimal makes the cost of a fresh 96-bit reference
        // repeatable (ten numeric groups in o200k_base).
        let mut prefix = [0; 16];
        prefix[4..].copy_from_slice(&digest.finalize()[..12]);
        let token = format!("{:030}", u128::from_be_bytes(prefix));
        if let Some(expected) = snapshot {
            if hidden.is_empty() || expected != token {
                return Err(invalid(
                    "snapshot",
                    "stale or mismatched caller snapshot; rerun --tests locations",
                ));
            }
            let selected = expand
                .iter()
                .map(|location| {
                    hidden.get(location).ok_or_else(|| {
                        invalid("expand", "expected a listed test location (file:line)")
                    })
                })
                .collect::<Result<HashSet<_>, _>>()?;
            report
                .direct_callers
                .retain(|caller| selected.contains(&caller.uri));
            return Ok(named(report));
        }
        if hidden.is_empty() {
            return Ok(named(report));
        }
        Ok(CallerView {
            report,
            token,
            tests: hidden.into_values().collect(),
        })
    }
}
