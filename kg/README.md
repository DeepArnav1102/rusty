# kg — code knowledge graph engine

`kg` is an embedded, zero-daemon code intelligence engine. It parses **Rust**,
**Python**, **TypeScript/TSX**, and **Go** repositories with Tree-sitter into a
deterministic knowledge graph stored in `redb`, answering structural questions
without a language server, database daemon, or network listener.

- **One binary or embedded library.** Index, update, query, export, and serve MCP from `kg` or via `rusty graph`.
- **Incremental.** Content-hash gating makes unchanged files a no-op.
- **Atomic.** Every file update is a single `redb` transaction.
- **Read-only queries.** Query and MCP paths never mutate the graph.
- **Bounded.** Every traversal enforces depth, node, read-budget, and output caps.

## Install

### From source

Rust 1.88 or newer, Cargo, and a C compiler are required (for Tree-sitter grammars).
From the Rusty repository root (the directory containing `kg/`):

```bash
cargo install --path kg --locked
kg --help
```

The binary is installed as `kg` (usually `~/.cargo/bin/kg`).

## Quick start

Run in a new directory. This example indexes a small Rust call chain.

```bash
mkdir kg-demo && cd kg-demo
cat > main.rs <<'EOF'
fn save() {}
fn load() { save(); }
fn main() { load(); }
EOF

kg init
kg index
kg status --stats

kg query overview
kg query overview --view inventory
kg query symbol save
kg query symbol save --field uri
kg query symbol save --format json
kg query callers save
kg query neighborhood save --depth 2
kg query neighborhood main --direction callees --edges calls --view named
kg query impact save --depth 8
kg query impact save load --view named --risk
kg query impact save load --format json
kg query callchain --from main --to save
kg query callchain --from main --to save --view named

kg export --format json > graph.json
```

Use `kg mcp` to serve newline-delimited JSON-RPC on stdio.
The default store is `.kg/` inside the repository. Use `--store-dir` to place it
elsewhere (for example `.rusty/kg`).

## Graph Schema

Source code is modeled as typed nodes and directed edges addressed by deterministic `sym://` URIs:

- **Node kinds (`model/node.rs`):**
  - *Structural:* `Repository`, `Directory`, `File`, `Module`
  - *Types:* `Class`, `Struct`, `Enum`, `EnumVariant`, `Interface`, `Trait`, `TypeAlias`
  - *Executable:* `Function`, `Method`, `Constructor`, `Closure`, `Macro`
  - *Variables & attributes:* `Field`, `Property`, `GlobalVariable`, `Constant`
- **Edge kinds (`model/edge.rs`):**
  - *Structural:* `CONTAINS`, `MEMBER_OF`
  - *Invocation:* `CALLS`, `INSTANTIATES`
  - *Data access:* `READS`, `WRITES`
  - *Type relations:* `IMPLEMENTS`, `EXTENDS`, `RETURNS_TYPE`, `ACCEPTS_TYPE`, `TYPED_AS`
  - *Dependencies & history:* `IMPORTS`, `RE_EXPORTS`, `DEPENDS_ON`, `CO_CHANGED_WITH`

Queries accept a full `sym://` URI, a qualified name (`Linker::link`), or a unique short name (`link`). Ambiguities fail explicitly with candidates so callers can disambiguate with `--pick '<URI>'` or `--all`.

## Querying & Exporting

All query commands are read-only. Most support `--format compact|llm|json|mermaid|dot|markdown` (and `neighborhood`, `impact`, and `callchain` also offer `--view named` for concise path/location output; `[truncated]` denotes a capped result).

- **`query overview`**: Summarizes languages, modules, core types, and entrypoints (default Markdown; module cap 20, hard cap 200). `--view inventory` returns indexed file counts and Cargo/executable entrypoints with `--max-entries` (1–200) and `--offset` pagination.
- **`query symbol NAME`**: Prints `file:line:signature`. Choose `--field uri|span|doc` for a single field or `--format json` for the full record.
- **`query callers NAME`**: Lists one-hop `CALLS` definitions grouped by file. Use `--tests locations` to collapse Rust `#[test]` / `#[cfg(test)]` callers into `file:line,...` with a `--snapshot` token for selective `--expand FILE:LINE` follow-ups.
- **`query neighborhood NAME`**: Explores `--depth` (default `2`, max `5`), `--direction both|callers|callees`, `--edges <kinds>`, `--max-nodes` (default `200`).
- **`query impact NAME [NAME ...]`**: Reverse blast-radius traversal reporting direct/transitive dependents, affected files, and explainable risk (`--risk`, `--include-structural`). Multiple positional symbols run one merged traversal.
- **`query callchain --from A --to B`**: Finds shortest call paths (`--max-depth` default `8`, max `32`; `--max-paths` default `1`, max `5`).
- **`export`**: Exports the graph as `json` (default), `dot`, `mermaid`, `markdown`, or `compact`, optionally filtered by `--edges`, `--max-nodes`, and `--max-edges`.

For MCP tool schemas, protocol eras, client configs, and concise view arguments, see [the MCP server guide](src/mcp/README.md). See also the [Phase 4](../md/PHASE_GRAPH_4_DECISIONS.md) and [Phase 5](../md/PHASE_GRAPH_5_DECISIONS.md) decision records.

## Embedding

`kg` is also a library, so a VCS can maintain the graph in-process instead of
spawning the binary. The `repository` module exposes the same manifest/init/
status logic the CLI uses, and `EngineConfig` accepts a custom store directory
and ignore filenames:

```rust
use std::path::Path;

use kg::{Engine, EngineConfig, InitOutcome, StatusOutcome};

# fn main() -> anyhow::Result<()> {
let directory = tempfile::tempdir()?;
let root = directory.path();
std::fs::write(root.join("demo.rs"), "pub fn save() {}")?;
let store = Path::new(".rusty/kg");

// Create `.rusty/kg/manifest.json` and the store directory.
match kg::init_kg_repository_with_store(root, Some(store))? {
    InitOutcome::Created { kg_dir, .. } => println!("created {}", kg_dir.display()),
    InitOutcome::AlreadyInitialized { kg_dir, .. } => println!("reused {}", kg_dir.display()),
}

// Report whether an existing store is usable.
if let StatusOutcome::Active { manifest, .. } =
    kg::status_kg_repository_with_store(root, Some(store))?
{
    println!("schema {}", manifest.schema_version);
}

// Open the engine and maintain the graph without a child process.
let mut engine = Engine::open_with_config(
    root,
    EngineConfig {
        store_dir: store.to_path_buf(),
        ignore_filenames: vec![".kgignore".into(), ".rustyignore".into()],
        ..EngineConfig::default()
    },
)?;
let report = engine.index_repository()?;
assert_eq!(report.files_indexed, 1);
assert_eq!(engine.query().resolve_symbol("save")?.name, "save");
# Ok(())
# }
```

`status_kg_repository_with_store` distinguishes `NotInitialized` from a usable
`Active` store without creating files, which lets a caller fail a strict check
instead of silently initializing an empty graph. `init_kg_repository_with_store`
is idempotent and rejects symlinked store directories.

## Commands

| Command | Purpose |
|---|---|
| `kg init` | Create the store and manifest |
| `kg index` | Rebuild the graph from every supported file |
| `kg update <file>...` | Incrementally re-index files |
| `kg remove <file>...` | Remove a file's subgraph |
| `kg status --stats` | Show store status and counts |
| `kg hook` | Apply VCS changes from a git/rusty hook |
| `kg query …` | Symbol, callers, neighborhood, impact, overview, callchain |
| `kg export` | JSON, DOT, Mermaid, Markdown, or compact |
| `kg mcp` | Read-only MCP server on stdio — see [`src/mcp/README.md`](src/mcp/README.md) |

Add `--verbose` (or `RUST_LOG=debug`) for tracing on stderr.

## Crate Architecture

| Path | Responsibility |
|---|---|
| `src/model/` | Nodes, edges, spans, and deterministic `SymbolUri` parsing/generation |
| `src/parser/` + `queries/` | Tree-sitter adapters and `.scm` queries for Rust, Python, TypeScript/TSX, and Go |
| `src/resolver/` | Cross-file symbol linking, scope chains, and call-site heuristics |
| `src/graph/` | Bounded in-memory `petgraph` representation (`MemoryGraph`) |
| `src/persistence/` | Versioned `bincode`/`KGZ1` record codecs and size bounds |
| `src/storage/` | `redb` store, file/edge indices, schema v3 migrations, transactions |
| `src/engine/` | Incremental indexer, invalidator, VCS hook runner, advisory locking, inventory |
| `src/query/` | Read-only traversals, streaming export, `compact`/`llm`/`json`/`mermaid`/`dot`/`markdown` serializers |
| [`src/mcp/`](src/mcp/README.md) | Dual-era JSON-RPC 2.0 stdio MCP server and tool handlers |
| [`fuzz/`](fuzz/README.md) | Optional nightly `cargo-fuzz` targets (`codec`, `uri`, `mcp_framing`) |
| `benches/`, `examples/`, `tests/` | Criterion benchmarks, phase examples, crash/property/regression tests |

## Development

Run from `kg/`, using the standalone lockfile:

```bash
cargo test --locked --no-fail-fast
cargo test --locked --bench indexing --bench query
cargo doc --locked --no-deps

cargo bench --locked --bench query -- --quick
cargo bench --locked --bench indexing -- --quick
cargo run --locked --release --example phase8_memory
```

Property tests run with the normal test suite. Optional nightly fuzz targets
live in `fuzz/`; see [`fuzz/README.md`](fuzz/README.md).

## License

MIT OR Apache-2.0. See [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
