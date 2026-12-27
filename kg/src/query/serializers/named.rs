//! Navigation views: keep qualified names and declaration lines, without
//! repeating symbol IDs, file paths or analysis metadata.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use super::{RenderOptions, escape_text, truncate_bytes};
use crate::model::EdgeKind;
use crate::query::{
    BlastRadiusReport, CallchainReport, SubgraphResult, SymbolRef, TraversalDirection,
};

fn finish(mut text: String, truncated: bool) -> String {
    if truncated {
        text.push_str("[truncated]\n");
    }
    truncate_bytes(text, RenderOptions::default().max_bytes)
}

fn names<'a>(out: &mut String, symbols: impl IntoIterator<Item = &'a SymbolRef>) {
    for (index, symbol) in symbols.into_iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{} {}",
            symbol.start_line,
            escape_text(&symbol.qualified_name)
        );
    }
    out.push('\n');
}

impl BlastRadiusReport {
    /// Group one-hop callers by file. Use with `QueryEngine::direct_callers`.
    pub fn render_callers(&self) -> String {
        self.render_test_locations("", &HashSet::new())
    }

    pub(crate) fn render_test_locations(&self, snapshot: &str, tests: &HashSet<String>) -> String {
        let mut out = String::new();
        let groups = || {
            self.direct_callers
                .chunk_by(|a, b| a.file_path == b.file_path)
        };
        for group in groups() {
            let mut named = group.iter().filter(|s| !tests.contains(&s.uri)).peekable();
            if named.peek().is_some() {
                let _ = write!(out, "{}:", escape_text(&group[0].file_path));
                names(&mut out, named);
            }
        }
        if !tests.is_empty() {
            let _ = writeln!(out, "tests (locations only) --snapshot {snapshot}");
            for group in groups() {
                let mut lines = group
                    .iter()
                    .filter(|s| tests.contains(&s.uri))
                    .map(|s| s.start_line);
                if let Some(first) = lines.next() {
                    let _ = write!(out, "{}:{first}", escape_text(&group[0].file_path));
                    for line in lines {
                        let _ = write!(out, ",{line}");
                    }
                    out.push('\n');
                }
            }
        }
        if out.is_empty() && !self.truncated {
            out.push_str("no callers\n");
        }
        finish(out, self.truncated)
    }

    /// One merged list per file, keeping direct and indirect membership distinct.
    pub fn render_named(&self, risk: bool) -> String {
        let mut files = BTreeMap::<&str, [Vec<&SymbolRef>; 2]>::new();
        for (i, symbols) in [&self.direct_callers, &self.transitive_dependents]
            .into_iter()
            .enumerate()
        {
            for symbol in symbols {
                files.entry(&symbol.file_path).or_default()[i].push(symbol);
            }
        }
        let mut out = String::new();
        if files.is_empty() && !self.truncated {
            out.push_str("no dependents\n");
        }
        for (file, levels) in files {
            let _ = writeln!(out, "{}", escape_text(file));
            for (label, group) in ["direct:", "indirect:"].into_iter().zip(levels) {
                if !group.is_empty() {
                    out.push_str(label);
                    names(&mut out, group);
                }
            }
        }
        if risk {
            let _ = writeln!(
                out,
                "risk: {} ({})",
                self.risk,
                escape_text(&self.risk_reasons.join("; "))
            );
        }
        finish(out, self.truncated)
    }
}

type Aliases<'a> = BTreeMap<&'a str, String>;

fn file<'a>(symbol: &'a SymbolRef, aliases: &'a Aliases<'_>) -> &'a str {
    aliases
        .get(symbol.file_path.as_str())
        .map_or(&symbol.file_path, String::as_str)
}

fn location(symbol: &SymbolRef, file: Option<&str>) -> String {
    let mut label = format!(
        "{}:{}",
        escape_text(&symbol.qualified_name),
        symbol.start_line
    );
    if let Some(file) = file {
        label = format!("{}:{label}", escape_text(file));
    }
    label
}

fn path(
    out: &mut String,
    nodes: &[&SymbolRef],
    kinds: impl Iterator<Item = EdgeKind>,
    aliases: &Aliases<'_>,
) {
    let shared = nodes
        .iter()
        .all(|node| node.file_path == nodes[0].file_path);
    if shared {
        let _ = write!(out, "{}: ", escape_text(file(nodes[0], aliases)));
    }
    out.push_str(&location(
        nodes[0],
        (!shared).then(|| file(nodes[0], aliases)),
    ));
    for (kind, next) in kinds.zip(&nodes[1..]) {
        if kind == EdgeKind::Calls {
            out.push_str(" -> ");
        } else {
            let _ = write!(out, " -{}-> ", kind.as_str());
        }
        out.push_str(&location(next, (!shared).then(|| file(next, aliases))));
    }
    out.push('\n');
}

impl CallchainReport {
    pub fn render_named(&self) -> String {
        let mut out = String::new();
        for (index, chain) in self.paths.iter().enumerate() {
            if self.paths.len() > 1 {
                let _ = write!(out, "path {}: ", index + 1);
            }
            path(
                &mut out,
                &chain.symbols.iter().collect::<Vec<_>>(),
                chain.edges.iter().map(|e| e.kind),
                &BTreeMap::new(),
            );
        }
        finish(out, self.truncated)
    }
}

impl SubgraphResult {
    /// Only collapse a complete, single-root outgoing call path. Follow
    /// directed edges, never the report's file/line display order.
    fn linear_calls<'a>(
        &'a self,
        by_uri: &HashMap<&str, &'a SymbolRef>,
    ) -> Option<Vec<&'a SymbolRef>> {
        if self.truncated
            || self.direction != TraversalDirection::Outgoing
            || self.roots.len() != 1
            || self.edges.len() + 1 != self.nodes.len()
        {
            return None;
        }
        let mut next = HashMap::new();
        for edge in &self.edges {
            if edge.kind != EdgeKind::Calls
                || next.insert(&edge.source_uri, &edge.target_uri).is_some()
            {
                return None;
            }
        }
        let mut node = &self.root;
        let mut seen = HashSet::new();
        let mut ordered = Vec::new();
        loop {
            if !seen.insert(&node.uri) {
                return None;
            }
            ordered.push(node);
            let Some(target) = next.get(&node.uri) else {
                break;
            };
            node = by_uri[target.as_str()];
        }
        (ordered.len() == self.nodes.len()).then_some(ordered)
    }

    pub fn render_named(&self) -> String {
        let by_uri: HashMap<_, _> = self.nodes.iter().map(|n| (n.uri.as_str(), n)).collect();
        let mut out = String::new();
        if let Some(nodes) = self.linear_calls(&by_uri) {
            path(
                &mut out,
                &nodes,
                std::iter::repeat(EdgeKind::Calls),
                &BTreeMap::new(),
            );
        } else {
            let mut uses = BTreeMap::<&str, usize>::new();
            for edge in &self.edges {
                let from = &by_uri[edge.source_uri.as_str()].file_path;
                let to = &by_uri[edge.target_uri.as_str()].file_path;
                *uses.entry(from).or_default() += 1;
                if to != from {
                    *uses.entry(to).or_default() += 1;
                }
            }
            // Conservative estimate: charge for a legend and a two-token ID
            // at every use. Never abbreviate short or infrequent paths.
            let mut aliases = BTreeMap::new();
            for (file, count) in uses {
                let parts = file.split(['/', '.', '_']).count();
                if count >= 4 && parts * count > parts + 5 + 2 * count {
                    let id = format!("@{}", aliases.len());
                    let _ = writeln!(out, "{id}={}", escape_text(file));
                    aliases.insert(file, id);
                }
            }
            for root in &self.roots {
                let _ = writeln!(out, "root: {}", location(root, Some(&root.file_path)));
            }
            for edge in &self.edges {
                let from = by_uri[edge.source_uri.as_str()];
                let to = by_uri[edge.target_uri.as_str()];
                path(&mut out, &[from, to], std::iter::once(edge.kind), &aliases);
            }
        }
        finish(out, self.truncated)
    }
}
