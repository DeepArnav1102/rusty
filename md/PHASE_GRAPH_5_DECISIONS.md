# Graph retrieval, Phase 5: what the measurements support

**The seven-question navigation exchange still costs 409 CLI output tokens.**
Phase 5 saves **zero additional CLI tokens** over [Phase 4](PHASE_GRAPH_4_DECISIONS.md).
It cuts paired CLI latency by **88.3%** and cold MCP reply tokens by **67.6%**.
On 15 successful pairs, however, OpenCode used **43.2% more uncached input**
with the graph enabled. The 90.8% reduction against raw searches describes
CLI output only.

## What changed

* A read-only engine no longer constructs the four language adapters and
  compiles their Tree-sitter queries just to read an existing index. Writers
  still initialize the parsers. Inventory and path checks share the adapters'
  extension lists. The store lock, manifest checks, schema checks and
  repository identity checks remain in the open path.
* Both CLIs and MCP use the same inventory, lookup, caller selection, bounded
  traversals and named renderers. The query facade borrows repository context
  for inventory and test evidence. This keeps the snapshot lock across the
  lookup without opening a second engine or loading the whole graph.
* Concise MCP calls are opt-in. The existing seven tools retain their detailed
  defaults. Text is sent once. The named relationship views reject `format`
  and `cursor` rather than silently dropping details from a paged request.
  Use the detailed reports for large result sets, URIs and per-root evidence.
  [Arguments and examples](../kg/src/mcp/README.md#concise-mcp-views).

## 1. CLI: same answers, less time

[Paired trace](../benchmarks/kg_tokens/results/cli_phase_5.json) ·
[Reproduction](../benchmarks/kg_tokens/README.md#reproduce-phase-5)

| Procedure | Commands | Output tokens | Median duration |
|---|---:|---:|---:|
| Original source searches | 24 | 4,434 | 287.43 ms |
| Source plus qualified names, path and test checks | 26 | 4,587 | 351.56 ms |
| Phase 4, named | 7 | 575 | 937.64 ms |
| Phase 5, named | 7 | 575 | 102.56 ms |
| Phase 4, navigation and expansion | 8 | 409 | 958.33 ms |
| Phase 5, navigation and expansion | 8 | 409 | 112.16 ms |
| Locally filtered, same navigation facts | shared | 395 | not timed separately |

The seven responses use 373 tokens. One 36-token expansion retrieves two
test names. All 21 caller locations, including 17 test declarations and
both qualified constructors, matched the independent source checks. The
complete exchange saves **4,025 tokens (90.8%)** versus 4,434, with 47 left
under the 456 ceiling. Requiring all names costs 575 (87.0% saved). The
matched filtered output beats the graph by 14 tokens because it needs no
graph snapshot. The earlier 377-token filtered procedure asks for fewer facts.

The navigation median fell **88.3%** from Phase 4 and **61.0%** versus the
paired raw searches. Multi-root impact fell from **128.09 to 12.36 ms**.
Both the 110 ms impact and 450 ms suite goals passed, including the extra
command. This comparison uses the two binaries in the same run, not the
earlier 771.95 ms Phase 4 run on a differently loaded machine.

`RUSTY_GRAPH_TIMINGS=1` measures microseconds from Rust's `run()` entry.
Median sums across the eight processes were 7.29 ms startup/CLI dispatch,
0.75 ms repository discovery, 0.66 ms configuration, 16.61 ms
`open_existing_readonly_engine` (including manifest validation), 14.18 ms
traversal/selection and 0.88 ms rendering/printing. The remaining 68.34 ms
measured by the parent includes process creation, I/O, scheduling and
teardown; it cannot be attributed entirely to startup. The old binary lacked
stage instrumentation. The paired end-to-end comparison measures the whole
change, not an isolated parser microbenchmark.

The `b4c762980f9e2ea57a313cd9535697e3086dbc7f` archives matched by hash.
Only the graph copy was indexed (153 files, 5,548 nodes, 14,451 edges).
Setup cost **7.51 s and 68.3 MiB**, excluded from retrieval; the historical
3.86 s build is not substituted. These are worktree snapshots with no Rusty
HEAD or commit, so `stale=true`; no pending paths, exclusions or failures.
Status was stable. One warm-up preceded 11 rotating timed passes. Timings
are machine- and load-specific. Counts use `tiktoken 0.14.0` / `o200k_base`.

## 2. MCP: price discovery, cold calls and reuse separately

[Stdio trace and held-out results](../benchmarks/kg_tokens/results/mcp_phase_5.json)

| Tokens on the seven questions | Phase 4 | Phase 5 | Change |
|---|---:|---:|---:|
| Discovery RPCs, requests + replies | 1,653 | 1,909 | +256 |
| Cold tool requests | 318 | 372 | +54 |
| Cold tool replies, full JSON-RPC | 2,785 | 901 | −1,884 (67.6%) |
| Visible text inside those replies | 2,396 | 577 | −1,819 (75.9%) |
| Cold calls, both directions | 3,103 | 1,273 | −1,830 (59.0%) |
| **Discovery and cold calls, both directions** | **4,756** | **3,182** | **−1,574 (33.1%)** |
| Repeat requests with `if_state` | 648 | 508 | −140 |
| Repeat replies, full JSON-RPC | 812 | 328 | −484 (59.6%) |
| Repeat calls, both directions | 1,460 | 836 | −624 (42.7%) |

Visible text is a subset of the reply, not another cost to add. The 577
tokens include the same 409 navigation tokens plus eight 21-token state and
freshness headers. Both repeat arms returned 16 visible tokens in total.
The new repeat reply omits the redundant structured marker and echoed state.
The expanded schemas cost 256 extra discovery tokens, and the added options
increase request size. A short session may not recover that cost.

Both cold arms used eight calls. The prior arm used the overview, detailed
symbol and callers tools, LLM neighborhood and chain, and compact impact to
retain qualified names. Its combined question needed two impact requests.
The new arm uses one combined impact request and spends the spare call on
selective expansion. The old overview's unrelated tail was truncated; all
requested counts and executable roots were present. Each answer was parsed
and checked against source before any repeat was attempted. These are
single payload traces, not stable transport latency estimates.

### Cache and protocol decisions

* `if_state` is valid only for an answer the client still holds. Keys include
  snapshot identity, freshness, tool, arguments except `if_state`, server
  caps and format. The snapshot includes the stored graph revision as well
  as modification time and size. Focused calls use a 128-bit digest prefix
  in fixed-width decimal. The marker is opaque; preserve leading zeros.
  Never equate `unchanged` with a fresh worktree or a complete answer.
* Inventory consults live Cargo manifests, so it recomputes the page and
  includes its text in the validator. This sacrifices some repeat speed to
  avoid cache hits when only Cargo targets change. The caller `snapshot`
  is a separate, root-bound selection key. A held-open MCP session observed
  `summarize` moving from line 15 to 16 after an incremental update, even
  when presented with the old validator.
* Legacy `initialize` fixes the protocol dialect. OpenCode sends
  `ai.opencode/sessionID` and `progressToken` on individual calls. Treating
  every `_meta` object as modern negotiation broke calls **after** successful
  discovery. The server now accepts ordinary legacy metadata while rejecting
  conflicting protocol negotiation. The client relay records metadata keys
  rather than session IDs. In the two OpenCode probes both releases listed
  seven tools. Phase 4 rejected `kg_get_symbol` with “this session selected
  legacy mode with initialize”; Phase 5 returned `src/commit.rs:191` for
  `create_commit`. The [live trace](../benchmarks/kg_tokens/results/agents_phase_5.json)
  stores these probes separately under `smoke`.

## 3. Held-out correctness

The slide lacks the original prompts, exact input revision, baseline
manifests, model configuration and transcripts. [Rusty navigation v1](../benchmarks/kg_tokens/navigation_v1.json)
is a **new eight-task suite**, not a reproduction. Its expected declarations
were reviewed against the pinned source and its one explicit line-shift edit.
The CLI procedures and live agents answer the same location questions; the
agent chooses its own tools.

| Case | Source | Graph workflow | Saved | Check |
|---|---:|---:|---:|---|
| Re-exported `Repository` method | 49 | 23 | 26 (53.1%) | pass |
| Calls inside `assert_eq!` | 143 | 15 incomplete | — | **miss** |
| `discover` on the correct receiver | 101 | 16 | 85 (84.2%) | pass |
| Two closures inside `annotate` | 97 | 13 | 84 (86.6%) | pass |
| Three ambiguous `is_binary` declarations | 61 | 115 | −54 (−88.5%) | pass after retry |
| Regular-file branch of `Engine::apply_path` | 113 | 46 | 67 (59.3%) | pass |
| `parse_git_status` callers in engine | 106 | 47 | 59 (55.7%) | pass |
| Changed `summarize` declaration | 39 | 39 | 0 | pass |

**Seven of eight passed without a repair search.** The macro call sites
are token trees rather than ordinary call expressions in this parser. The
graph returned two unrelated stash callers and missed both tests. The
source repair brings the exchange to 158 tokens, 15 more than source alone.
There is no aggregate token win assigned to this miss. For macro-sensitive
questions, inspect the source even when the caller list looks complete.
The ambiguous query charges 93 tokens of diagnostics plus a 22-token exact
URI retry. The branch question charges a 25-token source check to establish
the destination before the 21-token call chain. A call edge alone cannot
identify the branch condition.

## 4. Live agents: more input despite smaller replies

[OpenCode trial log](../benchmarks/kg_tokens/results/agents_phase_5.json) ·
[Live and offline instructions](../benchmarks/kg_tokens/README.md#live-paired-sessions)

We ran OpenCode **v2.5.0** with `openai/gpt-6-luna` on the eight questions
above, twice per arm. Each pair used identical prompts, default model settings,
a seven-step limit and byte-identical indexed copies. Fresh processes and
sessions alternated which arm went first. Both arms could read, glob and
grep. Only the graph arm exposed the seven MCP tools. The shared prompt asks
the agent to try a graph query first when available, then use source to
resolve missing or ambiguous facts. It does not force concise arguments.
These are read-only declaration lookups; the experiment measures this
graph-first policy, not coding, editing or longer-lived sessions.

A correct response had to use a tool and give exactly the reviewed locations,
in order for the call chain. The one source-only failure listed the parser
itself and an unrelated line instead of the caller at `vcs_hook.rs:395`.
Graph-enabled agents used `grep` and `read` on both macro trials and recovered
both test declarations. A one-answer difference in this sample is too small
to establish a general accuracy advantage.

| Client-reported totals | All: graph off | All: graph on | Both correct: off | Both correct: on |
|---|---:|---:|---:|---:|
| Correct / attempts | 15/16 (93.8%) | 16/16 (100%) | 15/15 | 15/15 |
| Uncached input | 54,270 | 74,720 | 49,312 | 70,614 |
| Cache reads | 41,990 | 162,382 | 30,537 | 155,561 |
| Cache writes | 0 | 0 | 0 | 0 |
| Output | 1,396 | 1,747 | 1,211 | 1,624 |
| Reasoning counter | 0 | 0 | 0 | 0 |
| Tool calls (graph calls) | 41 (0) | 51 (24) | 36 (0) | 48 (23) |
| Tool errors / client retry events | 1 / 0 | 3 / 0 | 1 / 0 | 3 / 0 |
| Monetary cost per success | unknown | unknown | unknown | unknown |

The columns sum OpenCode `step_finish` counters, including follow-up turns.
Do not add the stdio trace totals to them. On equally successful pairs the
graph used **21,302 more uncached input tokens (+43.2%)**, **125,024 more
cache reads (+409.4%)** and **413 more output tokens (+34.1%)**. Including
the failed pair, uncached input increased by 20,450 (+37.7%). Prompt caching
at the provider could not be reset. OpenCode reported zero client cost
without a usable tariff; `cost_per_success: null` means unavailable, not free.
Retry events exclude any provider-internal retries; model attempts to fix
tool errors are included as ordinary turns.

| Matched answers only | Pairs | Uncached input off → on | Saved |
|---|---:|---:|---:|
| Re-export | 2 | 4,196 → 9,717 | −5,521 |
| Macro | 2 | 6,449 → 6,166 | 283 |
| Receiver | 2 | 6,418 → 17,575 | −11,157 |
| Closure | 2 | 8,154 → 7,546 | 608 |
| Ambiguity | 2 | 3,032 → 7,928 | −4,896 |
| Engine chain | 2 | 8,681 → 8,840 | −159 |
| Engine callers | 1 | 5,545 → 4,778 | 767 |
| Changed snapshot | 2 | 6,837 → 8,064 | −1,227 |

**Why did the agent spend more?** The first model step saw 1,474 extra
input tokens including cache reads in every graph-enabled pair, before
any tool returned an answer. Across all 16 graph sessions, 14 of the 24
graph calls requested an overview, ten in the detailed `compact` format.
The tool description encourages orientation first, even for a single
declaration. Agents also made 27 source calls. Three graph lookups failed
on ambiguity or invalid qualifiers. The trace shows these costs together;
it does not isolate the effect of any one schema, prompt or renderer.

**Release decision:** keep the focused views opt-in. For a known symbol,
start with `kg_get_symbol` and `view: "brief"`; use `inventory` when the task
actually needs repository orientation. Check source for macro calls and
branch semantics. The next experiment should compare a narrower tool catalog
and direct lookup instructions with the same prompts and scoring rules.
Neither the original slide's agent claim nor a billing reduction is supported
by this run.
