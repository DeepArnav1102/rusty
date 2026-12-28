# `benchmarks/` — Performance & Token Usage Suites

This directory contains automated, reproducible benchmark harnesses for Rusty's diff engine and code knowledge graph.

## Suites

| Suite | Location | Purpose |
|---|---|---|
| **Diff vs. Git** | [`diff/README.md`](diff/README.md) | Compares warm-cache wall time, peak RSS, and per-file `numstat` parity between `rusty diff` and `git diff` across 8 repository shapes. |
| **KG Token & Agent** | [`kg_tokens/README.md`](kg_tokens/README.md) | Measures real CLI (`o200k_base`) and MCP payload token usage, latency stages, and live paired agent sessions (`no_kg` vs. `with_kg`). |
| **Built-in Graph Bench** | [`../src/codegraph/README.md`](../src/codegraph/README.md#rusty-graph-bench-harness) | `rusty graph bench` synthetic regression suite (schema v4, F1–F8 invariants) and read-only whole-repository benchmark (`--repo`, schema v1). |
| **Criterion Microbenchmarks** | [`../kg/benches/`](../kg/benches/) | `indexing` and `query` Criterion workloads plus `phase8_memory` heap profiling. |

## Quick Commands

```bash
# 1. rusty diff vs git diff (after `cargo build --release`)
python3 benchmarks/diff/run_benchmark.py --repeats 7

# 2. All-tools CLI & MCP token comparison (requires tiktoken==0.14.0)
cargo build --release --locked --bin rusty
BENCH_TMPDIR="${TMPDIR:-/tmp}" python3 benchmarks/kg_tokens/all_tools_benchmark.py \
  --output "${TMPDIR:-/tmp}/rusty-benchmark.json"

# 3. Synthetic graph performance & regression gate
rusty graph bench --files 1000 --functions 3 --iterations 5 --warmup 2

# 4. Whole-repository graph latency & token benchmark
rusty graph bench --repo . --iterations 20 --warmup 5 --json > repo-bench.json
```

See also the root [`../BENCHMARK.md`](../BENCHMARK.md) summary and [`../PERFORMANCE_NEXT_STEPS.md`](../PERFORMANCE_NEXT_STEPS.md).
