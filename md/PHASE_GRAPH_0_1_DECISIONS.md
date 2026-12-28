# Graph CLI retrieval: Phases 0 and 1

**Measured on 2026-12-23:** the focused commands saved **1,251 tokens per
seven-question workflow** relative to the previous graph CLI (2,525 → 1,274,
**49.5% fewer**). Against unfiltered source inspection, savings rose from
43.1% to **71.3%**. All seven answers matched on the warm-up and all 11 timed
passes. [Full commands, outputs and samples](../benchmarks/kg_tokens/results/cli_phase_0_1.json)
are included for audit.

| Question | Raw source | Filtered source | Graph before | Graph after | Saved vs graph before |
|---|---:|---:|---:|---:|---:|
| Language counts and CLI entrypoints | 1,322 | 38 | 879 | 38 | 841 (95.7%) |
| `create_commit` location and signature | 26 | 25 | 435 | 25 | 410 (94.3%) |
| Direct caller locations | 1,686 | 185 | 644 | 644 | 0 |
| Two-hop outgoing neighborhood | 145 | 17 | 122 | 122 | 0 |
| Production call chain | 479 | 14 | 59 | 59 | 0 |
| Single-root impact | 319 | 45 | 154 | 154 | 0 |
| Combined impact | 457 | 53 | 232 | 232 | 0 |
| **Total** | **4,434** | **377** | **2,525** | **1,274** | **1,251 (49.5%)** |

The two changed answers together fell from 1,314 to 63 tokens (**95.2%**).
They match the size of the locally filtered answers. Across the entire suite,
filtered source wins by 897 tokens because the other graph reports include
extra detail. The graph's benefit against that control is fewer discovery
commands (8 vs 24), not better compression. Both graph runs still need two
commands for combined impact.

Each count is complete stdout encoded separately per command with
`tiktoken 0.14.0` / `o200k_base`, including newlines and repeated records.
No follow-up pages or repairs were needed. These are retrieval counts, not
provider-billed agent usage, MCP payloads or a reproduction of the 89.7% slide.
The plan's 1,274-token estimate is now measured; later phases remain projections.

### Time and setup

| Median elapsed | Raw source | Graph before | Graph after |
|---|---:|---:|---:|
| Inventory | 15.83 ms | 255.53 ms | 97.46 ms |
| Symbol | 11.33 ms | 96.89 ms | 96.46 ms |
| Seven questions | 221.04 ms | 942.92 ms | 777.96 ms |

These are paired release-build results on one machine. The narrow inventory
avoids building module and fan-in summaries. The smaller symbol response made
little difference to latency. The graph suite was still about 3.5× slower
than the raw procedure, before setup. The one-time index took 4.00 seconds
and occupied 68.3 MiB (153 files, 5,548 nodes, 14,451 edges).

Both 196-file archives were verified by content hash. The index reported
`snapshot_kind: worktree`, `stale: true`, `head: null` and `last_commit: null`
before and after querying: the fresh archive had no Rusty commit to synchronize
against. There were zero pending paths, failures or excluded blobs. The input
hashes and answer checks establish comparability here; this is not a benchmark
of a commit-synchronized graph.

## Why these two questions?

The old CLI could answer “where does execution start?” and “where is this
function defined?”, but both questions paid for larger reports. The overview
included module rankings, core types and helpers from `main.rs`. The only
available CLI route to the indexed signature was a JSON neighborhood, which
repeated the same definition under `root`, `roots` and `nodes`. Together those
two answers consumed 1,314 of 2,525 graph tokens. No traversal optimization
was needed to remove most of that cost.

## Phase 0: establish a fair comparison

The earlier whole-file estimate and the eight-task slide use different tasks
and denominators. We chose a versioned seven-question CLI workload with three
comparisons:

* **Raw source** charges the full outputs a reader would receive when using
  `rg`, `awk` and `sed` step by step. It includes intermediate hits and the
  reads needed to discover the next function.
* **Filtered source** runs the same search locally and sends only the required
  fields. This models a reader with a purpose-built extraction script. The
  script knows the syntax and layout of this revision; it never consumes graph
  answers. For caller and impact questions it returns declaration locations,
  not names, risk scores or call-site counts.
* **Graph before and after** use real `rusty graph query` processes against the
  same index. Before uses `--format llm` except for the JSON symbol workaround.
  After substitutes only the two focused commands. Neither output is trimmed
  before counting. The standalone `kg` front end is covered by integration
  tests, not included as another benchmark arm.

The [runner and answer contracts](../benchmarks/kg_tokens/README.md#controlled-cli-comparison)
pin Rusty `b4c762980f9e2ea57a313cd9535697e3086dbc7f`. Both archives have the
same directory basename because the repository name affects graph identifiers.
Every question starts from its stated inputs. Both graph answers must match
the independently derived source facts on every pass. Setup, warm-up and
repeated timing samples do not multiply the token bill for a single workflow.

## Phase 1A: focused inventory

```console
$ rusty graph query overview --view inventory
rust:149 python:4
kg/src/main.rs:364 main
src/bin/rty.rs:1 main
src/lib.rs:42 run
src/main.rs:1 main
```

`Engine::inventory` counts files from the indexed manifest, then looks up
top-level `main` symbols. It uses the nearest Cargo manifest to check explicit
`[[bin]]` paths, `autobins`, conventional binaries, package names and `[lib]`
overrides. This excludes ordinary examples, tests and helpers. A conventional
standalone Rust `main.rs` also works without Cargo. For other languages the
current heuristics recognize Go `main` and Python `main` in `__main__.py`;
language counts cover all indexed adapters.

The two Rusty launchers call `rusty::run()`, but the linker did not resolve
that edge on the frozen tree. Instead of guessing by short name, inventory
matches stored call expressions owned by each binary `main` against the
package library's crate name and indexed top-level declarations. This finds
`run` once even when two launchers delegate to it. The query reads stored
facts, not executable bodies, and does not invoke Cargo or build the full
architecture report.

**Tradeoffs.** This is a navigation heuristic, not a build-system simulation.
It can include another direct library call from `main`, and can miss aliases,
indirect calls, feature-dependent targets or macro-generated entrypoints.
Cargo manifests come from the current checkout, so use an index and manifests
from the same tree. Malformed manifests are errors. The original full overview
remains available for broader exploration. Pagination bounds output, not the
cost of collecting entries. Follow `--offset` on the same snapshot; counts are
global, and `--max-modules` does not limit the inventory.

## Phase 1B: direct symbol lookup

```console
$ rusty graph query symbol create_commit
src/commit.rs:191:pub fn create_commit(repo_path: &Path, message: String) -> Result<String>
```

Both CLIs call `QueryEngine::resolve_symbol` and share `SymbolRef::render_lookup`.
Compact and LLM output show one location and the indexed signature. The parser
collapses multiline declarations; use the source for original whitespace or
very long declarations subject to parser limits. A symbol without a signature
falls back to its qualified name. `--field uri`, `--field doc` and `--field span`
select one detail; a missing docstring gives an empty line. `--format json`
provides a versioned envelope with the full symbol or the selected field.

`run_status` is ambiguous on the benchmark revision. Both CLIs listed and
resolved the graph function at `src/codegraph/mod.rs:291` and the TUI method
at `src/tui/app.rs:584` in separate checks. Retry with the quoted
URI, directly or via `--pick`, rather than accepting an arbitrary first match.
That extra exchange would count for an ambiguous question; the measured
`create_commit` question is unique.

## Checks beyond the benchmark

* In a separate extract of the pinned Rusty tree, we set `autobins = false`
  in the root package and declared only `rty` as a binary. Inventory dropped
  `src/main.rs`, retained `src/bin/rty.rs`, its library dispatcher and the
  nested `kg` binary, and kept both file counts. This changed fixture was
  excluded from all measurements.
* `kg/tests/focused_queries.rs` uses a different package, custom binary and
  library paths, `autobins = false`, a nested package, non-entry helpers,
  examples, tests and continuation across compact and JSON pages.
* `tests/codegraph.rs` checks a hyphenated package and a multiline function,
  metadata selection, missing and ambiguous names, qualified lookup, exact
  URI retries, and the original full overview.

```bash
cargo test --locked --test codegraph graph_query
cargo test --locked --manifest-path kg/Cargo.toml --bin kg --test focused_queries
```
