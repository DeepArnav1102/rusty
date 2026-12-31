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
| `max_impact_depth` | `8` | Default blast-radius traversal depth (1–32). |
| `max_impact_nodes` | `500` | Default blast-radius node cap (1–5,000). |
| `ignore_files` | `[".kgignore", ".rustyignore"]` | Ignore filenames applied during full discovery. |

**Precedence:** CLI flag (`-g` / `--no-graph`) → environment variables → `.rusty/config` → `~/.rustyconfig` → defaults.

Environment variables:

```text
RUSTY_KG=true|false
RUSTY_KG_REQUIRED=true|false
RUSTY_KG_STORE_DIR=.rusty/kg
```

`rusty config` validates local and global `kg.*` writes before saving. Use a repository-relative store directory such as `.rusty/kg` and supply ignore filenames as a JSON array, e.g. `rusty config kg.ignore_files '[".kgignore",".rustyignore"]'`. Local writes also check for symlinks, file collisions and overlap with indexed paths. Global paths receive repository-specific checks when loaded. Existing settings that fail to deserialize still produce a warning and fall back to defaults.

### Reading status from scripts

`rusty graph status --json` emits one JSON object. Check these booleans in order:

1. `available`: the binary includes graph support.
2. `enabled`: graph support is enabled for this invocation.
3. `active`: the graph store is initialized.
4. `stale`: an active graph is out of sync. Compare `last_commit` with `head` and inspect `pending_paths` and `failures`.

Add `--stats` for a `stats` object containing `total_nodes`, `total_edges`, `total_files`, `total_callables`, `total_types`, `nodes_by_kind` and `edges_by_kind`. These describe the stored snapshot, including when stale. Inactive graphs return `"stats": null` when requested. Without `--stats`, the field is omitted. Status does not initialize a missing store.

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
| `rusty graph verify [--json]` | Validate graph records, indexes, and committed coverage. |
| `rusty graph backup` | Save an independent verified graph backup. |
| `rusty graph recover [--dry-run] [--json]` | Inspect or restore a verified backup or previous store generation. |
| `rusty graph rebuild` | Rebuild the graph from committed `HEAD` (even if the old store cannot be opened). |
| `rusty graph status [-s\|--stats] [-j\|--json]` | Show store health and optional node/edge/file counts. |
| `rusty graph index [--worktree \| --rev REV]` | Replace the active graph from working files or a commit. |
| `rusty graph update [--force] [--dry-run] [--json] <paths...>` | Update files or recursively discover sources in directories. |
| `rusty graph remove [--dry-run] [--json] <paths...>` | Remove indexed paths and their symbols while preserving source files. |
| `rusty graph hook [-c H] [-f F]... [-s\|--stdin]` | Apply an incremental hook update or synchronize to `HEAD`. |
| `rusty graph query <subcommand>` | Run read-only queries (`symbol`, `callers`, `neighborhood`, `impact`, `overview`, `callchain`). See [`kg/README.md`](../../kg/README.md). |
| `rusty graph export [--rev REV] [-o PATH] [-f F] [-e E] [-n N] [-E M]` | Export as `json`, `dot`, `mermaid`, `markdown`, `llm` or `compact`. |
| `rusty graph mcp [-f F] [-n N]` | Serve read-only MCP over stdio. See [`kg/src/mcp/README.md`](../../kg/src/mcp/README.md). |
| `rusty graph bench [...]` | Run isolated synthetic or whole-repository benchmarks. |

Set `RUSTY_GRAPH_TIMINGS=1` to print microsecond stage breakdowns (`graph_timings_us` JSON) to `stderr` for query profiling.

### Change impact and call paths

```bash
rusty graph query impact --staged --format json
rusty graph query impact --commit HEAD --view named --risk
rusty graph query impact --between main feature --depth 3
rusty graph query callchain --from entry --to save --module src --exclude src/generated
```

Choose one comparison mode or provide symbol names. Symbol queries use the
active graph. Comparisons read immutable blobs and each snapshot's ignore
rules, so a stale or missing active graph is safe. For a nonempty content
diff, allow time and temporary space to build two verified graphs.

- `--staged` compares HEAD with the index, excluding unstaged edits. Before
  the first commit the base is empty.
- `--commit REV` compares the first parent with the commit. A root uses an
  empty base. Fetch full history first at a shallow boundary.
- `--between BASE TIP` compares the two trees directly. Reversing the
  arguments reverses additions and removals.

JSON lists `changed_files`, `skipped_files` and symbol URIs in `added`,
`removed` and `modified`. A move appears as a removal and an addition.
`before` traces removed and modified definitions, while `after` traces added
and modified definitions. A side with no roots is `null`. Each side has its
own traversal limits. `incomplete` flags non-UTF-8 sources or truncated
traversals. Ignored and unsupported changes can appear in `skipped_files`.
Too many roots or corrupt source objects cause an error. Comparisons support
compact, llm, markdown, JSON and named views. DOT and Mermaid require symbol
queries.

Callchain filters apply to both endpoints and every hop. Repeat `--module`
to allow multiple repository-relative directories or files without their
extension. Repeat `--exclude` (alias `--exclude-path`) to block files or
subtrees. Exclusions take precedence. The search can find a longer allowed
route when the shortest unrestricted route crosses an excluded file.
The hard limits remain 32 hops and five shortest paths.

### Updating and removing directories

```bash
rusty graph update src tests --dry-run --json
rusty graph update src tests --json
rusty graph remove src/legacy --preview
rusty graph remove src/legacy
```

Paths can be absolute or relative to the current directory. `.` selects
the current directory. Overlapping paths are processed once in sorted order.
Directory updates follow full indexing's language and ignore rules, skip
symlinks and nested repositories, and leave unrelated graph entries alone.
An explicitly named source file bypasses discovery ignores. `--force` reparses
unchanged sources. Missing update paths fail before publication.

Removal selects paths from the graph, including files under directories
already deleted from disk. It never deletes working files. A selector
without an indexed match is reported as `missing`. If nothing changes, the
existing snapshot and its committed coverage are preserved.

`--dry-run` (`-n`, `--preview`) plans changes without creating a store.
`--json` (`-j`) alone applies the plan. `files` lists repository-relative
paths and statuses. `summary` counts `updated`, `removed`, `unchanged` and
`missing`; `total` counts all results, `changed` counts planned changes and
`applied` is zero for previews. Execution also reports per-file node and
link counts. A successful change marks the graph as a worktree snapshot.
Rusty stages edits in a private copy and verifies it before replacing the
active graph. Allow space for another database generation.

### Snapshots and export

```bash
rusty graph index --worktree
rusty graph index --rev HEAD
rusty graph status --json
rusty graph export --rev HEAD~1 --format dot -o previous.dot
```

`graph index` reads the working tree by default. `--no-ignore` applies only
to that mode. `--rev REV` (alias `--commit`) reads committed blobs and ignore
rules from the selected revision, then replaces the active graph after the
new generation passes verification. `graph rebuild` continues to use HEAD.
Neither command changes the checkout or staging area.

For enabled graphs, status reports `freshness`: `uninitialized`, `worktree`,
`synced`, `different_commit`, `incomplete` or `stale`. Compare `last_commit`
with `head` to identify a historical snapshot. The `stale` boolean measures
coverage of committed HEAD, so a worktree graph also reports `stale: true`.

`graph export` reads the active graph. Supplying `--rev` builds and verifies
a temporary graph from the selected commit, even if the active store is
absent. Errors stop the export. Both modes share formats, edge filters and
limits. Output goes to stdout by default. `--output PATH` resolves relative
to the invocation directory and requires an existing parent. Rusty writes a
temporary sibling and publishes it atomically without overwriting an existing
file. Repository metadata, the configured store and indexed files are protected.

### Verification and recovery

`rusty graph verify --json` checks records and indexes, then checks coverage
of the current HEAD. A structurally valid database can fail coverage if it
represents an older commit, a worktree snapshot or an incomplete update.
Inspect `rusty graph status --json` for pending paths and exclusions.

1. While the graph is healthy, use `rusty graph backup` to save an independent copy.
2. Run `rusty graph recover --dry-run --json` to verify the proposed source
   without writing the store. `-n` and `--preview` are aliases. Both recovery
   modes require a valid graph manifest. Rusty prefers `graph.redb.backup`
   and tries `graph.redb.previous` only if the explicit backup is absent.
   An invalid backup stops recovery.
3. `rusty graph recover --json` takes the repository and store write locks,
   selects the source again, verifies a staged copy and replaces the database.
   The source remains available. Rusty retains the displaced database as
   `graph.redb.bak` or a numbered variant.
4. Run `rusty graph verify --json` again. Recovery checks database integrity;
   to refresh an older snapshot, use `rusty graph rebuild` from committed HEAD.

`--json` (`-j`) prints one object on stdout. Check the exit status: failures
return nonzero with `ok: false` and a diagnostic in `error`. Common fields
include `operation`, `available`, `dry_run` and, when resolved, `store`.
Successful record checks report `records` (`files`, `nodes`, `edges`) and
`last_commit`. Verification adds `head` and `stale` when coverage can be
evaluated. Recovery reports `source` and `restored` on success; preview
returns `restored: false`. Source verification failures include the selected path.

### Query formats and symbol selection

```bash
rusty graph query symbol save --language rust --module src/storage
rusty graph query symbol save --file src/storage/db.rs --field uri
rusty graph query callers save --format json
rusty graph query callers save --tests locations --format json
rusty graph query overview --view inventory --max-entries 10 --offset 0 -f json
```

Symbol filters combine. `--language` (`--lang`) ignores case. `--file` matches an exact repository-relative path. `--module src/storage` selects files under `src/storage/` and files such as `src/storage.rs`. Use slash-separated paths. If several candidates remain, choose a qualified name or use `--pick <uri>` separately from the filters. Symbol output accepts `compact`, `llm` and `json`.

`callers` defaults to `compact`. JSON uses the standard `schema_version`, `query`, `report` envelope. The report contains `root`, `direct_callers`, `truncated`, `test_locations` and `snapshot`. With `--tests locations`, eligible tests appear only as file and line pairs. Pass the returned snapshot string to `--snapshot <token> --expand <file:line>` to retrieve names. Rerun the locations query if the snapshot expires.

Full overview accepts `markdown` (default), `compact`, `llm`, `json`, `mermaid` and `dot`. Inventory accepts `compact` (default), `llm` and `json`. For JSON pagination, pass `report.next_offset` to `--offset` until it becomes null. Each page allows 1–200 entries.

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
