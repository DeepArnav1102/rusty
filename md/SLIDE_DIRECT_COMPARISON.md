# Direct screenshot comparison: historical MCP versus Phase 5

**What the comparison supports.** On Git revision
`70caadaf642ea77738d54d700e380db92dfffa95`, the historical server reproduces
**9 of the 10** Compact/LLM values printed in the screenshot's five
recoverable task rows with the screenshot's own `ceil(characters / 4)`
estimate. Its totals for those rows are **5,713 Compact and 4,271 LLM**
against the screenshot's **5,712 and 4,271**. The only difference is the
commit dry-run Compact cell: **973 measured vs 972 shown**. The five no-KG
baselines reproduce exactly.

That is a reproduction of the slide's **first-page arithmetic**, not proof
that the tasks completed, that the answers were complete, or that the slide's
89.7% represents total agent usage. Three rows had to be reconstructed from
the screenshot because their original manifests are absent. Truncated and
missing first-page evidence is charged separately below; two historical rows
never produce a complete verified answer in both formats.

## Inputs and accounting

* **Screenshot:** [`2026-12-23_14-38-04.png`](../2026-12-23_14-38-04.png).
* **Pinned input tree:** `70caadaf642ea77738d54d700e380db92dfffa95`, archive
  tree SHA-256
  `d09befac472ccda29b3bc405c292c2a7e269fceb3b029879bc0c2b97a4a163ab`.
  All three temporary extracts were hash-identical; only their own graph
  store was indexed. Both indexes report **123 files, 3,909 nodes and 9,750
  edges**.
* **Historical binary:** standalone `kg` built from that revision at
  `/tmp/opencode/direct-slide/build/debug/kg`, SHA-256
  `378004bb1c81c340c3b22480b81750425668482bd79af54af4a1a631286ebe5d`.
  It runs `kg mcp --log-level error --max-nodes 1000`, initialized with
  `kg index --path .`.
* **Current binary:** release `target/release/rusty`, SHA-256
  `2ff4e98c35cee6bc1563d445916f39e7b5f29a6072f60a3c2892f6578efbee23`.
  It runs `rusty graph mcp --max-nodes 1000`, initialized with
  `rusty init` and `rusty graph index`.
* **Raw evidence:** [`results/slide_v1.json`](../benchmarks/kg_tokens/results/slide_v1.json)
  stores the manifest, every JSON-RPC request and response, page cursors,
  charged source spans, checks and component counts. The manifest is
  [`slide_v1.json`](../benchmarks/kg_tokens/slide_v1.json); the runner is
  [`slide_benchmark.py`](../benchmarks/kg_tokens/slide_benchmark.py).

Four measures are kept separate:

1. **Screenshot estimator (`first_estimate`).** The historical
   `run_benchmark.py` formula, `ceil(UTF-8 characters / 4)`, applied to the
   first MCP reply plus the initial targeted source reads. These are the
   values compared to the screenshot's Compact/LLM columns. They are not
   tokenizer counts.
2. **Actual tokenizer counts (`o200k_base`).** `tiktoken 0.14.0`
   `encode_ordinary` counts of the same joined visible text. These are one
   recorded run and are not model input or billing. A state token containing
   a fresh index's hex identity changes its token count by a few tokens
   between runs; character/4 counts remain stable.
3. **Complete charged cost (`checked_*`).** All first and continuation MCP
   replies, initial targeted source ranges, and charged source follow-up reads
   needed to recover or verify requested evidence. Request/reply JSON-RPC
   envelope tokens are stored separately in `log[]`; the row totals count
   decoded visible text only, matching Phase 5's payload accounting.
   Discovery is separate: `initialize` was 48/48 request/response tokens on
   both servers; `tools/list` was 21/1,533 historical and 21/1,792 current.
4. **Live agent usage:** not measured here. No model, transcript, edit test,
   latency comparison or monetary cost is inferred. The frozen Phase 0–5
   evidence at `b4c762980f9e2ea57a313cd9535697e3086dbc7f` remains in its
   [Phase 5 decision record](PHASE_GRAPH_5_DECISIONS.md) and other linked
   benchmark files.

**What counts as complete evidence.** Each row checks required facts and
concrete graph declaration locations. A location missing from graph text can
be recovered only by an explicitly charged source follow-up containing that
line. Residual `[truncated]` is a correctness failure except for the overview's
requested `max_modules=20` cap, which is labelled `verified_explicit_cap`.
Such a row still requires its charged source follow-ups; it is not an
untruncated overview. Continuation requests use increasing `offset:` cursors.
There are **zero retries** in both arms; any failed RPC aborts the run rather
than being silently retried.

## Provenance: five recovered rows, three reconstructions

| Rows | Provenance | What is known | Limit |
|---|---|---|---|
| Repository overview, Reconcile neighborhood, Diff trees impact, Commit dry-run, Graph status JSON | Recovered from `benchmarks/kg_tokens/tasks.json` at `70caada` | Prompt, baseline files, original `kg query` command, and targeted ranges for dry-run/status. All five source baselines match the screenshot. | Original MCP calls, transcript and screenshot tokenizer are not in the repository. |
| Bugfix / validation, MCP tool extension, Multi-file diff impact | Reconstructed in `slide_v1.json` | Prompt, files, arguments, ranges and checks chosen to match the screenshot's description. Bugfix (`4,694`) and multi-file (`27,608`) char/4 source estimates happen to match the screenshot; MCP extension is `25,192` vs `25,290`. | Original prompts, exact file manifests, arguments and transcripts are unavailable. Matching sums do not establish provenance; no single additional tracked file gives 25,290. |

The overview's seven-file baseline includes `src/lib.rs`, which is absent at
`70caada`. Like the historical runner, the comparison skips that absent file;
that is why its baseline is **19,097**. The tracked
[`latest_offline.json`](../benchmarks/kg_tokens/results/latest_offline.json)
is from an earlier run and is not used as evidence of these MCP replies (for
example, it stores 1,157 for overview and 8,567 for reconcile, versus the
actual historical server's 1,168 and the screenshot's 2,933).

## First-page comparison against the screenshot

`Slide C/L` is the screenshot's Compact/LLM pair. `Historical first C/L` adds
the first MCP reply and initial targeted ranges using the screenshot formula.
The `o200k C/L` columns show actual tokenizer counts. Status is after charged
follow-ups, not after the first page alone.

### Recovered five rows

| Row | Slide no-KG | Slide C/L | Historical first C/L | Difference C/L | Historical first o200k C/L | Historical checked status C/L |
|---|---:|---:|---:|---:|---:|---|
| Repository overview | 19,097 | 1,168 / 624 | 1,168 / 624 | +0 / +0 | 1,465 / 812 | verified_explicit_cap / verified_explicit_cap |
| Reconcile neighborhood | 17,244 | 2,933 / 2,057 | 2,933 / 2,057 | +0 / +0 | 3,162 / 3,045 | truncated_incomplete / truncated_incomplete |
| Diff trees impact | 17,244 | 173 / 160 | 173 / 160 | +0 / +0 | 212 / 201 | verified_complete / verified_complete |
| Commit dry-run | 10,203 | 972 / 984 | 973 / 984 | +1 / +0 | 1,027 / 1,069 | verified_complete / verified_complete |
| Graph status JSON | 13,071 | 466 / 446 | 466 / 446 | +0 / +0 | 444 / 413 | verified_complete / verified_complete |
| **Total** | **76,859** | **5,712 / 4,271** | **5,713 / 4,271** | **+1 / 0** | **6,310 / 5,540** | — |

The dry-run and status first-page charges include their recovered targeted
source reads. For dry-run, the historical first reply is 440 (Compact) / 452
(LLM), the two ranges add 532, and the joined first charge is 973 / 984. For
status, the reply is 46 / 26, the ranges add 420, and the joined charge is
466 / 446. Both still omit required implementation facts until the charged
follow-up reads. Overview's first reply is truncated at the requested module
cap and omits the checked architecture facts until source follow-ups.

### All eight rows, including reconstructions

Legacy char/4 values; `first C/L` includes initial ranges, `checked C/L`
includes pages and source follow-ups.

| Row | Provenance | Slide no-KG | Measured no-KG | Slide C/L | Historical first C/L | Phase 5 first C/L | Historical checked C/L (status) | Phase 5 checked C/L (status) |
|---|---|---:|---:|---:|---:|---:|---|---|
| Repository overview | recovered | 19,097 | 19,097 | 1,168 / 624 | 1,168 / 624 | 1,178 / 633 | 1,529 / 984 (verified_explicit_cap) | 1,538 / 994 (verified_explicit_cap) |
| Reconcile neighborhood | recovered | 17,244 | 17,244 | 2,933 / 2,057 | 2,933 / 2,057 | 3,039 / 2,117 | 6,432 / 4,938 (truncated_incomplete) | 12,344 / 8,000 (verified_complete) |
| Diff trees impact | recovered | 17,244 | 17,244 | 173 / 160 | 173 / 160 | 194 / 181 | 173 / 160 (verified_complete) | 194 / 181 (verified_complete) |
| Commit dry-run | recovered | 10,203 | 10,203 | 972 / 984 | 973 / 984 | 994 / 1,006 | 1,466 / 1,478 (verified_complete) | 1,487 / 1,499 (verified_complete) |
| Graph status JSON | recovered | 13,071 | 13,071 | 466 / 446 | 466 / 446 | 488 / 467 | 827 / 807 (verified_complete) | 848 / 828 (verified_complete) |
| Bugfix / validation | reconstructed | 4,694 | 4,694 | 1,504 / 1,151 | 1,182 / 1,092 | 1,204 / 1,113 | 1,182 / 1,092 (verified_complete) | 1,204 / 1,113 (verified_complete) |
| MCP tool extension | reconstructed | 25,290 | 25,192 | 4,881 / 4,202 | 5,838 / 5,159 | 3,803 / 5,180 | 5,838 / 5,159 (truncated_incomplete / verified_complete) | 6,709 / 5,180 (verified_complete) |
| Multi-file diff impact | reconstructed | 27,608 | 27,608 | 4,049 / 4,274 | 2,801 / 2,991 | 4,161 / 4,360 | 3,297 / 3,487 (verified_complete) | 4,657 / 4,856 (verified_complete) |

The reconstructed rows do not reproduce the slide's Compact/LLM cells: their
original task inputs are unknown. Historical all-eight first totals are
**15,534 / 13,513** against its **134,353** measured source baseline
(88.44% / 89.94%); this is not a quality improvement over the slide because
the reconstructed rows and one baseline differ.

### Actual `o200k_base` counts per row

Each cell is first-page charge / complete checked charge. Source is the same
for both servers except `checked` source, which includes the 506-token source
follow-up for diff trees impact.

| Row | Source first / checked | Historical first C/L | Phase 5 first C/L | Historical checked C/L | Phase 5 checked C/L |
|---|---:|---:|---:|---:|---:|
| Repository overview | 16,143 / 16,143 | 1,465 / 812 | 1,486 / 832 | 1,817 / 1,164 | 1,838 / 1,184 |
| Reconcile neighborhood | 15,890 / 15,890 | 3,162 / 3,045 | 3,291 / 3,178 | 7,021 / 8,072 | 14,199 / 13,660 |
| Diff trees impact | 15,890 / 16,396 | 212 / 201 | 255 / 248 | 212 / 201 | 255 / 248 |
| Commit dry-run | 9,158 / 9,158 | 1,027 / 1,069 | 1,079 / 1,113 | 1,457 / 1,499 | 1,509 / 1,543 |
| Graph status JSON | 11,621 / 11,621 | 444 / 413 | 485 / 452 | 708 / 677 | 749 / 716 |
| Bugfix / validation | 4,110 / 4,110 | 1,079 / 1,054 | 1,124 / 1,100 | 1,079 / 1,054 | 1,124 / 1,100 |
| MCP tool extension | 21,913 / 21,913 | 5,997 / 7,453 | 3,759 / 7,496 | 5,997 / 7,453 | 7,417 / 7,496 |
| Multi-file diff impact | 24,150 / 24,150 | 3,451 / 4,071 | 5,158 / 5,799 | 3,890 / 4,510 | 5,597 / 6,238 |

## Where the extra charges go

All values below are legacy char/4 tokens in Compact / LLM order. Every
component also has an `_o200k` field in the saved JSON. The initial first
reply is charged inside `first`; ranges, continuation pages and source
follow-ups are added only when present. All rows have `retries: 0`.

| Arm | Row | Initial ranges | Continuation pages | Graph source follow-ups | First total | Checked total | Checked status |
|---|---|---:|---:|---:|---:|---:|---|
| Historical | Repository overview | — | — | 361 / 361 | 1,168 / 624 | 1,529 / 984 | explicit cap |
| Historical | Reconcile neighborhood | — | 3,499 / 2,881 | — | 2,933 / 2,057 | 6,432 / 4,938 | truncated |
| Historical | Commit dry-run | 532 / 532 | — | 493 / 493 | 973 / 984 | 1,466 / 1,478 | complete |
| Historical | Graph status JSON | 420 / 420 | — | 361 / 361 | 466 / 446 | 827 / 807 | complete |
| Historical | MCP tool extension | 1,745 / 1,745 | — | — | 5,838 / 5,159 | 5,838 / 5,159 | truncated (C) / complete (L) |
| Historical | Multi-file diff impact | — | — | 496 / 496 | 2,801 / 2,991 | 3,297 / 3,487 | complete |
| Phase 5 | Repository overview | — | — | 361 / 361 | 1,178 / 633 | 1,538 / 994 | explicit cap |
| Phase 5 | Reconcile neighborhood | — | 9,305 / 5,883 | — | 3,039 / 2,117 | 12,344 / 8,000 | complete |
| Phase 5 | Commit dry-run | 532 / 532 | — | 493 / 493 | 994 / 1,006 | 1,487 / 1,499 | complete |
| Phase 5 | Graph status JSON | 420 / 420 | — | 361 / 361 | 488 / 467 | 848 / 828 | complete |
| Phase 5 | MCP tool extension | 1,745 / 1,745 | 2,905 / — | — | 3,803 / 5,180 | 6,709 / 5,180 | complete |
| Phase 5 | Multi-file diff impact | — | — | 496 / 496 | 4,161 / 4,360 | 4,657 / 4,856 | complete |

Rows not listed add no range, continuation or graph follow-up charge. In
addition, the checked **source** baseline for Diff trees impact increases by
538 legacy / 506 `o200k` tokens to verify `src/codegraph/mod.rs:358`; this is
part of the source-charged all-eight checked total, not a graph response.

### Correctness findings hidden by the first-page numbers

* **Historical reconcile is not a complete answer.** Compact uses four pages
  (first reply 2,933, continuation 3,499; final page only 29 tokens) and LLM
  three pages (2,057 + 2,881). The last response still says `[truncated]` and
  has no next cursor. The legacy default traversal bound is 200 nodes; JSON
  records `truncated_incomplete`, not a passing result. Phase 5 reaches the
  requested bound, returns four Compact / three LLM pages with a clean final
  response, and passes all evidence checks at 12,344 / 8,000 legacy (14,199 /
  13,660 `o200k`). The larger cost is the price of the complete traversal.
* **Historical MCP extension Compact is unrecoverable in one response.**
  It ends with `[truncated: byte limit]` and offers no cursor. Its 5,838
  tokens are not a valid complete answer. Phase 5 pages it (2,058 first reply
  + 1,745 ranges = 3,803; one 2,905 continuation = 6,709) and verifies all
  facts. LLM was complete on both servers (5,159 historical vs 5,180 Phase 5).
* **First-page omissions need follow-up reads.** Historical dry-run and status
  lack implementation facts on the first page; multi-file lacks five facts and
  the `src/merge.rs:499` declaration. Charged follow-ups recover them. The
  multi-file repair is explicit in both arms: the `src/merge.rs:499-536`
  follow-up supplies the missing location and is charged in checked cost.
  Phase 5's reconstructed multi-file serializer also returns a larger first
  response (4,161 vs 2,801 Compact; 4,360 vs 2,991 LLM), so its complete cost
  rises by more than the follow-up alone.
* **Overview is verified only under its explicit cap.** Both servers truncate
  the 20-module overview. Charged source reads recover the six checked facts;
  both remain labelled `verified_explicit_cap` rather than a complete
  repository overview.
* **Truncated rows are excluded from checked savings.** Historical has only
  **6 of 8** rows with both formats complete. Its checked aggregate is over
  those six rows, not over the truncated costs. Phase 5 has **8 of 8** complete
  and verifies the recovered `src/merge.rs:499` location in multi-file.

## Aggregate comparisons

### Screenshot estimator (characters / 4)

| Comparison | Rows | Source | Compact | Saved | LLM | Saved |
|---|---:|---:|---:|---:|---:|---:|
| Screenshot, all eight | 8 | 134,451 | 16,146 | 87.99% | 13,898 | 89.66% |
| Screenshot, recovered five | 5 | 76,859 | 5,712 | 92.57% | 4,271 | 94.44% |
| Historical MCP first page, recovered five | 5 | 76,859 | 5,713 | 92.57% | 4,271 | 94.44% |
| Historical MCP first page, all eight | 8 | 134,353 | 15,534 | 88.44% | 13,513 | 89.94% |
| Historical MCP checked, complete six only | 6 | 92,455 | 8,474 | 90.83% | 8,008 | 91.34% |
| Phase 5 MCP first page, recovered five | 5 | 76,859 | 5,893 | 92.33% | 4,404 | 94.27% |
| Phase 5 MCP first page, all eight | 8 | 134,353 | 15,061 | 88.79% | 15,057 | 88.79% |
| Phase 5 MCP checked, complete eight | 8 | 134,891 | 28,981 | 78.52% | 22,651 | 83.21% |

### Measured `o200k_base` tokens

| Comparison | Rows | Source | Compact | Saved | LLM | Saved |
|---|---:|---:|---:|---:|---:|---:|
| Historical MCP first page, recovered five | 5 | 68,702 | 6,310 | 90.82% | 5,540 | 91.94% |
| Historical MCP first page, all eight | 8 | 118,875 | 16,837 | 85.84% | 18,118 | 84.76% |
| Historical MCP checked, complete six only | 6 | 81,578 | 9,163 | 88.77% | 9,105 | 88.84% |
| Phase 5 MCP first page, recovered five | 5 | 68,702 | 6,596 | 90.40% | 5,823 | 91.52% |
| Phase 5 MCP first page, all eight | 8 | 118,875 | 16,637 | 86.00% | 20,218 | 82.99% |
| Phase 5 MCP checked, complete eight | 8 | 119,381 | 32,688 | 72.62% | 32,185 | 73.04% |

The screenshot's 89.7% is the LLM cell of its own char/4 arithmetic on eight
reconstructed-or-displayed rows. It is **not** an exact tokenizer result and
does not include continuation pages, follow-up source reads or complete
answer verification. Actual `o200k_base` savings are lower on both servers.
On the six rows both historical and Phase 5 can verify completely, Phase 5's
checked cost is higher: 8,474 → 9,928 Compact and 8,008 → 9,471 LLM legacy
(9,163 → 11,072 and 9,105 → 11,029 `o200k`), mostly from the reconstructed
multi-file response plus the 64-character state header (about 21 tokens) on
every detailed response. Phase 5's first-page cost also adds that header to
every response; in legacy terms `impact_diff_trees` is +21 tokens in both
formats, while other differences are larger or negative because responses
also changed and reconstructed inputs differ.

## Decision

Publish the direct comparison as **“historical first-page arithmetic matches
the screenshot on nine of ten recovered cells; complete verified responses
cost more.”** Do not present the screenshot's 89.7%, the historical first-page
totals, or the Phase 5 all-eight subsequent pages as a single agent-billing
result. The defensible claims are:

1. The slide's arithmetic and five recoverable source baselines are
   reproducible; one reconstructed-row baseline and the three reconstructed
   row outputs are not exact reproductions.
2. The historical server agrees with the screenshot's first-page numbers for
   the recovered rows except one token in dry-run Compact, while still failing
   completeness through legacy caps/truncation.
3. Phase 5 returns complete, source-checked answers on all eight compared
   rows, but charges the full continuation and follow-up reads: 28,981 / 22,651
   legacy and 32,688 / 32,185 `o200k` against a 134,891 / 119,381 source
   baseline.
4. Tokenizer and payload evidence is distinct from live agent usage. No live
   model run, task completion claim or cost reduction follows from this trace.

Reproduce with the commands in
[`benchmarks/kg_tokens/README.md`](../benchmarks/kg_tokens/README.md#direct-slide-comparison).
