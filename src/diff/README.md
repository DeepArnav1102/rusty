# `src/diff/` — Diff Engine, Algorithms, Renderers & Semantic Diff

This module implements `rusty diff`: revision and tree resolution, ignore-aware working-tree scanning, parallel per-file line diffing with memory-mapped blob reads, rename detection, multiple renderers, and optional knowledge-graph annotations.

## Module Map

| File | Responsibility |
|---|---|
| `mod.rs` | Top-level `run_diff` and `build_diff` orchestrator, pathspec glob matching, parallel Rayon diffing. |
| `changeset.rs` | Resolves `HEAD`, `index`, `worktree`, `tree:<64-hex-id>`, and arbitrary revisions via `src/state/revision.rs`; computes changed path pairs. |
| `differ.rs` | Line-level diff algorithms (`myers`, `patience`, `histogram`, `minimal`, `auto`), context window merging, whitespace normalization, and rename similarity scoring. |
| `ir.rs` | Intermediate representation (`Diff`, `FileDiff`, `FileStatus`, hunks, and `DIFF_SCHEMA_VERSION = 2`). |
| `binary.rs` | Full-buffer binary detection (NUL byte or invalid UTF-8) and size/hash summaries. |
| `renderer.rs` | Output renderers: `unified`, `side-by-side` (grapheme-aware column truncation), `json` (schema v2), `stat`, and `numstat`. |
| `semantic.rs` | `--semantic` integration: extracts changed definitions from compared bytes and queries `kg` for caller impact when the committed graph matches the old tree. |

## Revisions, Pathspecs & Ignore Rules

- **Defaults:** `rusty diff` compares `HEAD` → `worktree` (including non-ignored untracked files); `rusty diff --cached` compares `HEAD` → `index`.
- **Executable changes:** modes are `100644` (ordinary) or `100755` (executable), based on the tracked execute bit. A mode-only change produces `old mode` and `new mode` headers with no hunks, even under `-w`. `--stat` shows the transition and `--numstat` reports zero added and deleted lines.
- **Explicit sides:** `rusty diff <a> <b>` accepts revisions, `tree:<64-hex-id>`, `index`, or `worktree`.
- **Pathspecs (`-- <path>...`):** literal paths match a file or whole directory component (`src` matches `src/lib.rs`, never `src2/lib.rs`). Quoted globs use `/` separators (`*` within one component, `**` across directories). Either side of a detected rename can match.
- **Ignore behavior:** worktree diffs use `IgnoreConfig` and `IgnoreEngine::discover` for untracked paths while preserving tracked files in `HEAD` or `index` even inside ignored directories.

## Algorithms & Options

| Option | Behavior |
|---|---|
| `--algorithm <alg>` (`-a`) | `myers` (default), `patience`, `histogram`, `minimal`, or `auto` (`patience` for source files, `myers` otherwise). |
| `--minimal` (`-m`) | Requests the smallest edit script (slower). |
| `-u <N>` / `--context <N>` | Context lines per hunk (default `3`); overlapping/touching edit windows merge automatically. |
| `--find-renames` (`-M`) | Pairs byte-identical blobs first, then falls back to line similarity across added/deleted files. |
| `--rename-similarity <0..=100>` (`-r`) | Similarity threshold (default `50`; `0` selects exact hash matches only). |
| `--ignore-whitespace` (`-w`) | Omits whitespace-only changes while keeping line terminator fidelity. |
| `--semantic` (`-S`) | Annotates changed definitions and caller impact (requires the `knowledge-graph` feature). |

## Line Endings, Binary Files & JSON Schema v2

- **Binary detection:** checks the full buffer on either side for NUL bytes or invalid UTF-8. Binary files retain their actual operation (`Added`, `Modified`, `Deleted`, `Renamed`) in `files[].status` and populate a non-null `binary` summary with sizes and hashes.
- **Line endings:** inclusive LF splitting preserves whether each line ended with LF (`terminated: true` in JSON, `\ No newline at end of file` in unified patches). CR in CRLF remains in `content`.
- **JSON v2 migration:** check `binary != null` rather than comparing `status` to `"Binary"`, and append `\n` to `hunks[].lines[].content` only when `terminated` is `true`.
- **Modes in JSON v2:** `files[].old_mode` and `files[].new_mode` are optional strings. Both appear when executability changes. Added files have only `new_mode`, deleted files only `old_mode`. Unchanged modes are omitted.

## Semantic Diff (`--semantic`)

Definition changes are parsed directly from the compared file bytes. Caller impact is attached when a fresh committed graph matches the old tree hash, and `@@` hunk headers include the owning definition name. In `--json` output, semantic annotations appear under `files[].semantic`.

See [the diff manual testing guide](DIFF_MANUAL_TESTING.md) for contract checks and edge-case tests.
