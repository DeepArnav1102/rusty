# `tests/` — Integration & Verification Suites

This directory contains Rusty's end-to-end integration test suites. Tests use `tempfile` to create isolated repositories and stores so suites can run safely in parallel.

## Test Files

| File | Coverage |
|---|---|
| `cli.rs` | Binary parity and flag/alias equivalence between `rusty` and `rty`. |
| `advanced.rs` | Interactive rebase plans and pauses, cherry-pick and revert recovery, annotated tags, stash options, retention, reachability and collection refusal. |
| `local_commands.rs` | Initialization recovery and bare boundaries, typed configuration, status, commit editing and signing, interactive staging and restore, bisect recovery, multi-source moves, cleanup, ignore queries and object storage. On Unix with GnuPG, signs and verifies using a disposable keyring. |
| `history.rs` | Plain log compatibility, limits, author/message/path filters, graph edges, merge ranges, detached HEAD, nested refs, tags and malformed inputs. |
| `revisions.rs` | Root discovery, batch resolution, short ID collisions, HEAD selectors, branch switches, legacy symbolic events, reset and recovery. |
| `conflict_recovery.rs` | Merge and rebase abort, skip, staged conflict markers, legacy pauses, and preservation of unrelated edits. |
| `worktree_safety.rs` | Repeated recursive cleaning, executable files across branch switches, mode-only edits, stash, restore, reset, merge and rebase. |
| `local_vcs.rs` | Cached removal scope and path safety, conflict deletion, branch naming and reflog events, executable-mode diffs across output formats. |
| `branches.rs` | Branch creation at revisions, show-current, rename/delete safety, both-parent merge detection, nested and qualified refs, detached checkout, atomic create-and-switch, empty path rejection, and preservation of staged contents and modes during path checkout. |
| `staging.rs` | Multi-path `add` and `rm`, tracked-only and repository-wide staging, previews, recursive deletion, force, path safety and conflict resolution. |
| `codegraph.rs` | Graph config precedence, lifecycle hooks, panic containment, semantic merge pre-check, query caps, and `rusty graph` CLI behavior. |
| `diff.rs` | `rusty diff` algorithms, pathspec globs, ignore filtering, rename detection, JSON v2 schema, binary handling, and `--semantic` annotations. |
| `ignore.rs` | Layered `.rustyignore` / `.gitignore` rules, nested overrides, `check-ignore`, `status --ignored`, and `add --force`. |
| `phase0.rs`, `phase1.rs` | Core VCS object model, staging, commits, branches, merges, and phase-gated invariants. |
| `support/repo.rs` | Shared test repository fixture helpers. |

## Running Tests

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
