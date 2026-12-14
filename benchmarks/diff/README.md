# `rusty diff` vs `git diff` benchmark suite

Compares wall-clock time, peak memory, and per-file line-count parity between
`rusty diff` and `git diff` on repositories of different shapes.

The runner builds each scenario twice — once under Rusty and once under Git —
in an isolated temporary directory, commits a baseline, applies the same
mutation, and then times a warm-cache diff. Graph updates are disabled
(`RUSTY_KG=0`) so the measurement covers the diff pipeline rather than the
knowledge-graph hook.

## Quick start

```bash
# Release builds are the only meaningful measurement; debug is 10–30× slower.
cargo build --release

python3 benchmarks/diff/run_benchmark.py
```

Useful flags:

```bash
# One scenario, ten timed runs per tool
python3 benchmarks/diff/run_benchmark.py --only many-unchanged --repeats 10

# Compare a specific build, keep the generated repositories for inspection
python3 benchmarks/diff/run_benchmark.py \
    --rusty target/release/rusty --git /usr/bin/git --keep

# Write the JSON summary somewhere else
python3 benchmarks/diff/run_benchmark.py --json-out /tmp/rusty-diff.json
```

The default JSON summary is written to `benchmarks/diff/results/latest.json`
(ignored by git).

## Scenarios

| Scenario | Shape | What it stresses |
|---|---|---|
| `small-worktree` | 40 files × 80 lines, 4 edited | Normal interactive use; process startup and small-repo scan |
| `many-unchanged` | 1,500 files between two commits, 8 edited | Hash-gated changed-path discovery; only changed blobs are read |
| `single-large-file` | one 60k-line file, 120 edited lines | Line-diff algorithm throughput and mmap blob reads |
| `rename-heavy` | 120 files, 30 renamed with a small edit | Rename similarity detection (`--find-renames` / `git diff -M`) |
| `mixed-commit-range` | 300 files between commits, edits + add + delete | Commit-to-commit tree diff without touching the worktree |

## Method

1. Write deterministic synthetic source files (`src/file_NNNNN.rs`).
2. Create the baseline commit under the selected VCS.
3. For commit-range scenarios, mark the baseline with a `base` branch, mutate,
   then commit again; the measured command is `diff base HEAD`.
4. For worktree scenarios, mutate files without committing and diff against
   `HEAD`.
5. Run one warm-up invocation, then `--repeats` timed invocations and report
   the **median** wall time.
6. Measure peak RSS once per tool with `/usr/bin/time -f %M` when available.
7. For non-rename scenarios, compare `--numstat` output line-by-line.

A speedup greater than `1.00x` means Rusty was faster. Memory figures are the
maximum resident set size of the child process, not the parent shell.

## Reading the results

The suite measures warm-cache wall time. It does **not** drop the OS page cache
(that requires root), so cold-start storage latency is not represented. Run it
on an idle machine and compare medians, not single runs.

`numstat` parity is a correctness smoke test, not a formatting comparison:
Rusty intentionally emits a stable JSON schema and its own side-by-side layout
instead of byte-for-byte `git diff` text.

## Latest local run

Measured 2026-12-12 on a **two-core AMD A9-9420** laptop APU, `release`
profile, warm cache, `RUSTY_KG=0`, five timed runs per tool (`git 2.56.1`).
Peak-RSS columns are omitted because `/usr/bin/time` was not installed.

```text
scenario                    rusty       git  speedup  parity
-----------------------------------------------------------
small-worktree              5.1 ms     3.7 ms    0.72x    yes
many-unchanged             10.8 ms     4.8 ms    0.44x    n/a
single-large-file          64.4 ms    53.3 ms    0.83x    yes
rename-heavy               10.4 ms     6.0 ms    0.58x    n/a
mixed-commit-range          6.0 ms     5.1 ms    0.85x    n/a
```

These are honest baseline numbers, not a claim that Rusty is faster on every
axis. Git's C `xdiff` is extremely optimized, and on a two-core host most of
these synthetic diffs are dominated by process startup and one file's edit
script. Rusty's advantages in this phase are architectural: a reusable IR,
stable JSON, built-in side-by-side output, and the `kg` semantic layer. The
per-file Rayon parallelism needs more cores (and more changed files) before it
shows a wall-time win. The `single-large-file` case improved from **297 ms to
64 ms** after the Myers trace was reduced from `O(D · (N + M))` to `O(D²)`
cells; it is included to keep that regression visible.
