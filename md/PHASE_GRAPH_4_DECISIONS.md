# Graph CLI retrieval: Phase 4 — test caller navigation

**The complete navigation exchange used 409 tokens, down from 575 in
Phase 3 (166 fewer, 28.9%).** All 21 caller locations survived. The first
seven responses cost 373 tokens; one additional response supplied two
requested test names for 36 tokens. That leaves 47 tokens under the
456-token ceiling. The full named result still costs **575**.

This measures CLI stdout on Rusty, including the snapshot and the follow-up.
It does not measure model input, tool arguments, MCP messages, edits or billed
agent usage. The seven operations are separate from the eight-task slide.

## Why the caller view changed

[Phase 3](PHASE_GRAPH_2_3_DECISIONS.md) returned seven answers in 575 tokens.
The other six answers cost 241 together; the `create_commit` caller list
alone cost 334. To fit the 456-token navigation budget, that list and every
follow-up had to fit in 215 tokens. Most of the text was test names.

Two questions need different answers:

* **“Name every caller.”** Use `query callers create_commit` (default
  `--tests named`). It returns qualified names and declaration locations in
  one command. Asking for locations first and then fetching the full list
  pays twice for the same locations.
* **“Where are the callers, and what are these two tests?”** Use
  `--tests locations` and request just the names of interest. This keeps
  every declaration location, including helpers, while omitting some names.
  It is a different answer contract, not lossless compression of the named list.

## Measured costs

| Workflow | Caller tokens | Seven questions | Commands | Median time | Saved vs 4,434 |
|---|---:|---:|---:|---:|---:|
| Original raw source procedure | 1,686 | 4,434 | 24 | 217.06 ms | — |
| Phase 3, all names | 334 | 575 | 7 | 682.63 ms | 87.0% |
| Phase 4, all names | 334 | 575 | 7 | 671.84 ms | 87.0% |
| Phase 4, locations before expansion | 132 | 373 | 7 | — | 91.6% |
| **Phase 4, locations + two names** | **168** | **409** | **8** | **771.95 ms** | **90.8%** |
| Source filtered to the same navigation facts | 154 | 395 | shared | — | 91.1% |

* The caller response alone dropped from 334 to 132 tokens (60.5%).
  Including the expansion, it cost 168, saving **166 tokens (49.7%)**.
  The other responses were identical: inventory 38, symbol 25,
  neighborhood 24, chain 28, impact 61 and combined impact 65.
  The seven named outputs matched the Phase 3 binary byte for byte.
* The initial 373 is the sum of the recorded responses before the eighth
  command, not a separately timed run. The offline 359-token sketch lacked
  the complete snapshot protocol. Fetching the entire named list after the
  location response would cost **373 + 334 = 707** (84.1% saved versus raw).
  That is arithmetic on captured responses, not another benchmark arm.
* The complete exchange saved **4,025 tokens (90.8%)** versus the original
  raw procedure and **2,116 (83.8%)** versus the original 2,525-token graph
  workflow. The original source procedure required locations but not every
  qualified name. Its filtered result was 377 tokens. The stricter source
  reference including test-module checks cost 4,587 tokens in 26 commands.
  Filtering that evidence to the same navigation facts cost **395**, beating
  the graph by **14 tokens** because it needed no snapshot in the heading.
  The graph needed fewer discovery commands than the raw procedure.
* **Latency regressed.** The median suite took 89.32 ms longer than Phase 3
  (+13.1%). The two-command caller exchange took 190.83 ms versus 95.16 ms
  for the earlier one-command named list. Raw source remained faster. Batch
  the names you need in one expansion, or request all names up front.

## Usage

Run `rusty graph index` once if the index predates this feature. Substitute
`kg index` and `kg query` for the standalone CLI. On the frozen benchmark tree:

```bash
rusty graph query callers create_commit --tests locations
```

```text
src/codegraph/bench.rs:3174 CatchUpFixture::new,3257 MergeFixture::new
src/lib.rs:42 run
src/tui/app.rs:632 App::run_commit
tests (locations only) --snapshot <snapshot>
src/codegraph/changes.rs:242
src/codegraph/hooks.rs:497,514,557,603,641,738,859,918
src/codegraph/merge.rs:1128,1189,1223,1245,1290,1327
src/codegraph/mod.rs:1082
src/merge.rs:771
```

Copy the printed snapshot **as a string**, including leading zeroes. Replace
the example locations with ones from your own output:

```bash
rusty graph query callers create_commit --snapshot "$SNAPSHOT" \
  --expand src/codegraph/hooks.rs:738 --expand src/codegraph/merge.rs:1128
```

```text
src/codegraph/hooks.rs:738 tests::create_gap_repo
src/codegraph/merge.rs:1128 tests::merge_warns_and_syncs_then_abort_rebuilds
```

These are **declaration lines**, not the locations of individual calls.
Repeated `--expand` arguments share one lookup. The reply is in declaration
order, with each requested definition once. Invalid selections fail the
whole request. If the snapshot is stale, refresh the list and select from
the new lines. A snapshot refers to the index; worktree edits alone do not
refresh that index.

## Decisions and tradeoffs

**Classify while parsing.** The Rust Tree-sitter adapter inspects attached
outer attributes and enclosing items. It recognizes `#[test]` on functions
and exact `#[cfg(test)]` on functions, inline modules, impls and traits.
That includes helpers such as `create_gap_repo` without requiring them to
be test entrypoints. A `tests.rs` filename, a module named `tests`, comments
and `cfg(any(test, unix))` are insufficient. Other languages, custom test
macros and out-of-file module gates without local evidence stay named.
Conservative classification can save fewer tokens, but avoids silently
hiding a production name on a guess.

**Persist evidence, not a second graph.** Full rebuilds and incremental
updates write the test URIs and indexed content hash next to existing
resolution facts. Updates remove obsolete evidence atomically. Queries
read evidence only for files containing direct callers. Missing evidence
or a mismatched hash leaves names visible. This adds index metadata and
some parsing and lookup work, but avoids rereading live source for a
commit-backed or older snapshot. The existing resolution tuple and store
schema are unchanged. Old indexes need a rebuild for complete coverage.

**Prefer identity over brevity.** The shared `Engine::query_callers` path
uses `QueryEngine::direct_callers`, so only incoming `CALLS` edges count.
If two direct callers share a file and line, both stay named. Paths that
need text escaping also stay named. A traversal cap can conceal a collision;
a capped list therefore keeps names and `[truncated]`. The renderer retains
the byte-limit marker too. A partial result cannot establish absence.

**Reject stale expansion.** A revision marker rotates with each committed
engine update or rebuild. A 96-bit digest prefix binds that revision, the
root URI and the ordered expandable caller URIs and lines. Fixed-width
decimal makes the reference cost predictable across fresh indexes. It is
a consistency check, not a credential. Any index update, even to an unrelated
file, can require a refresh. The follow-up recomputes the bounded caller set
under the store lock and checks membership before emitting any name. This
avoids session storage, but pays for another CLI process and graph query.

## Verification

The [benchmark instructions](../benchmarks/kg_tokens/README.md#reproduce-the-phase-4-navigation-comparison)
describe the five rotating arms and independent controls. The
[trace](../benchmarks/kg_tokens/results/cli_phase_4.json) records binary and
tree hashes, tool versions, arguments, stdout, stderr, token counts, index
status and timing samples. The source-only procedure maps 39 calls to 21
declarations, then checks the bounds of `#[cfg(test)]` modules on this
revision. It does not use the graph to discover the expected answers.

The two hash-checked archives were from Git `b4c762980f9e2ea57a313cd9535697e3086dbc7f`.
Only the graph copy was indexed: 153 sources, 5,548 nodes and 14,451 edges.
Setup took 3.86 s and 68.3 MiB, separate from retrieval. The worktree index
reported `stale: true` with no Rusty HEAD or commit; there were no pending
paths, failures or excluded blobs. Status matched after the run. All seven
answers passed one warm-up and 11 timed passes. Each command's entire stdout
was counted separately with `tiktoken 0.14.0` / `o200k_base`. No other pages,
repairs or retries were needed.

```bash
cargo test --locked --manifest-path kg/Cargo.toml --lib -- engine:: parser:: query::
cargo test --locked --manifest-path kg/Cargo.toml --bin kg --test focused_queries
cargo test --locked --test codegraph graph_query
```

The focused fixtures cover explicit tests, gated helpers, misleading names,
mixed configuration, same-line declarations, duplicate calls, truncation,
worktree drift, multiple selections, wrong roots, invalid selections,
unrelated incremental changes, removal of a test attribute and full reindexing.
