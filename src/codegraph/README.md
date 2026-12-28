# `src/codegraph/` — Rusty ↔ Knowledge Graph Integration

This module bridges Rusty's VCS core with the embedded [`kg`](../../kg/README.md) engine behind the default-on `knowledge-graph` Cargo feature. When compiled with `--no-default-features`, hooks compile out and every `rusty graph ...` entry point reports that the feature is unavailable in the build.

## Module Map

| File | Responsibility |
|---|---|
| `mod.rs` | Top-level `rusty graph` subcommand dispatch (`init`, `verify`, `backup`, `recover`, `rebuild`, `status`, `index`, `update`, `remove`, `hook`, `query`, `export`, `mcp`, `bench`). |
| `config.rs` | Loads `kg` settings from `.rusty/config`, environment variables, and CLI overrides (`--no-graph`). |
| `hooks.rs` | Post-VCS lifecycle hooks (`on_init`, `on_commit`, `on_checkout`, `on_merge`, `on_cherry_pick`, `on_rebase`, `on_reset`) wrapped in panic boundaries. |
| `merge.rs` | Semantic merge pre-check (`merge_precheck`) and post-merge synchronization (`on_merge_applied`, `on_merge_abort`). |
| `changes.rs` | Maps VCS tree diffs into incremental `kg::FileChange` batches. |
| `symbols.rs` | Extracts symbols from repository trees/buffers for diff and merge pre-checks (`SymbolParseCache`). |
| `bench.rs` | Isolated `rusty graph bench` synthetic (schema v4) and whole-repository (`--repo`, schema v1) benchmark suite and regression gate. |

## Configuration & Precedence

Settings live under `"kg"` in `.rusty/config`:

```json
{
  "remotes": {},
  "kg": {
    "enabled": true,
    "required": false,
    "store_dir": ".rusty/kg",
    "semantic_check": "warn",
    "semantic_check_threshold": "high",
    "max_impact_depth": 8,
    "max_impact_nodes": 500,
    "ignore_files": [".kgignore", ".rustyignore"]
  }
}
```

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Runtime opt-out without recompiling. |
| `required` | `false` | Turn graph failures into hard VCS errors (recommended for strict CI). |
| `store_dir` | `.rusty/kg` | Repository-relative graph store directory. |
| `semantic_check` | `warn` | Merge pre-check policy: `off`, `warn`, or `strict`. |
| `semantic_check_threshold` | `high` | Minimum risk that blocks a strict merge: `low`, `medium`, `high`, `critical`. |
| `max_impact_depth` | `8` | Default blast-radius traversal depth. |
| `max_impact_nodes` | `500` | Default blast-radius node cap. |
| `ignore_files` | `[".kgignore", ".rustyignore"]` | Ignore filenames applied during full discovery. |

**Precedence:** CLI flag (`-g` / `--no-graph`) → environment variables → `.rusty/config` → defaults.

Environment variables:

```text
RUSTY_KG=true|false
RUSTY_KG_REQUIRED=true|false
RUSTY_KG_STORE_DIR=.rusty/kg
```

Invalid configuration values emit a warning and fall back to defaults rather than aborting VCS commands.

## Lifecycle Hooks & Panic Boundary

The graph is **derived state** under `.rusty/kg/` and never drives VCS history decisions:

| Trigger | Graph action |
|---|---|
| `rusty init` | Creates `.rusty/kg/manifest.json` and `graph.redb`. |
| `rusty commit` | Applies the committed path set and records the commit hash. |
| `rusty checkout` | Re-synchronizes the graph to the restored tree. |
| `rusty merge` | Runs `merge_precheck`, then applies merged path changes. |
| `rusty pull` | Synchronizes after the pull merge completes. |

Every hook runs inside `std::panic::catch_unwind`. With `kg.required = false` (default), graph errors or panics warn on `stderr` and allow the VCS operation to succeed.

## Semantic Merge Pre-Check

Before applying a merge, `merge_precheck` compares definitions touched on each branch against the graph's blast radius:

| Conflict kind | Meaning |
|---|---|
| `same-symbol` | Both branches modified the same symbol. |
| `caller-impact` | A change on one side affects callers of a symbol modified on the other. |
| `shared-file` | Both branches touched the same file. |
| `deleted-symbol` | One branch deleted a symbol still referenced by the other. |

- `--semantic-check off|warn|strict` (`-s`): overrides `kg.semantic_check`.
- `--allow-missing-graph` (`-m`): downgrades a missing/unusable store to an advisory even in `strict` mode.
- The pre-check reads committed trees only, never mutating the working tree or repository history.

## CLI Reference (`rusty graph`)

| Subcommand | Description |
|---|---|
| `rusty graph init` | Create `.rusty/kg` without touching VCS metadata. |
| `rusty graph verify` | Validate graph records, indexes, and committed coverage. |
| `rusty graph backup` | Save an independent verified graph backup. |
| `rusty graph recover` | Restore a verified backup or previous store generation. |
| `rusty graph rebuild` | Rebuild the graph from committed `HEAD` (even if the old store cannot be opened). |
| `rusty graph status [-s\|--stats] [-j\|--json]` | Show store health and optional node/edge/file counts. |
| `rusty graph index [-i\|--no-ignore]` | Rebuild the graph from the working tree. |
| `rusty graph update [-f\|--force] <files...>` | Incrementally update specific files (`--force` bypasses content-hash gating). |
| `rusty graph remove <files...>` | Remove files and their symbols from the graph. |
| `rusty graph hook [-c H] [-f F]... [-s\|--stdin]` | Apply an incremental hook update or synchronize to `HEAD`. |
| `rusty graph query <subcommand>` | Run read-only queries (`symbol`, `callers`, `neighborhood`, `impact`, `overview`, `callchain`). See [`kg/README.md`](../../kg/README.md). |
| `rusty graph export [-f F] [-e E] [-n N] [-E M]` | Export as `json`, `dot`, `mermaid`, `markdown`, or `compact`. |
| `rusty graph mcp [-f F] [-n N]` | Serve read-only MCP over stdio. See [`kg/src/mcp/README.md`](../../kg/src/mcp/README.md). |
| `rusty graph bench [...]` | Run isolated synthetic or whole-repository benchmarks. |

Set `RUSTY_GRAPH_TIMINGS=1` to print microsecond stage breakdowns (`graph_timings_us` JSON) to `stderr` for query profiling.

## `rusty graph bench` Harness

- **Synthetic mode (default, schema v4):** builds a deterministic temporary repository (`--files`, `--functions`, `--chunk-size`, `--iterations`, `--warmup`) and measures:
  - **F8** fixed hook workload (1/10/100 files, `hook_graph_stable`)
  - **F5** lazy read-only store-backed queries vs. eager open (`query_store_equivalence`)
  - **F2** streaming export (`export_to_writer`) vs. materialized export (`export_bytes_equal`)
  - **F1** persistent file indices (`nodes_for_file`, `edges_touching_file`) vs. full scans
  - **F3** chunked vs. single-batch rebuild (`f3_graph_equal`)
  - **F4** multi-chunk catch-up across deletes/adds/renames (`f4_graph_equal`, `f4_manifest_equal`)
  - **F6** `KGZ1` encoding compression ratio (`GraphStore::encoding_stats()`)
  - **F7** cross-commit `SymbolParseCache` hit/miss speedups
  - **Merge pre-check** latency (`merge_precheck_ms`)
  - **Isolated peak RSS** per workload via fresh subprocesses (`isolated_peak_rss`)
  - **Combined latency + token usage** (`token_queries`) across `overview`, `neighborhood`, `impact`, and `callchain` in `compact`, `llm`, `json`, and `markdown`.
  - Supports regression gating with `--save-baseline PATH`, `--baseline PATH`, `--max-regression-pct PCT` (default `5%`), and `--waive METRIC=REASON`.
- **Whole-repository mode (`--repo PATH`, schema v1):** indexes an existing repository read-only into an isolated temp store, selects deterministic `overview`, `neighborhood`, `impact`, and `callchain` targets, and reports warm/cold latencies, byte/token estimates (`bytes.div_ceil(4)`), and oracle raw-source baselines. Does not support `--baseline`/`--save-baseline`.
