# `tests/` — Integration & Verification Suites

This directory contains Rusty's end-to-end integration test suites. Tests use `tempfile` to create isolated repositories and stores so suites can run safely in parallel.

## Test Files

| File | Coverage |
|---|---|
| `cli.rs` | Binary parity and flag/alias equivalence between `rusty` and `rty`. |
| `operation_status.rs` | Run `cargo test --locked --offline --test operation_status --test conflict_recovery` for plain, short and JSON status, conflict exit codes, refusal safety, continuation, abort and bisect outcomes. |
| `advanced.rs` | Interactive rebase plans and pauses, cherry-pick and revert recovery, annotated tags, stash options, retention, reachability and collection refusal. |
| `merge_rewrite.rs` | Shared text merge behavior, conflict exit codes and recovery, merge previews and parentage, rebase JSON execution, cherry-pick authors and tag namespaces. |
| `navigation.rs` | Upstream configuration, local pull, previous and orphan branches, staged and working edits, file/directory transitions, corruption checks and conflict-side checkout. |
| `phase0/pull.rs` | Run `cargo test --locked --offline --test phase0 pull::` for explicit sources, cached and uncached previews, failed fetch, divergence, autostash recovery, merge and rebase conflicts, and graph availability. `codegraph.rs` also checks semantic policy overrides. |
| `remotes.rs` | Remote definitions, protected global settings, tracking refs, upstream rename/removal and ambiguous checkout. `phase0.rs` exercises named fetch, pruning, dry runs and pull over loopback HTTP. Interrupted ref transitions use the transaction unit tests. |
| `phase0/clone.rs` | Clone retry and cleanup, existing destinations, branch selection, empty remotes, no-checkout, shallow merge history, fetch recovery and integrity checks. Run `cargo test --locked --offline --lib --test phase0 clone::` to include publication collision coverage. |
| `phase0/auth.rs` | Loopback login and verification, denial and transport errors, account isolation, concurrent writes, legacy profiles, scoped logout, environment credentials, Unix file protection and Linux pseudo-terminal echo checks. |
| `phase0/push.rs` | Named branch and tag pushes, incremental negotiation, detached HEAD, previews, upstream publication, stale leases, deletion, server rejection and missing acknowledgments. Run `cargo test --locked --offline --lib --test phase0 push` to include upload batching and corruption checks. |
| `sequences.rs` | Commit ranges, mainline revert, no-commit mode, repeated conflict pauses, guarded rollback, rewritten merge parents and autostash recovery. |
| `tags_stash.rs` | Disposable GPG key signing and tamper checks on Unix with GnuPG, tag filtering and replacement, two-layer stash display, selected and staged saves and stash branches. Loopback HTTP tag transfer tests use the existing server fixture in `phase0.rs`. |
| `bisect_reflog.rs` | Real subprocess verdicts and stale results, skipped intervals, replay validation, dirty reset and stash, legacy sessions, branch selectors, reset history, expiry and GC-backed recovery. |
| `local_commands.rs` | Initialization recovery and bare boundaries, typed configuration, status, commit editing and signing, interactive staging and restore, bisect recovery, multi-source moves, cleanup, ignore queries and object storage. On Unix with GnuPG, signs and verifies using a disposable keyring. |
| `history.rs` | Plain log compatibility, limits, author/message/path filters, date ranges, JSON metadata, graph edges, merge ranges, detached HEAD, nested refs, tags and malformed inputs. |
| `diff_show.rs` | Shared diff/show rendering, root binary safety, exit/quiet codes, name/status modes, word diff, external diff, renames and parent selection. |
| `blame.rs` | Rename following, copy detection, whitespace-ignore and incremental blame output. |
| `grep.rs` | Literal and regex search, path/glob filters, cached/revision sources, context, counts, filenames-only and no-match exit code. |
| `inspection_recovery.rs` | Strict fsck diagnostics and hints, dangling flag, reset JSON execution, retained recovery snapshots, GC roots, history selection, optional index/worktree restoration and collision/checksum refusal. |
| `revisions.rs` | Root discovery, batch resolution, short ID collisions, HEAD selectors, branch switches, legacy symbolic events, reset and recovery. |
| `conflict_recovery.rs` | Merge and rebase abort, skip, staged conflict markers, legacy pauses, and preservation of unrelated edits. |
| `worktree_safety.rs` | Repeated recursive cleaning, executable files across branch switches, mode-only edits, stash, restore, reset, merge and rebase. |
| `local_vcs.rs` | Cached removal scope and path safety, conflict deletion, branch naming and reflog events, executable-mode diffs across output formats. |
| `branches.rs` | Branch creation at revisions, show-current, rename/delete safety, both-parent merge detection, nested and qualified refs, detached checkout, atomic create-and-switch, empty path rejection, and preservation of staged contents and modes during path checkout. |
| `staging.rs` | Multi-path `add` and `rm`, tracked-only and repository-wide staging, previews, recursive deletion, force, path safety and conflict resolution. |
| `codegraph.rs` | Graph config precedence, lifecycle hooks, panic containment, semantic merge pre-check, query caps, and `rusty graph` CLI behavior. |
| `codegraph/diagnostics.rs` | Run `cargo test --locked --offline --test codegraph -- diagnostics:: graph_maintenance` for graph integrity, stale coverage, backup selection, preview preservation, lock contention and recovery. Also run `diagnostics::` without default features for unavailable-build JSON. |
| `codegraph/snapshots.rs` | Run `cargo test --locked --offline --lib --test codegraph snapshots::` for worktree and revision indexing, isolated exports, format parity, corrupt objects, protected destinations and failed or competing writes. |
| `codegraph/paths.rs` | Run `cargo test --locked --offline --test codegraph -- paths:: graph_update_and_remove` for directory selection, ignores, symlinks, dry runs, forced updates and removal of deleted paths. The engine test `failed_edit_discards_staged_changes_and_keeps_previous_generation` checks rollback. |
| `codegraph/impact.rs` | Run `cargo test --locked --offline --test codegraph -- impact:: graph_query` for staged, committed and branch comparisons, skipped inputs, snapshot isolation and filtered paths. Run `cargo test --locked --offline --manifest-path kg/Cargo.toml --lib query::callchain::` for cycles, alternate paths and traversal limits. |
| `phase0/graph_settings.rs` | Disabled, unavailable and missing graph JSON; local and global config validation, round trips and path safety. `codegraph.rs` compares active counts against the engine and checks stale statistics. |
| `diff.rs` | `rusty diff` algorithms, pathspec globs, ignore filtering, rename detection, JSON v2 schema, binary handling, and `--semantic` annotations. |
| `ignore.rs` | Layered `.rustyignore` / `.gitignore` rules, nested overrides, `check-ignore`, `status --ignored`, and `add --force`. |
| `phase0.rs`, `phase1.rs` | Core VCS object model, staging, commits, branches, merges, and phase-gated invariants. |
| `support/repo.rs` | Shared test repository fixture helpers. |

## Running Tests

Run `cargo test --locked --offline --test codegraph graph_query_` to check symbol filters, overview formats, pagination, caller JSON and snapshot expansion.

### Rusty (both supported feature configurations)

Run these suites one at a time when sharing a Cargo target directory. Both launch `target/debug/rusty`, so a concurrent build can replace the binary with the other feature configuration during an integration test.

```bash
# Default build (with embedded knowledge graph)
cargo test --locked --no-fail-fast

# Minimal VCS-only build
cargo test --locked --no-fail-fast --no-default-features

# Specific integration suite or module
cargo test --lib
cargo test --test cli
cargo test --test diff
cargo test reset::tests
```

### Standalone `kg` crate & Criterion smoke checks

```bash
cargo test --locked --no-fail-fast --manifest-path kg/Cargo.toml
cargo test --locked --manifest-path kg/Cargo.toml --bench indexing --bench query
```

### Documented Examples & Upgrade Compatibility

```bash
cargo build --locked --bins
cargo build --locked --manifest-path kg/Cargo.toml --bin kg
python3 scripts/check_examples.py
```

See [`../RELEASE.md`](../RELEASE.md) for the full release verification matrix (Rust 1.88.0 + stable, `cargo audit`, `cargo deny`, and `scripts/check_upgrade.py`).
