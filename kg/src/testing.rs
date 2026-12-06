//! Deterministic synthetic fixtures for benchmarks, stress tests, and fuzzing.
//!
//! The generator is public so integration tests and `benches/` can share one
//! implementation. It is hidden from the rendered documentation because it is
//! not part of the production API.
//!
//! Every fixture is produced from an explicit seed and a deterministic
//! xorshift64 stream, so two runs with the same [`SyntheticConfig`] write
//! byte-identical repositories. This makes benchmark results comparable across
//! machines and lets stress tests assert exact node/edge counts.

use std::fs;
use std::io;
use std::path::Path;

use crate::graph::MemoryGraph;
use crate::model::{CodeEdge, CodeEntityNode, EdgeKind, NodeKind, SourceSpan, SymbolUri};

/// Languages the synthetic generator can emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntheticLanguage {
    Rust,
    Python,
    TypeScript,
    Go,
}

impl SyntheticLanguage {
    /// File extension used by the language adapter.
    pub fn extension(self) -> &'static str {
        match self {
            SyntheticLanguage::Rust => "rs",
            SyntheticLanguage::Python => "py",
            SyntheticLanguage::TypeScript => "ts",
            SyntheticLanguage::Go => "go",
        }
    }

    /// Language name stored on generated graph nodes.
    pub fn language(self) -> &'static str {
        match self {
            SyntheticLanguage::Rust => "rust",
            SyntheticLanguage::Python => "python",
            SyntheticLanguage::TypeScript => "typescript",
            SyntheticLanguage::Go => "go",
        }
    }

    /// Stable directory component used by generated file paths.
    pub fn directory(self) -> &'static str {
        match self {
            SyntheticLanguage::Rust => "rust",
            SyntheticLanguage::Python => "python",
            SyntheticLanguage::TypeScript => "typescript",
            SyntheticLanguage::Go => "go",
        }
    }
}

/// Knobs for the deterministic repository generator.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntheticConfig {
    /// Number of source files to write.
    pub files: usize,
    /// Functions defined in every file.
    pub functions_per_file: usize,
    /// Probability that a generated function emits a call statement.
    pub call_density: f64,
    /// Seed for the deterministic random stream.
    pub seed: u64,
    /// Languages cycled across generated files.
    pub languages: Vec<SyntheticLanguage>,
}

impl Default for SyntheticConfig {
    fn default() -> Self {
        Self {
            files: 100,
            functions_per_file: 10,
            call_density: 0.5,
            seed: 0x4b47_2d50_4838,
            languages: vec![
                SyntheticLanguage::Rust,
                SyntheticLanguage::Python,
                SyntheticLanguage::TypeScript,
                SyntheticLanguage::Go,
            ],
        }
    }
}

impl SyntheticConfig {
    /// A Rust-only fixture with an exact file count.
    pub fn rust(files: usize, functions_per_file: usize) -> Self {
        Self {
            files,
            functions_per_file,
            languages: vec![SyntheticLanguage::Rust],
            ..Self::default()
        }
    }

    /// Total functions the configuration will define.
    pub fn function_count(&self) -> usize {
        self.files.saturating_mul(self.functions_per_file)
    }
}

/// What a generated fixture contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyntheticSummary {
    pub files: usize,
    pub functions: usize,
    pub calls: usize,
    pub lines: usize,
}

/// Write a deterministic synthetic repository under `root`.
///
/// Existing files are overwritten. The returned summary counts what was
/// written, not what a parser may subsequently extract.
pub fn write_repository(root: &Path, config: &SyntheticConfig) -> io::Result<SyntheticSummary> {
    if config.functions_per_file == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "functions_per_file must be greater than zero",
        ));
    }
    if config.languages.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "at least one language is required",
        ));
    }

    let mut rng = Rng::new(config.seed);
    let total_functions = config.function_count();
    let mut summary = SyntheticSummary {
        files: config.files,
        functions: total_functions,
        ..SyntheticSummary::default()
    };

    for file_index in 0..config.files {
        let language = config.languages[file_index % config.languages.len()];
        let path = root
            .join("src")
            .join(language.directory())
            .join(format!("mod_{file_index}.{}", language.extension()));

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let (source, calls) = render_file(
            language,
            file_index,
            config.functions_per_file,
            total_functions,
            config.call_density,
            &mut rng,
        );
        summary.calls += calls;
        summary.lines += source.lines().count();
        fs::write(path, source)?;
    }

    Ok(summary)
}

fn render_file(
    language: SyntheticLanguage,
    file_index: usize,
    functions_per_file: usize,
    total_functions: usize,
    call_density: f64,
    rng: &mut Rng,
) -> (String, usize) {
    let mut source = String::new();
    let mut calls = 0usize;

    if language == SyntheticLanguage::Go {
        source.push_str("package main\n\n");
    }

    for function_index in 0..functions_per_file {
        let name = function_name(file_index, function_index);
        let mut body = String::new();

        if total_functions > 1 && rng.chance(call_density) {
            let target = loop {
                let candidate = rng.below(total_functions);
                if candidate != file_index * functions_per_file + function_index {
                    break candidate;
                }
            };
            let target_name =
                function_name(target / functions_per_file, target % functions_per_file);
            calls += 1;
            body.push_str(&call_statement(language, &target_name));
        }

        source.push_str(&function_source(language, &name, &body));
    }

    (source, calls)
}

fn function_name(file_index: usize, function_index: usize) -> String {
    format!("fn_{file_index}_{function_index}")
}

fn call_statement(language: SyntheticLanguage, target: &str) -> String {
    match language {
        SyntheticLanguage::Rust => format!("    {target}();\n"),
        SyntheticLanguage::Python => format!("    {target}()\n"),
        SyntheticLanguage::TypeScript => format!("  {target}();\n"),
        SyntheticLanguage::Go => format!("    {target}()\n"),
    }
}

fn function_source(language: SyntheticLanguage, name: &str, body: &str) -> String {
    match language {
        SyntheticLanguage::Rust => format!("pub fn {name}() -> u32 {{\n{body}    0\n}}\n\n"),
        SyntheticLanguage::Python => format!("def {name}():\n{body}    return 0\n\n"),
        SyntheticLanguage::TypeScript => {
            format!("export function {name}(): number {{\n{body}  return 0;\n}}\n\n")
        }
        SyntheticLanguage::Go => format!("func {name}() int {{\n{body}    return 0\n}}\n\n"),
    }
}

/// Build a deterministic in-memory call graph with `config.function_count()`
/// function nodes and two outgoing call edges per node.
///
/// Nodes are named and filed exactly like [`write_repository`], so the same
/// symbol strings work in both fixtures. Edges point forward in a chain plus a
/// fixed stride, which gives the reverse blast-radius benchmark a large,
/// deterministic reachable set.
pub fn synthetic_graph(
    repo: &str,
    config: &SyntheticConfig,
) -> Result<(MemoryGraph, SyntheticSummary), String> {
    if config.functions_per_file == 0 {
        return Err("functions_per_file must be greater than zero".to_string());
    }
    if config.languages.is_empty() {
        return Err("at least one language is required".to_string());
    }

    let total = config.function_count();
    let mut graph = MemoryGraph::new();
    let mut uris = Vec::with_capacity(total);
    let mut summary = SyntheticSummary {
        files: config.files,
        functions: total,
        ..SyntheticSummary::default()
    };

    for index in 0..total {
        let file_index = index / config.functions_per_file;
        let function_index = index % config.functions_per_file;
        let language = config.languages[file_index % config.languages.len()];
        let file_path = format!(
            "src/{}/mod_{file_index}.{}",
            language.directory(),
            language.extension()
        );
        let name = function_name(file_index, function_index);
        let uri = SymbolUri::new(repo, &file_path, None, &name, "fn")
            .map_err(|error| error.to_string())?;
        let line = (function_index as u32).saturating_mul(3).saturating_add(1);
        let node = CodeEntityNode::try_new(
            uri.clone(),
            &name,
            NodeKind::Function,
            &file_path,
            language.language(),
            SourceSpan::new(line, 0, line, 0, 0, 0).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        graph.add_node(node).map_err(|error| error.to_string())?;
        uris.push(uri);
    }

    if total > 1 {
        let stride = 17.min(total - 1).max(1);
        for index in 0..total {
            for offset in [1usize, stride] {
                let target = (index + offset) % total;
                if target == index {
                    continue;
                }
                graph
                    .add_edge(CodeEdge::new(
                        uris[index].clone(),
                        uris[target].clone(),
                        EdgeKind::Calls,
                    ))
                    .map_err(|error| error.to_string())?;
                summary.calls += 1;
            }
        }
    }

    Ok((graph, summary))
}

/// Small deterministic xorshift64* stream.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut value = self.0;
        value ^= value >> 12;
        value ^= value << 25;
        value ^= value >> 27;
        self.0 = value;
        value.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            0
        } else {
            (self.next_u64() % upper as u64) as usize
        }
    }

    fn chance(&mut self, probability: f64) -> bool {
        let clamped = probability.clamp(0.0, 1.0);
        (self.next_u64() as f64 / u64::MAX as f64) < clamped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_repository_generation_is_deterministic() {
        let first = tempdir().unwrap();
        let second = tempdir().unwrap();
        let config = SyntheticConfig {
            files: 6,
            functions_per_file: 4,
            ..SyntheticConfig::default()
        };

        let first_summary = write_repository(first.path(), &config).unwrap();
        let second_summary = write_repository(second.path(), &config).unwrap();
        assert_eq!(first_summary, second_summary);
        assert_eq!(first_summary.files, 6);
        assert_eq!(first_summary.functions, 24);

        for file_index in 0..config.files {
            let language = config.languages[file_index % config.languages.len()];
            let relative = format!(
                "src/{}/mod_{file_index}.{}",
                language.directory(),
                language.extension()
            );
            assert_eq!(
                fs::read_to_string(first.path().join(&relative)).unwrap(),
                fs::read_to_string(second.path().join(&relative)).unwrap()
            );
        }
    }

    #[test]
    fn test_synthetic_graph_is_deterministic_and_valid() {
        let config = SyntheticConfig::rust(20, 10);
        let (first, first_summary) = synthetic_graph("repo", &config).unwrap();
        let (second, second_summary) = synthetic_graph("repo", &config).unwrap();

        assert_eq!(first_summary, second_summary);
        assert_eq!(first.node_count(), 200);
        assert_eq!(first.edge_count(), second.edge_count());
        first.validate_integrity().unwrap();
    }

    #[test]
    fn test_invalid_config_is_rejected() {
        let directory = tempdir().unwrap();
        let config = SyntheticConfig {
            functions_per_file: 0,
            ..SyntheticConfig::default()
        };
        assert!(write_repository(directory.path(), &config).is_err());
        assert!(synthetic_graph("repo", &config).is_err());
    }
}
