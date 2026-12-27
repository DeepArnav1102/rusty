# `kg` Token Usage Benchmark Suite

Automated benchmark comparing AI context/token usage **without `kg`** (reading raw source files) vs. **with `kg`** (`rusty graph query` / `kg` tools).

## Controlled CLI comparison

Use `cli_benchmark.py` for the **seven-question Rusty comparison**. It measures
real CLI output using `o200k_base`. The historical runner below estimates the
size of whole-file reads and serves a different purpose.

[Phase 0–1 run](results/cli_phase_0_1.json): **2,525 → 1,274 graph tokens**
(49.5% fewer), versus 4,434 raw or 377 locally filtered source tokens.
All seven answers matched.

[Phase 2–3 named run](results/cli_phase_2_3.json): **1,278 → 859 → 575 graph
tokens**, versus 4,518 raw and 575 filtered. This stricter run checks qualified
names and every path location. See [why the baselines differ](../../md/PHASE_GRAPH_2_3_DECISIONS.md).

[Phase 4 navigation run](results/cli_phase_4.json): **575 → 373 + 36 = 409**
tokens with a two-name follow-up. That saves 28.9% versus Phase 3 and 90.8%
versus 4,434 raw tokens. The matched filtered control used 395. Full named
answers still cost 575. See [the decision record](../../md/PHASE_GRAPH_4_DECISIONS.md)
for the latency cost and when to choose each view.

[Phase 5](../../md/PHASE_GRAPH_5_DECISIONS.md) measures the
[profiled CLI](results/cli_phase_5.json), [MCP and held-out cases](results/mcp_phase_5.json)
and [live OpenCode trials](results/agents_phase_5.json) independently. It uses
a new, pinned [eight-task manifest](navigation_v1.json), separate from the slide.

### Reproduce from the repository root

Requires Python 3.10+, Git history containing `b4c7629`, `tar`, `rg`, `awk`,
`sed`, Cargo and a Rust toolchain. The first tokenizer use may download its
encoding table. Build the binaries before starting the timed run.

```bash
python3 -m venv /tmp/rusty-bench-env
/tmp/rusty-bench-env/bin/python -m pip install tiktoken==0.14.0
base=$(mktemp -d)
git archive b4c762980f9e2ea57a313cd9535697e3086dbc7f | tar -x -C "$base"
cargo build --manifest-path "$base/Cargo.toml" --target-dir "$base/target" --release --locked --bin rusty
cargo build --release --locked --bin rusty
/tmp/rusty-bench-env/bin/python benchmarks/kg_tokens/cli_benchmark.py \
  --before "$base/target/release/rusty" --binary target/release/rusty \
  --output /tmp/rusty-cli-results.json
```

Omit `--before` to run legacy commands on the candidate as a compatibility
check. That is a different experiment from a two-binary comparison. The old
binary must be able to read the candidate's store schema. Use a new output path
for each run. The benchmark extracts two temporary copies of the pinned tree,
checks file hashes, and initializes and indexes **only** the graph copy. Neither
the local checkout's graph nor a `rusty` found on `PATH` is used.

### Reproduce the Phase 2–3 named comparison

Use the same environment and candidate build as above. For a two-binary
comparison, set `PHASE1_RUSTY` to a saved Phase 1 release binary. The original
`b4c7629` binary predates `symbol` and inventory, so it cannot serve as the
Phase 1 binary. Without `--before`, the runner executes all three command
sets on the candidate, useful for checking compatibility and output size.

```bash
/tmp/rusty-bench-env/bin/python benchmarks/kg_tokens/cli_benchmark.py \
  --named --binary target/release/rusty \
  --before "$PHASE1_RUSTY" --output /tmp/rusty-named-results.json
```

The named profile rotates **four** arms per pass:

1. `source`: the procedures below with enclosing `impl`/`mod` scopes captured
   by `awk`, plus one more lookup for the final neighborhood declaration.
2. `before`: Phase 1 inventory and symbol, existing LLM paths and compact
   impact reports. Compact preserves the `new` method scopes that LLM omits.
3. `phase2`: candidate with `callers` and both named path views, retaining
   the old impact commands. This measures the Phase 2 command set on the final
   build, not a separate intermediate executable.
4. `after`: candidate with named impact and both roots in one invocation.

All four must match on `(file, declaration line, qualified name)` for callers
and dependents, on direct versus indirect membership, and on the ordered
locations and names along both paths. The candidate must answer all seven
questions in seven commands. The filtered control groups the source facts by
file before counting. It uses the same presentation as the candidate, so a
tie here measures the cost of exposing the same facts.

### Reproduce the Phase 4 navigation comparison

Build the candidate and use the Python environment above. `PHASE3_RUSTY`
must be a saved release binary with the seven named queries. Omit `--before`
to compare both layouts on the candidate alone.

```bash
/tmp/rusty-bench-env/bin/python benchmarks/kg_tokens/cli_benchmark.py \
  --locations --binary target/release/rusty --before "$PHASE3_RUSTY" \
  --output /tmp/rusty-locations-results.json
```

This profile rotates five arms. `source` reruns the original 4,434-token
procedure. `reference` adds qualified names, path locations and an independent
`awk` check for the boundaries of top-level `#[cfg(test)] mod tests` blocks on
this tree. `before` and `named` run the full named workload on the Phase 3 and
candidate binaries. `after` switches only the callers query to `--tests locations`
and uses the returned snapshot for **one additional command** with two
`--expand` arguments (`src/codegraph/hooks.rs:738`, `src/codegraph/merge.rs:1128`).

The run requires 39 sites mapping to 21 declarations, four qualified names,
17 distinct test locations, both requested names and no unrelated expansions.
It checks the other six answers against both source contracts. `filtered` is
the original, less detailed control. `filtered_navigation` formats the stricter
source evidence into the navigation answer and a separate two-name reply,
without a graph snapshot. Each reply is tokenized separately. The budget of
456 includes the location heading, snapshot and follow-up. A fresh index
changes the snapshot value; the fixed-width digit count keeps its token cost stable.

### What constitutes a passing answer in the original Phase 0–1 profile?

| Operation | Required facts | Source procedure in `cli_source.py` |
|---|---|---|
| Inventory | Rust/Python counts and CLI entrypoint names, paths and lines | List source paths; select `main` and `run` declarations using the snapshot's conventional `src` layout. |
| Symbol | `create_commit` file, line and exact signature | Locate the declaration; remove the opening body brace. |
| Direct callers | All 21 unique declaration locations, including tests | Map 39 `create_commit` call sites to enclosing declarations. Names are **not** scored. |
| Neighborhood | Two directed call edges starting at `validate_worktree_path` | Read the function and its discovered callee. |
| Chain | Ordered four-function route from `run_diff` to `similarity_ratio` | Search backward from the endpoint, excluding the test module at the discovered `cfg(test)` boundary. |
| Impact | One direct and four indirect locations for `load_text_lines` | Repeat the caller search with the discovered first-hop names. |
| Combined impact | Two direct and four indirect locations after adding `normalize_ws` | Search both roots together, deduplicate by file and line and prefer direct membership. Charge both graph queries. |

The source control captures every command's stdout, including intermediate
matches. **Filtered** is the same source work with only its final answer exposed
to the reader. Its local formatting uses no graph responses. The procedures are
specific to this tree's syntax, including single-line declarations, the test
boundary and unambiguous calls. They do not establish general resolver accuracy.

The JSON contains the revision, tree and binary hashes, versions, index size,
status before/after, argv, stdout, stderr, exit status, per-command token counts
and elapsed milliseconds. `tasks.*.*.ms` includes parsing; `commands[].ms`
measures the process alone. Sample zero is a warm-up. The suite median uses
the sum of the seven task durations **within** each of 11 rotated passes.
Tokenization happens afterward. Identical responses are stored once per command
and verified on every pass. Filtered output shares source discovery and has no
separate timing. Indexing and status checks are setup, outside the query totals.

Every command in an answer is charged, including continuation pages. A failed
command, unstable response, incomplete answer or baseline drift aborts scoring;
inspect the partial JSON before rerunning. The old overview's truncation is
acceptable only because all required entries are visible. No manual repair or
unrecorded follow-up is part of a passing run. See the
[Phase 0 and 1 decision record](../../md/PHASE_GRAPH_0_1_DECISIONS.md)
for the measured comparison and interpretation.

## Reproduce Phase 5

Use the same checkout, `tiktoken==0.14.0` environment and release build as
above. `PHASE4_RUSTY` denotes the saved Phase 4 release, SHA-256
`c42c967684403febfb461d9bb7788e62d18a4825c71e7c302de7e22ce2991c26`.
The frozen source commit is the **input**, not the Phase 4 executable.
If that executable is unavailable, using the current binary for both arms
only checks output compatibility, not the historical latency or client failure.

```bash
py=/tmp/rusty-bench-env/bin/python
"$py" benchmarks/kg_tokens/cli_benchmark.py --locations --timings \
  --before "$PHASE4_RUSTY" --output /tmp/cli_phase_5.json
"$py" benchmarks/kg_tokens/phase5_benchmark.py \
  --before "$PHASE4_RUSTY" --output /tmp/mcp_phase_5.json
```

* **CLI:** adds `previous` (Phase 4 navigation including expansion) to the
  five rotating arms. `before` is the Phase 4 named layout. Candidate-only
  `RUSTY_GRAPH_TIMINGS=1` produces one `graph_timings_us` JSON record on
  stderr per successful query. `timings_us` preserves each sample separately
  from the stable output. `outside` is parent-observed process time minus the
  six Rust intervals; it includes launch, shutdown, pipes and scheduling.
  Medians of stages need not sum to the median pass. Avoid other heavy jobs
  when comparing wall times.
* **MCP:** uses a real process per binary and a legacy stdio handshake.
  Count the UTF-8 JSON lines including newline, separately for requests and
  responses; `text_tokens` counts only the decoded visible text. Discovery
  includes the two RPCs `initialize` and `tools/list`. The one-way
  `notifications/initialized` is sent but excluded. Cold means no retained
  answers across questions; the repeat arm replays identical calls with
  validators only after checking their complete answers. No OS cache flush.
  The prior impact arm uses `compact` to preserve scopes. Both old impact
  calls for the combined question are charged. Hex validator lengths in
  tokens can vary across indexes. This is a payload experiment, not a latency
  distribution or an estimate of a model's input.
* **Held out:** `navigation_v1.json` specifies the expected locations, source
  searches, graph commands and one deterministic snapshot edit. The runner
  checks the source declarations, parses actual CLI answers and charges stderr
  on ambiguity, the exact-URI retry and branch discovery. The changed-snapshot
  check keeps an MCP process open across an incremental update. A missing answer
  has `saved_tokens: null`; the repair is recorded separately.

### Live paired sessions

To audit the saved usage, answers, catalog exposure, pair order and starting
hashes locally, without invoking a model:

```bash
"$py" benchmarks/kg_tokens/paired_agents.py --verify benchmarks/kg_tokens/results/agents_phase_5.json
```

Requires OpenCode V2 (measured with 2.5.0), authenticated access to the
chosen model and an indexed checkout created by the runner. The following
command **makes live model requests**: two interoperability probes, then two
pairs for each of eight tasks. It runs on temporary copies, not the user's graph.

```bash
"$py" benchmarks/kg_tokens/paired_agents.py --before "$PHASE4_RUSTY" \
  --model openai/gpt-6-luna --pairs 2 --output /tmp/agents_phase_5.json
```

Each trial starts a private OpenCode process, a fresh archived primary session
and an identical copy of the indexed tree. The same seven-step read-only
profile and task prompt run with `benchkg` disabled or enabled; the latter
uses native tools (`codemode:false`). `mcp_capture.py` forwards messages
unchanged and records request methods, metadata **keys**, catalog names and
response status. No global configuration edits are needed. Tool inputs,
results, final answers and step usage are saved; the runner omits model
reasoning text and session identifiers. It requires identical tree hashes
within a pair and rejects workspace mutations.

Order reverses per task and pair. A pass requires tool evidence and the exact
expected location list (ordered for the call path). `summary` includes failed
attempts; `matched_successes` includes only pairs where both arms passed.
Report the OpenCode `step_finish` input, output, reasoning and cache counters
separately. Client caches are reset; provider prompt caching is not under
the runner's control. Retry events cover client-visible events only. Zero
client cost without a known tariff yields `null` cost per success. The two
smoke tests are not part of paired usage. A failed client/provider run stops
scoring and leaves prior completed pairs for diagnosis.

## Direct slide comparison

The [direct comparison report](../../md/SLIDE_DIRECT_COMPARISON.md) replays the
screenshot's eight rows against the historical standalone `kg` server at
`70caadaf642ea77738d54d700e380db92dfffa95` and the Phase 5 `rusty graph mcp`
server. It uses the five recoverable rows from `tasks.json` plus three
explicitly reconstructed rows in [`slide_v1.json`](slide_v1.json). It does not
replace the separate `navigation_v1.json` held-out suite or the Phase 0–5
measurements at `b4c7629`.

```bash
py=/tmp/rusty-bench-env/bin/python
base=$(mktemp -d)
git archive 70caadaf642ea77738d54d700e380db92dfffa95 | tar -x -C "$base"
cargo build --manifest-path "$base/kg/Cargo.toml" --target-dir "$base/target" \
  --release --locked --bin kg
cargo build --release --locked --bin rusty
"$py" benchmarks/kg_tokens/slide_benchmark.py \
  --historical-kg "$base/target/release/kg" --binary target/release/rusty \
  --output /tmp/slide_v1.json
```

The runner extracts three hash-checked copies of the archive, indexes each
binary's copy, and records raw JSON-RPC requests/responses, first-page
estimates, `o200k_base` counts, continuation pages, charged source reads,
follow-ups and verification status. The saved
[`results/slide_v1.json`](results/slide_v1.json) shows 9 of 10 recovered
first-page cells matching the screenshot (dry-run Compact 973 vs 972);
historical reconcile and MCP-extension Compact are truncated, while Phase 5
verifies all eight rows only after charging their full pages and follow-ups.
Legacy char/4 and exact tokenizer values are reported separately. The row
counts are visible MCP text, not full JSON-RPC envelopes or live model usage;
see the report for the charge breakdown and limitations.

## All-tools LLM / Compact / no-KG benchmark

The current-tree all-tools run in
[`md/ALL_TOOLS_BENCHMARK.md`](../../md/ALL_TOOLS_BENCHMARK.md) covers every
MCP tool and `rusty graph query` command (plus CLI-only export) in three
arms: full answer-bearing source files, KG Compact, and KG LLM. It records
real CLI stdout and MCP stdio responses with `tiktoken==0.14.0` `o200k_base`
counts, required-fact checks, truncation status and full provenance in
[`results/all_tools_v1.json`](results/all_tools_v1.json). The tasks are in
[`all_tools_manifest.json`](all_tools_manifest.json); run it with:

```bash
BENCH_TMPDIR=/mnt/projects/git-rust \
/home/arnav/.cache/graphbench-venv/bin/python \
  benchmarks/kg_tokens/all_tools_benchmark.py \
  --output benchmarks/kg_tokens/results/all_tools_repro.json
```

The runner snapshots the current working tree (including uncommitted files),
indexes an isolated temporary copy, verifies input hashes and index status,
and writes its own evidence file without touching the checkout. See the
report for per-tool tables, format-coverage caveats, the truncated overview
cap, and the export result.

## Historical whole-file and agent benchmarks

## Folder Structure

```text
benchmarks/kg_tokens/
├── README.md           # This guide
├── tasks.json          # Benchmark tasks and expected ground-truth terms
├── run_benchmark.py    # Zero-dependency Python benchmark runner
└── results/            # Generated JSON and Markdown reports
```

## Prerequisites

1. Build `kg` and index the repository:
   ```bash
   cargo build -p kg --bin kg
   ./target/debug/kg index
   ```

## Usage

### 1. Offline Context-Size Benchmark (No API Key Required)
Estimates the token footprint (`~chars/4`) of raw baseline files vs. `rusty graph query ... --format compact`:
```bash
python benchmarks/kg_tokens/run_benchmark.py --mode offline
```

### 2. End-to-End LLM Agent Benchmark
Runs a real multi-turn tool-calling loop with identical prompts in both modes (`no_kg` vs. `with_kg`):

- **Gemini:**
  ```bash
  export GEMINI_API_KEY="..."
  python benchmarks/kg_tokens/run_benchmark.py --mode gemini --model gemini-2.5-flash
  ```
- **OpenAI:**
  ```bash
  export OPENAI_API_KEY="..."
  python benchmarks/kg_tokens/run_benchmark.py --mode openai --model gpt-4o-mini
  ```

Reports are written to `benchmarks/kg_tokens/results/latest_<mode>.md` and `.json`.
