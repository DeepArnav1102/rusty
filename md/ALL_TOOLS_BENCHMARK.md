# All-tools token benchmark: LLM, Compact, and without KG

**Scope.** Every read-only MCP tool and every `rusty graph query` subcommand,
plus `rusty graph export` as a separate whole-graph surface, measured on the
current working tree in three arms: **without KG** (full relevant source
files), **KG Compact**, and **KG LLM**. Raw evidence is in
[`results/all_tools_v1.json`](../benchmarks/kg_tokens/results/all_tools_v1.json),
with the task manifest in
[`all_tools_manifest.json`](../benchmarks/kg_tokens/all_tools_manifest.json)
and runner in
[`all_tools_benchmark.py`](../benchmarks/kg_tokens/all_tools_benchmark.py).

**Verdict.** For every targeted query, the graph uses **92.6–99.6% fewer
tokens** than reading the answer-bearing source files: the graph answers are
**25–571 tokens** against **2,487–92,714 tokens** for the files that contain
the answers. Including the repo-wide overview/inventory variants, answers
are **38–1,645 tokens** against **610,290 raw source tokens**. Across all six
CLI query commands (full overview variant), **716,656 raw tokens** become
**2,335 Compact** (**99.67%** fewer) or **1,592 LLM** (**99.78%** fewer).
Across all seven MCP tools, **738,623 raw tokens** become **3,372 Compact**
(**99.54%** fewer) or **2,615 LLM** (**99.65%** fewer). Where a tool actually
offers both formats, **LLM is smaller in aggregate**, saving **37.60%** vs
Compact over the four format-distinct CLI query commands and **27.73%** over
the five format-distinct MCP tools (and smaller on every format-distinct CLI
query and four of five MCP tools). Use **LLM** for prompt context; use
**Compact** only when its extra structure (for example explicit in/out
counts, risk reasons, or adjacency labels) is worth its modest overhead. Do
not use whole-graph `export` as a context substitute: its Compact output is
**23.18% larger than the raw source corpus**.

This is a payload experiment, not a live-agent or model-billing measurement.
The "without KG" baseline is the full text of answer-bearing files without
search/discovery overhead, and the full overview is explicitly truncated.

## Provenance and method

* **Input tree:** current working tree at
  `d4848d6bf86752318460c71be50e96db461d720d` with uncommitted changes
  (`dirty=true`). The runner snapshotted all 225 tracked/untracked
  non-ignored files (tree SHA-256
  `51156734a722a17ee84799c507af89c272f05841371750855ff1df96df335f12`),
  including this benchmark's own uncommitted files. The 165 indexed source
  files are **154 Rust + 11 Python** (the 11th Python file is
  `benchmarks/kg_tokens/all_tools_benchmark.py`); the exact list is in
  `provenance.source_files` in the raw JSON.
* **Isolated index:** a fresh temporary copy received `rusty init` and
  `rusty graph index`. `status --json` reported `active=true`,
  `pending_paths=0`, `failures={}` and `status --stats` reported **165 files,
  5,792 nodes, 15,153 edges**. Every copied input file's SHA-256 was
  unchanged after indexing. The copy intentionally has no `.git` metadata,
  hence MCP's `state: … (stale=true)` header; this is a worktree graph
  (`snapshot_kind=worktree`, `last_commit=null`), not a stale or partial
  index.
* **Binary:** release `target/release/rusty`, SHA-256
  `ee412502a6fb2443769b4e081ba7022b5926c3a5dfac17f4016decccec0ae917`
  (27,004,352 bytes).
* **Token counts:** actual `tiktoken 0.14.0` counts with `o200k_base`
  `encode_ordinary` (no special tokens). CLI counts are complete UTF-8
  `stdout`; MCP counts are the decoded visible text blocks, including the
  MCP `state:` header line. JSON-RPC envelopes and MCP discovery are excluded
  from task totals and reported separately: MCP `initialize` + `tools/list`
  cost **71 request tokens / 1,840 response tokens** per server process,
  identical for Compact and LLM. No continuation cursor was returned; every
  response was a single page.
* **Formats:** MCP calls pass `format` only to tools that declare it; CLI
  calls pass `--format compact|llm` only to commands that declare it.
  `kg_get_symbol`, `kg_find_callers` and CLI `callers` have no format option.
  `overview --view inventory`, CLI `symbol`, and MCP inventory emit the same
  compact text for both formats. MCP's state line contains a fresh 64-hex
  digest per process, so its tokenization can vary by a few tokens between
  runs even when the visible body is identical; this is flagged with `†`.
* **Baseline ("without KG"):** literal full contents of the file set needed
  to answer that task, joined with newlines. It is oracle-scoped: it charges
  the source files containing the expected answer, not an agent's prompt,
  grep/discovery commands, or failed reads. The file sets and verified terms
  are listed below; exact per-file byte/token counts are in the raw JSON.
* **Correctness:** each arm must contain every required fact and location
  and end without an unexpected `[truncated]` marker. All checks passed except
  the intentionally capped full overview, which is labelled separately.
  Caller checks verify the exact set of 21 enclosing declaration locations,
  not call-site line numbers. No retries or repair follow-ups were used.

## Coverage of the graph surface

| Surface | Tool / command | Compact | LLM | Notes |
|---|---|---:|---:|---|
| MCP | `kg_get_overview` (full) | Yes | Yes | Truncated by requested module cap and hard caps. |
| MCP | `kg_get_overview` (`view=inventory`) | Same output | Same output | Inventory ignores output format; paging controls apply, but one page was enough. |
| MCP | `kg_get_symbol` | Single format | Single format | No `format` argument. `view=brief` / `field` are alternate selectors, not formats. |
| MCP | `kg_query_neighborhood` | Yes | Yes | Default directed-edge view. `view=named` is an alternate named-path view, not an LLM/Compact format. |
| MCP | `kg_find_callers` | Single format | Single format | No `format` argument; fixed grouped file:line output. `view=named` and `tests=locations` are alternate selectors. |
| MCP | `kg_blast_radius` | Yes | Yes | Default report. `view=named` is an alternate view, not a format. |
| MCP | `kg_callchain` | Yes | Yes | Default report. `view=named` is an alternate view. |
| MCP | `kg_diff_impact` | Yes | Yes | MCP-only; no CLI query equivalent. |
| CLI | `graph query overview` (full) | Yes | Yes | Same caps as MCP. |
| CLI | `graph query overview --view inventory` | Same output | Same output | `--format` is accepted, but non-JSON inventory rendering is fixed. |
| CLI | `graph query symbol` | Yes | Yes | Both formats emit the same one-line file:line:signature. |
| CLI | `graph query neighborhood` | Yes | Yes | — |
| CLI | `graph query callers` | Single format | Single format | No `--format` option. |
| CLI | `graph query impact` | Yes | Yes | — |
| CLI | `graph query callchain` | Yes | Yes | — |
| CLI | `graph export` | Yes | Yes | CLI-only whole-graph export; reported separately below. |

The remaining `rusty graph` subcommands (`init`, `verify`, `backup`,
`recover`, `rebuild`, `status`, `index`, `update`, `remove`, `hook`, `bench`)
are lifecycle, maintenance or benchmark controls; `mcp` is the stdio
transport. They do not return repository content for an LLM answer and are
outside the Compact/LLM payload comparison. `--format` also accepts
`json`, `markdown`, `mermaid`, or `dot` on some commands; only the requested
Compact and LLM arms are counted here.

## Without-KG baselines

Repo-wide tasks (`overview` and `export`) use **all 165 indexed source
files** (154 Rust + 11 Python; exact list in
`provenance.source_files`). The remaining file sets are:

* `symbol`: `src/commit.rs` (1 file, 2,487 tokens).
* `neighborhood`: `src/path_check.rs` (1 file, 3,006 tokens).
* `callers`: `src/commit.rs`, `src/codegraph/bench.rs`,
  `src/codegraph/changes.rs`, `src/codegraph/hooks.rs`,
  `src/codegraph/merge.rs`, `src/codegraph/mod.rs`, `src/lib.rs`,
  `src/merge.rs`, `src/tui/app.rs` (9 files, 92,714 tokens).
* `impact`: `src/codegraph/changes.rs` (1 file, 2,608 tokens).
* `callchain`: `src/diff/mod.rs` (1 file, 5,551 tokens).
* `diff_impact`: `src/codegraph/changes.rs`, `src/codegraph/hooks.rs`,
  `src/codegraph/merge.rs` (3 files, 21,967 tokens).

The runner verified expected source facts before measuring: `fn main`/`fn run`
for repo-wide tasks; `pub fn create_commit`; the three path-check functions;
`pub fn create_commit` and a `create_commit(` call for callers; `pub fn
diff_trees` and `fn empty_to_tree_adds_everything`; the four callchain
functions; and `pub fn diff_trees`, `fn fresh`, `fn sync_snapshot`,
`fn run_precheck` for `diff_impact`.

## CLI `graph query` results

All six query subcommands, plus the inventory variant of `overview`. Savings
are `(baseline − arm) / baseline`; the last percentage is
`(Compact − LLM) / Compact` (positive = LLM smaller). `Pass (capped)` means
required facts matched but `[truncated]` remained because of the explicit cap.

| Task (command focus) | Without KG files | Without KG tokens | Compact tokens | Compact savings | LLM tokens | LLM savings | LLM vs Compact | Correctness / truncation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| Repository overview — full (`--max-modules 20`) | 165 | 610,290 | 1,605 | 99.74% | 930 | 99.85% | **+42.06%** | Pass (explicit cap; `[truncated]`) |
| Repository overview — inventory (`--view inventory`) | 165 | 610,290 | 38 | 99.99% | 38 | 99.99% | 0.00% (same output) | Verified complete |
| Symbol lookup (`symbol create_commit`) | 1 | 2,487 | 25 | 98.99% | 25 | 98.99% | 0.00% (same output) | Verified complete |
| Neighborhood (`validate_worktree_path`, depth 2, callees) | 1 | 3,006 | 115 | 96.17% | 110 | 96.34% | +4.35% | Verified complete |
| Direct callers (`callers create_commit`) | 9 | 92,714 | 334 | 99.64% | 334 | 99.64% | n/a (no format flag) | Verified complete (21/21) |
| Impact / blast radius (`impact diff_trees`, depth 2) | 1 | 2,608 | 150 | 94.25% | 134 | 94.86% | +10.67% | Verified complete |
| Callchain (`run_diff` → `similarity_ratio`, 8 hops) | 1 | 5,551 | 106 | 98.09% | 59 | 98.94% | **+44.34%** | Verified complete |

**Aggregates**

| Scope | Tasks | Without KG | Compact | Compact savings | LLM | LLM savings | LLM vs Compact |
|---|---:|---:|---:|---:|---:|---:|---:|
| CLI six query commands (full overview variant) | 6 | 716,656 | 2,335 | **99.67%** | 1,592 | **99.78%** | **31.82%** |
| CLI five targeted queries (exclude overview) | 5 | 106,366 | 730 | 99.31% | 662 | 99.38% | 9.32% |

Median per-task savings for the six CLI commands: **98.54%** Compact and
**98.97%** LLM (targeted-only medians: 98.09% / 98.94%). The LLM advantage
is concentrated in overview (675 absolute tokens) and callchain (47 tokens);
the remaining format-distinct queries save 15–20 tokens each.

## MCP tool results

All seven MCP tools, plus the inventory variant of `kg_get_overview`.
`†` marks a tool with no distinct format: the compact/LLM columns show the
two server runs even though the visible body is identical, and only the fresh
state digest changes tokenization. `‡` marks a format-distinct tool whose
token difference is dominated by that same state-digest variation.

| Tool (arguments) | Without KG files | Without KG tokens | Compact tokens | Compact savings | LLM tokens | LLM savings | LLM vs Compact | Correctness / truncation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `kg_get_overview` (full, `max_modules=20`) | 165 | 610,290 | 1,645 | 99.73% | 976 | 99.84% | **+40.67%** | Pass (explicit cap; `[truncated]`) |
| `kg_get_overview` (`view=inventory`) | 165 | 610,290 | 59 | 99.99% | 59 | 99.99% | same format | Verified complete |
| `kg_get_symbol` (`symbol=create_commit`) | 1 | 2,487 | 112 | 95.50% | 116 | 95.34% | single format † | Verified complete |
| `kg_query_neighborhood` (`validate_worktree_path`, depth 2, callees) | 1 | 3,006 | 157 | 94.78% | 158 | 94.74% | −0.64% ‡ | Verified complete |
| `kg_find_callers` (`create_commit`, `max_results=100`) | 9 | 92,714 | 541 | 99.42% | 534 | 99.42% | single format † | Verified complete (21/21) |
| `kg_blast_radius` (`diff_trees`, depth 2) | 1 | 2,608 | 193 | 92.60% | 184 | 92.94% | +4.66% | Verified complete |
| `kg_callchain` (`run_diff` → `similarity_ratio`, 8 hops) | 1 | 5,551 | 153 | 97.24% | 105 | 98.11% | +31.37% | Verified complete |
| `kg_diff_impact` (`paths=[src/codegraph/changes.rs]`, depth 1) | 3 | 21,967 | 571 | 97.40% | 542 | 97.53% | +5.08% | Verified complete |

`kg_query_neighborhood` records one fewer token for Compact (157 vs 158) even
though its LLM body is much smaller in bytes (389 vs 526); the token count is
affected by the random 64-hex state header. On the format-distinct MCP tools
the LLM body is otherwise smaller by 4.66–40.67% (and 31.37% for callchain).

**Aggregates**

| Scope | Tools | Without KG | Compact | Compact savings | LLM | LLM savings | LLM vs Compact |
|---|---:|---:|---:|---:|---:|---:|---:|
| MCP seven tools (full overview variant) | 7 | 738,623 | 3,372 | **99.54%** | 2,615 | **99.65%** | **22.45%** |
| MCP six targeted tools (exclude overview) | 6 | 128,333 | 1,727 | 98.65% | 1,639 | 98.72% | 5.10% |

Median per-task savings for the seven MCP tools: **97.24%** Compact and
**97.53%** LLM (targeted-only medians: 96.37% / 96.43%). Restricting to the
five MCP tools with distinct Compact/LLM formats (`kg_get_overview`,
`kg_query_neighborhood`, `kg_blast_radius`, `kg_callchain`,
`kg_diff_impact`), LLM uses **1,965** tokens vs **2,719** Compact, a
**27.73%** reduction.

### MCP vs CLI for the same query

MCP carries a `state:` header and a more verbose record framing, so it costs
more than CLI for identical tasks: for example, `symbol` LLM is 25 CLI vs 116
MCP tokens (4.64×), `callers` is 334 vs 534 (1.60×), and `callchain` is 59 vs
105 (1.78×). Overview is closer (930 vs 976 LLM, +4.9%). The absolute amounts
remain tiny compared with source reads. MCP has two surfaces CLI lacks
(`kg_diff_impact`; the tool JSON protocol) and CLI has one surface MCP lacks
(`export`). Starting an MCP server additionally costs 71 request / 1,840
response tokens for `initialize` + `tools/list` discovery once per session.

## Whole-graph export (CLI only)

| Task | Without KG files | Without KG tokens | Compact tokens | Compact savings | LLM tokens | LLM savings | LLM vs Compact | Correctness / truncation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `rusty graph export` | 165 | 610,290 | 751,736 | **−23.18%** (worse) | 406,657 | 33.37% | **+45.90%** | Verified complete |

Both formats emit the full graph and contain the two probe symbols
(`create_commit`, `validate_worktree_path`) without truncation. Compact is
**1.23×** the raw source corpus and LLM is still **0.67×** it, so export is a
dump/transfer format, not a prompt-context replacement. This is the one
surface where "just read the source files" or a targeted query is clearly
better than the graph artifact.

## Correctness and truncation details

* **Verified complete (no `[truncated]`; all required facts present):**
  * `symbol`: `src/commit.rs:191` and the exact
    `pub fn create_commit(repo_path: &Path, message: String) -> Result<String>`
    signature.
  * `neighborhood`: `validate_worktree_path` (`src/path_check.rs:109`) →
    `validate_rel_path` (`:105`) → `validate_ref_path` (`:85`), with three
    nodes and two `CALLS` edges.
  * `callers`: all 21 expected enclosing caller declarations
    (`src/codegraph/bench.rs:3174,3257`; `src/codegraph/changes.rs:242`;
    nine in `src/codegraph/hooks.rs`; six in `src/codegraph/merge.rs`;
    `src/codegraph/mod.rs:1189`; `src/lib.rs:42`; `src/merge.rs:771`;
    `src/tui/app.rs:632`), with no unexpected locations.
  * `impact`: `diff_trees` with four direct callers at
    `src/codegraph/changes.rs:173,185,198,229`; risk medium.
  * `callchain`: `run_diff:50` → `build_diff:58` → `apply_renames:291` →
    `similarity_ratio:412` (3 hops) in `src/diff/mod.rs`.
  * `diff_impact`: `diff targets analyzed: 16`; direct callers
    `fresh` (`src/codegraph/hooks.rs:49`), `sync_snapshot` (`:219`) and
    `run_precheck` (`src/codegraph/merge.rs:283`); affected files
    `changes.rs`, `hooks.rs`, `merge.rs`.
  * `overview --view inventory`: `rust:154 python:11` plus four executable
    roots (`kg/src/main.rs:434 main`, `src/bin/rty.rs:1 main`,
    `src/lib.rs:42 run`, `src/main.rs:1 main`), untruncated.
  * `export`: both probe symbols present; untruncated.
* **Pass with explicit cap, not complete:** `overview` full reports
  `rust:154`, `python:11`, `src/cli.rs`, and `ENTRY`, but ends with
  `[truncated]` in all four CLI/MCP × Compact/LLM arms. It lists the top 20
  modules requested by `--max-modules 20`/`max_modules=20`, and the report
  is also clamped at 20 core types and 50 entrypoints (50 entries shown).
  The verified status is `verified_explicit_cap`, not an untruncated
  overview. Use the inventory view for complete counts/roots, or targeted
  queries for module/core details.

## Reproduce

Use any Python environment with `tiktoken==0.14.0`; this run used
`/home/arnav/.cache/graphbench-venv/bin/python`. The runner creates and
deletes its own temporary snapshot copy; nothing in the working tree is
modified. `BENCH_TMPDIR` selects the parent directory for that temporary
copy. (The recorded run used `/mnt/projects/git-rust` as that parent.)

```bash
BENCH_TMPDIR=/mnt/projects/git-rust \
/home/arnav/.cache/graphbench-venv/bin/python \
  benchmarks/kg_tokens/all_tools_benchmark.py \
  --output benchmarks/kg_tokens/results/all_tools_repro.json
```

Use a fresh `--output` path when reproducing so the saved v1 evidence is not
overwritten. The runner verifies the tiktoken version, snapshots all
non-ignored files into a temporary tree, initializes and indexes that tree,
checks `status --json` and `status --stats`, confirms input hashes did not
change, runs both CLI formats and both real MCP stdio server formats
(initializing and listing tools, with pagination support), verifies each
task's facts, and writes raw outputs, RPC logs, baseline file lists, per-file
baseline token counts, provenance hashes and counts to JSON.

The saved raw evidence is
[`results/all_tools_v1.json`](../benchmarks/kg_tokens/results/all_tools_v1.json).
It is separate from the frozen Phase 0–5 evidence and the historical slide
comparison in [`SLIDE_DIRECT_COMPARISON.md`](SLIDE_DIRECT_COMPARISON.md); this
benchmark does not overwrite or reinterpret those earlier runs.
