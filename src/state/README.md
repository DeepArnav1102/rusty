# `src/state/` — State, Locking, Atomic Writes & Crash Recovery

This module owns Rusty's repository state primitives: advisory locking, atomic file replacement, durable multi-file undo transactions, the reset operation journal and ledger, reference validation, revision parsing, and safe working-tree restoration.

## Module Map

| File | Responsibility |
|---|---|
| `repository.rs` | `Repository` handle resolving repo root and `.rusty/` metadata paths. |
| `lock.rs` | Advisory repository lock (`.rusty/lock`) with PID + timestamp and stale-lock reclamation. |
| `index.rs` | Atomic index serialization (`write_bytes_atomic`, `save_index_atomic`), SHA-256 checksums, and best-effort directory fsync on Unix. |
| `transaction.rs` | Undo journal (`transactions/active.json`) for multi-file VCS mutations (`commit`, `checkout`, `fetch`, `merge`, `rebase`). |
| `operation.rs` | Durable reset operation journal (`operations/active.json`), checksummed backups, rollback/roll-forward recovery, and append-only ledger (`ledger/operations.jsonl`). |
| `operation/preflight.rs` | Preflight safety checks before applying working-tree or index mutations. |
| `refs.rs` | Branch and remote-tracking ref validation, atomic ref updates, and `refs/recover/last-reset` records. |
| `revision.rs` | Shared revision resolver (`HEAD`, `HEAD^`, `HEAD~N`, branch names, remote refs, unique commit hash prefixes). |
| `roots.rs` | Reachable commit/root enumeration helpers. |
| `worktree.rs` | Safe working-tree path inspection, symlink/special-file rejection, blob writes, and cleanup. |

## Atomic Replacement vs. Multi-File Operations

- **Single-file atomic writes** (`index.rs`): writes to a temporary sibling file, flushes/syncs the file, renames it into place, and performs best-effort parent directory `fsync` on Unix. Used for index saves, branch creation, and config updates.
- **Undo transaction journal** (`transaction.rs`): used by `commit`, `checkout`, `fetch` ref publication, `merge`, and `rebase` while holding `.rusty/lock`. Immutable objects are written before the journal; mutable metadata/worktree targets record before-images in `.rusty/transactions/active.json`. Unlinking `active.json` commits the step. Run `rusty recover operation` to recover an interrupted step. Readers can observe different files at different stages of a multi-file step.

## Reset Operation Journal & Recovery

Reset can mutate the ref, the index, and the working tree in one invocation, so `operation.rs` implements a phased journal on top of atomic writes:

1. **Acquire lock** — `.rusty/lock` stores the holder's PID and timestamp; stale locks from dead processes are reclaimed.
2. **Plan** — compute every read, write, and delete before touching the working tree.
3. **Journal & backup** — write `.rusty/operations/active.json` (schema v1) and checksummed backups under `.rusty/operations/<operation-id>/backups/` (`files/...`, `index`, `last-reset`).
4. **Apply** — advance `OperationPhase` (`Prepared` → `WorktreeApplied` → `IndexApplied` → `Committed`) atomically after each phase.
5. **Finalize** — append a JSON line to `.rusty/ledger/operations.jsonl` (schema v1) and clear `active.json`.

If a prior `active.json` exists when a reset or recovery runs:

- **Rollback** runs when the phase has not passed `Committed` (`Prepared`, `WorktreeApplied`, `IndexApplied`).
- **Roll-forward** runs when the journal reached `Committed`.

Recovery verifies backup SHA-256 checksums before restoring files and refuses to overwrite files it cannot prove it owns.

## Revision & Ref Rules

- `ledger/refs.jsonl` stores `[unix_nanoseconds, event_text]` pairs. Symbolic HEAD events now end with the resolved `[commit_id]` or `[unborn]`. Older events are reconstructed from recorded branch updates and resets when available. `reflog.rs` merges these events with completed ref-moving resets and reset recovery. Unrelated branch changes do not consume `HEAD@{n}` positions. Lookup requires an existing commit object.

- Ref files under `refs/heads/` and `refs/remotes/origin/` contain a single lowercase 64-character SHA-256 hex digest.
- `HEAD` is either `ref: refs/heads/<branch>` or a detached commit hash.
- `revision.rs` resolves `HEAD`, `^` / `~N` ancestry modifiers, local branches, remote tracking branches (including non-`origin` remotes), and unambiguous commit hash prefixes.
