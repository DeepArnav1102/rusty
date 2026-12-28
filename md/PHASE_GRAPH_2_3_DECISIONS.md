# Graph CLI retrieval: Phases 2 and 3

**Result: 575 tokens in seven commands.** Compared with the previous
[Phase 1 workflow](PHASE_GRAPH_0_1_DECISIONS.md), that saves **699 tokens
(54.9%)** per pass, while retaining every caller name. Compared with the
original 2,525-token graph workflow, it saves **1,950 tokens (77.2%)**.
These are CLI response tokens, not model billing, MCP payloads or total agent usage.

For navigation that only needs some test names, see the
[Phase 4 location and expansion comparison](PHASE_GRAPH_4_DECISIONS.md).
The full named answer remains the baseline when every name is required.

## What changed and why

Phase 1 made repository inventory and symbol lookup small. The other five
answers still cost 1,211 of 1,274 tokens. They repeated file paths, included
IDs and risk explanations even when the question asked for names, and
required two commands for a change involving two symbols. The new views
return names and locations directly. Existing formats remain available for
additional evidence.

### Two comparisons, different requirements

The original seven questions accepted **locations** for callers and impact.
Their reference totals are 4,434 raw source tokens and 1,274 Phase 1 graph
tokens. Against that raw reference, 575 saves **87.0%**. The 89.7% target
would require at most 456 tokens; the named result is 119 above it.

The new run checks **qualified names and declaration locations** as well.
The old `llm` impact report calls two different constructors `new`. We used
the existing `compact` impact reports for the before arm to recover both
scopes. That changes the graph baseline from 1,274 to **1,278**. The source
procedure now prints enclosing scopes and looks up the final neighborhood
declaration, increasing its cost from 4,434 to **4,518**. Neither change is
attributed to the implementation.

### Measured results: named questions

| Question | Raw source | Phase 1 | Phase 2 | Phase 3 | Saved vs named Phase 1 |
|---|---:|---:|---:|---:|---:|
| Inventory | 1,322 | 38 | 38 | 38 | 0 |
| `create_commit` signature | 26 | 25 | 25 | 25 | 0 |
| Direct callers | 1,729 | 624 | 334 | 334 | 290 (46.5%) |
| Outgoing neighborhood | 166 | 122 | 24 | 24 | 98 (80.3%) |
| Shortest call chain | 487 | 59 | 28 | 28 | 31 (52.5%) |
| Single-root impact | 325 | 160 | 160 | 61 | 99 (61.9%) |
| Combined impact | 463 | 250 | 250 | 65 | 185 (74.0%) |
| **Tokens** | **4,518** | **1,278** | **859** | **575** | **703 (55.0%)** |
| **Commands** | **25** | **8** | **8** | **7** | **1** |
| **Median suite time** | **256.64 ms** | **819.92 ms** | **813.03 ms** | **707.92 ms** | **112.00 ms** |

* **Phase 2** removed 419 tokens (32.8%) from the matched Phase 1 workflow.
  Its measured 859 differs from the plan's 835 because the two old impact
  answers cost 410 tokens with qualified names versus 386 with short names.
* **Phase 3** removed another 284 tokens (33.1%). Combined impact fell from
  two processes to one, and from 202.76 to 101.94 ms median. Most of the
  latency improvement came from avoiding a process and store open, not
  from printing fewer characters.
* The final result saves **87.3%** against unfiltered named source inspection.
  Filtering the same source evidence locally into the requested groups produced
  **575 tokens**, identical to the seven new responses. The graph ties that
  script on size and uses fewer discovery commands, but the source workflow
  was faster on this machine. The earlier 377-token filtered result omitted
  names and path locations required here.

## Phase 2: named relationships

Run these commands after indexing. Substitute `kg query` for `rusty graph query`
when using the standalone CLI.

```bash
rusty graph query callers create_commit
rusty graph query neighborhood validate_worktree_path --depth 2 --direction callees --edges calls --view named
rusty graph query callchain --from run_diff --to similarity_ratio --view named
```

**Direct callers.** `QueryEngine::direct_callers` performs a one-hop reverse
walk restricted to `CALLS`. General impact also follows type and inheritance
dependencies, so simply relabeling the old report would give incorrect
answers for some symbols. The query returns caller declarations, not every
call site or the root itself. All 39 source sites mapped to 21 distinct
definitions, including tests. For example, the first group is:

```text
src/codegraph/bench.rs:3174 CatchUpFixture::new,3257 MergeFixture::new
```

**Paths.** The ordinary neighborhood and shortest-path queries still decide
which edges to include. The shared renderer follows edge direction rather
than sorting by line. The actual responses on the pinned tree were:

```text
src/path_check.rs: validate_worktree_path:109 -> validate_rel_path:105 -> validate_ref_path:85
```

```text
src/diff/mod.rs: run_diff:50 -> build_diff:58 -> apply_renames:291 -> similarity_ratio:412
```

Only an untruncated, single-root outgoing chain of calls covering every
returned node and edge is collapsed. Branches, cycles, mixed kinds and
incoming traversals use explicit root and edge rows. `->` means a call;
other kinds keep their labels. Repeated long paths may get an `@N` legend
when a conservative path-component estimate covers its cost. This heuristic
avoids a runtime tokenizer dependency; exact savings on arbitrary paths vary.
Multiple shortest paths get numbered rows. A genuine no-path result remains
an error, distinct from a limit or an unanswered lookup.

## Phase 3: one impact query for several changes

```bash
rusty graph query impact load_text_lines --depth 2 --view named
rusty graph query impact load_text_lines normalize_ws --depth 2 --view named
rusty graph query impact load_text_lines normalize_ws --depth 2 --view named --risk
rusty graph query impact load_text_lines normalize_ws --depth 2 --format json
```

The second command returned:

```text
src/diff/mod.rs
direct:291 apply_renames,433 text_file
indirect:58 build_diff,573 tests::lazy_worktree_reads_detect_changes_and_pair_duplicate_hashes_in_order,592 tests::similarity_rename_pairs_edited_file,623 tests::similarity_rename_respects_threshold
```

The single-root result has only `apply_renames` in the direct group. Adding
`normalize_ws` brings in `text_file`; `build_diff` is reachable from both
roots and appears once. `--risk` adds the score and reasons for the union.
Use a full format instead of `--view named` for per-root evidence.

### Identity, limits and attribution

1. `QueryEngine::blast_radius_many` resolves every explicit input under
   one request budget and deduplicates canonical URIs in first-input order.
   A missing or ambiguous input fails the entire request. Use a qualified
   name or quoted URI for that position. `--all` and `--pick` retain their
   single-input meanings.
2. A multi-source breadth-first traversal over one store snapshot assigns
   each symbol its minimum distance to any root. Direct membership wins over
   indirect membership. Roots are excluded from their own union. Symbols
   sharing a name in different files are distinct.
3. The traversal caches incoming neighbors for explicit multi-root queries.
   A second origin reaching an already visited node still propagates to its
   dependents, subject to its own depth. Each adjacency list is read once.
   This costs extra memory for cached edges and `(symbol, root)` distances.
   A 100,000-step propagation budget bounds work on dense overlaps in addition
   to the existing request and graph limits.
4. Full JSON `report.roots` lists resolved roots. When there are attributed
   dependents, `report.attribution[dependent_uri]` maps zero-based root
   indices to shortest hop counts. For example, `{"0":1,"1":2}` means direct
   for the first root and indirect for the second. Detailed text also lists
   root indices and distances. Dashed diagram links show reachability, not
   necessarily individual calls. Named output intentionally merges this detail.

`--max-nodes` counts roots and dependents together. If the roots alone do
not fit, the query fails. A partial list is marked `[truncated]` or
`[truncated: byte limit]`; JSON reports traversal truncation separately.
Raise the appropriate cap within its hard limit or narrow the request.
Never interpret a partial result as proof that a caller is absent. Named
text is intended for navigation; use full JSON when stable URIs matter.

## Evidence and reproduction

The [runner instructions](../benchmarks/kg_tokens/README.md#reproduce-the-phase-23-named-comparison)
and [full trace](../benchmarks/kg_tokens/results/cli_phase_2_3.json) record the
commands, binary hashes, results and timing samples. The Phase 1 binary hash
matches the [previous run](../benchmarks/kg_tokens/results/cli_phase_0_1.json).
Phase 2 is the actual intermediate **command set** on the final binary,
using the existing impact commands. Phase 3 turns on both named impact
queries. All four arms matched on every question across one warm-up and 11
rotating-order timed passes. Each command's entire stdout was counted with
`tiktoken 0.14.0` / `o200k_base`. No repairs or extra pages were required.

The two verified archives of Rusty `b4c762980f9e2ea57a313cd9535697e3086dbc7f`
contained 196 files each. Only the graph copy was indexed (153 sources,
5,548 nodes, 14,451 edges; 4.45 s and 68.3 MiB, excluded from query timing).
It reported a worktree snapshot with `stale: true` and no Rusty HEAD, pending
paths, failures or excluded blobs. The same status was recorded after querying.

The integration tests cover duplicate names, ambiguity, duplicate root
aliases, overlapping and nested roots, depth and node caps, cycles, branches,
multiple shortest paths, disconnected symbols and exact JSON attribution.

```bash
cargo test --locked --test codegraph graph_query
cargo test --locked --manifest-path kg/Cargo.toml --bin kg --test focused_queries
```
