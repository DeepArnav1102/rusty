# Benchmark: how many tokens does a knowledge graph save?

Across six CLI queries on this repository, KG LLM returned **1,592 tokens**, KG Compact returned **2,335**, and reading the selected source files without KG took **716,656**. The largest saving came from asking for specific facts rather than reading whole files. Changing the graph format from Compact to LLM saved a further **31.82%** across those six queries.

## What was measured

The [recorded run](benchmarks/kg_tokens/results/all_tools_v1.json) used an isolated copy of the working tree at `d4848d6`, **including uncommitted changes**. The runner initialized and indexed that copy, checked that no input files changed, and found no pending paths or indexing failures. The index contained **165 source files** (154 Rust, 11 Python), **5,792 nodes**, and **15,153 edges**.

For each task in the [manifest](benchmarks/kg_tokens/all_tools_manifest.json), the [runner](benchmarks/kg_tokens/all_tools_benchmark.py) measured three inputs a reader could receive:

| Arm | Text counted |
|---|---|
| Without KG | The full contents of the preselected answer-bearing files, joined with newlines. Repository-wide tasks use all 165 source files. File selection is assumed known; this is a whole-file baseline, not the cost of an optimized `rg` search. |
| KG LLM | CLI stdout or decoded MCP response text using the `llm` format where supported. “LLM” names a text format; no model was invoked. |
| KG Compact | The same query and limits, using the `compact` format where supported. CLI callers and MCP symbol/callers have fixed output formats; the two runs do not represent different renderings for those tools. |

## Query parameters

| Task | Input and limits | Without-KG files |
|---|---|---:|
| Overview | Full view, top 20 modules; the report also caps core types at 20 and entrypoints at 50. Inventory was measured separately. | 165 |
| Symbol | Definition and signature of `create_commit` | 1 |
| Neighborhood | Callees of `validate_worktree_path`, depth 2, at most 200 nodes | 1 |
| Callers | Direct callers of `create_commit`; CLI node limit 500, MCP result limit 100 | 9 |
| Impact | Dependents of `diff_trees`, depth 2, at most 200 nodes | 1 |
| Callchain | `run_diff` → `similarity_ratio`; at most 8 hops, one shortest path | 1 |
| Diff impact (MCP only) | `src/codegraph/changes.rs`, depth 1, at most 200 nodes | 3 |
| Export (CLI only) | Entire graph, no node or edge cap | 165 |

## Metrics and checks

- **Tokens** are measured with `tiktoken 0.14.0`, `o200k_base`, using `encode_ordinary`. MCP counts include the visible state header, whose token count can vary between runs. The server node ceiling was 1,000; the default response budget was 4,096 *estimated* tokens. That budget is not the tokenizer used for scoring.
- **Token savings (%)** = `100 × (without-KG tokens − KG tokens) / without-KG tokens`. Negative savings mean the graph used more tokens. Suite percentages use **sums of task tokens**, not averages of percentages. A file read for two separate tasks is charged twice.
- **Correctness** is checked against manifest evidence, such as declaration locations and the expected set of 21 callers. All measured MCP replies fit on one page. The full overview passed its required-fact checks but ended in `[truncated]` in both formats; LLM also omits Compact’s core-type section. Its lower token count does not buy identical detail. The targeted tasks exclude this capped overview.
- **Accounting boundary:** these are visible payload sizes. They exclude prompts, model outputs, index construction, requests, and protocol envelopes. MCP discovery separately used 71 request and 1,840 response tokens per server session. The results do not measure billed agent usage or latency.

To repeat the measurement on the current working tree, build `cargo build --release --locked --bin rusty`, install `tiktoken==0.14.0` in your Python environment, then run:

```sh
BENCH_TMPDIR="${TMPDIR:-/tmp}" python benchmarks/kg_tokens/all_tools_benchmark.py \
  --output "${TMPDIR:-/tmp}/rusty-benchmark.json"
```

## Final comparison

Each row compares the same task against whole-file reads. Both overview rows use the capped full view; inventory is an alternate view of the same command or tool. Totals use the sum of tokens within each interface.

| Command or tool | Without KG tokens | KG LLM tokens | LLM savings | KG Compact tokens | Compact savings |
|---|---:|---:|---:|---:|---:|
| `graph query overview` | 610,290 | 930 | 99.85% | 1,605 | 99.74% |
| `graph query symbol` | 2,487 | 25 | 98.99% | 25 | 98.99% |
| `graph query neighborhood` | 3,006 | 110 | 96.34% | 115 | 96.17% |
| `graph query callers` | 92,714 | 334 | 99.64% | 334 | 99.64% |
| `graph query impact` | 2,608 | 134 | 94.86% | 150 | 94.25% |
| `graph query callchain` | 5,551 | 59 | 98.94% | 106 | 98.09% |
| **CLI total (6)** | 716,656 | 1,592 | 99.78% | 2,335 | 99.67% |
| `kg_get_overview` | 610,290 | 976 | 99.84% | 1,645 | 99.73% |
| `kg_get_symbol` | 2,487 | 116 | 95.34% | 112 | 95.50% |
| `kg_query_neighborhood` | 3,006 | 158 | 94.74% | 157 | 94.78% |
| `kg_find_callers` | 92,714 | 534 | 99.42% | 541 | 99.42% |
| `kg_blast_radius` | 2,608 | 184 | 92.94% | 193 | 92.60% |
| `kg_callchain` | 5,551 | 105 | 98.11% | 153 | 97.24% |
| `kg_diff_impact` | 21,967 | 542 | 97.53% | 571 | 97.40% |
| **MCP total (7)** | 738,623 | 2,615 | 99.65% | 3,372 | 99.54% |

**Verdict:** LLM used fewer tokens overall on both interfaces. For the callchain alone, the CLI returned 59 LLM tokens or 106 Compact tokens, compared with 5,551 tokens for the source file.
