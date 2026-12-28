# `src/reset/` — Plan-Oriented Reset & Undo

This module implements `rusty reset` and `rusty recover reset` using an explicit, plan-first safety model.

## Module Map

| File | Responsibility |
|---|---|
| `mod.rs` | Destination flag resolution (`resolve_destinations`), Git-compatible aliases (`--soft`, `--mixed`, `--hard`), and command orchestration. |
| `plan.rs` | Builds `ResetPlan` (`ResetDestinations`, `ResetRequest`, `ChangeKind`) comparing `HEAD`, index, and working tree against the target commit. |
| `validate.rs` | Safety checks (`validate_request`, `validate_plan`, `plan_has_destructive_warnings`), detecting conflicting, symlinked, or metadata paths before mutation. |
| `apply.rs` | Executes the validated plan through `src/state/operation.rs` with locking, checksummed backups, and phased journaling. |
| `recover.rs` | Implements `rusty recover reset` using `.rusty/refs/recover/last-reset` to inspect or restore the ref moved by the most recent completed reset. |

## The Three-Lever Model

Unlike Git, Rusty **rejects** `rusty reset <target>` without an explicit destination. There is no implicit mixed mode so `reset` never guesses how much state to discard.

| Explicit Flag(s) | Git Alias | Effect |
|---|---|---|
| `--move-ref` | `--soft` | Move the current branch ref (or detached `HEAD`) to `<target>`. |
| `--move-ref --index` | `--mixed` | Move the ref and update `.rusty/index` to the target tree. |
| `--move-ref --index --worktree` | `--hard` | Move the ref, update the index, and restore working-tree files. |
| `--index -- <paths>` | — | Path-limited index reset (must not combine with `--move-ref`). |
| `--worktree -- <paths>` | — | Path-limited worktree restore. |

Compatibility aliases (`--soft`, `--mixed`, `--hard`) cannot be combined with each other or with explicit destination flags (`--move-ref`, `--index`, `--worktree`).

## Planning, Confirmation & Recovery

- `--dry-run` (`-n`): prints the computed `ResetPlan` and safety checks without mutating anything.
- `--json` (`-j`): emits the plan as JSON and exits.
- `--yes` (`-y`): skips interactive confirmation prompts for destructive changes (non-interactive runs without `--yes` refuse destructive plans).
- `-- <paths>`: restricts `--index` and/or `--worktree` changes to literal repo-relative paths.
- **Undo:** `rusty recover reset [--dry-run] [--json] [--yes]` inspects or restores the previous ref saved in `.rusty/refs/recover/last-reset`.

## Target Syntax

Accepts any revision supported by [`src/state/revision.rs`](../state/README.md): branch names, full or unique prefix commit hashes, `HEAD`, `HEAD^`, `HEAD~N`, and remote refs such as `origin/main`.
