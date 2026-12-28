# kg — code knowledge graph engine

`kg` is an embedded, zero-daemon code intelligence engine. It parses Rust,
Python, TypeScript, and Go repositories into a deterministic knowledge graph and
answers structural questions without a language server, database daemon, or
network listener.

- **One binary.** Index, update, query, export, and serve MCP from `kg`.
- **Incremental.** A content-hash gate makes unchanged files a no-op.
- **Atomic.** Every file update is one `redb` transaction.
- **Read-only queries.** Query and MCP paths never mutate the graph.
- **Bounded.** Every traversal has depth, node, and output caps.

## Install

### From source

Rust 1.88 or newer, Cargo and a C compiler are required. From the Rusty
repository root (the directory containing `kg/`):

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

MCP supports the same opt-in navigation views: `view: "inventory"` for
overview, `view: "brief"` or `field` for symbols, and `view: "named"` for
callers, neighborhoods, call chains and impact. `tests: "locations"` enables
snapshot-bound caller expansion, and `additional` supplies extra impact roots.
Use `if_state` only with a retained response. See the
[argument examples](../README.md#concise-mcp-views) and
[measured tradeoffs](../md/PHASE_GRAPH_5_DECISIONS.md).

`query overview --view inventory` reports indexed files per language and likely
executable entrypoints. It reads live Cargo manifests and indexed call records
to distinguish Rust binaries and their library dispatchers from helpers.
Use `--max-entries 1..200` (default 50) and follow `--offset` or JSON `next_offset`
for further pages. The full overview remains the default.

`query symbol NAME` prints one `file:line:signature` record. Choose `--field uri`,
`--field span` or `--field doc` for a single detail. On ambiguity, use a qualified
name or retry with `--pick '<URI>'` from the error. Both focused queries support
`--format compact` (default), `llm` and `json`. JSON without a field includes the
complete symbol. These commands also work under `rusty graph query`.

`query callers NAME` lists one-hop `CALLS` sources, grouped by file with
declaration lines and qualified names. For `neighborhood`, `callchain` and
`impact`, use `--view named` instead of `--format` for concise text. Branches
and cycles retain individual directed edges. Multiple shortest paths are
numbered. `[truncated]` indicates a partial result.

For test navigation, use `kg query callers NAME --tests locations`. Rust
`#[test]` functions and helpers in `#[cfg(test)]` scopes can be shown as
`file:line,line,…`. Other callers retain their names. Copy the snapshot from
the heading into `kg query callers NAME --snapshot "$SNAPSHOT" --expand FILE:LINE`.
Repeat `--expand` for more than one declaration. Refresh the list after an
index update. Run `kg index` once on older stores to collect this evidence.
Use the default `--tests named` when every name matters. See the
[Phase 4 decision record](../md/PHASE_GRAPH_4_DECISIONS.md).

`query impact NAME [NAME ...]` accepts unique names, qualified names or URIs.
It merges dependents across roots, preferring direct membership. All roots
share `--max-nodes`; `--pick` and `--all` apply only to a single input. Add
`--risk` to the named view for risk and reasons. The full multi-root JSON
`report.attribution` maps dependent URIs to zero-based root indices and
shortest hop counts. Library equivalents are `QueryEngine::direct_callers`
and `QueryEngine::blast_radius_many`.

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
| `kg query …` | Neighborhood, impact, overview, callchain |
| `kg export` | JSON, DOT, Mermaid, Markdown, or compact |
| `kg mcp` | Read-only MCP server on stdio |

Add `--verbose` (or `RUST_LOG=debug`) for tracing on stderr.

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
live in `fuzz/`; see `fuzz/README.md`.

## License

MIT OR Apache-2.0.
