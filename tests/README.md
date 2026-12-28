# `tests/` — Integration & Verification Suites

This directory contains Rusty's end-to-end integration test suites. Tests use `tempfile` to create isolated repositories and stores so suites can run safely in parallel.

## Test Files

| File | Coverage |
|---|---|
| `cli.rs` | Binary parity and flag/alias equivalence between `rusty` and `rty`. |
| `codegraph.rs` | Graph config precedence, lifecycle hooks, panic containment, semantic merge pre-check, query caps, and `rusty graph` CLI behavior. |
| `diff.rs` | `rusty diff` algorithms, pathspec globs, ignore filtering, rename detection, JSON v2 schema, binary handling, and `--semantic` annotations. |
| `ignore.rs` | Layered `.rustyignore` / `.gitignore` rules, nested overrides, `check-ignore`, `status --ignored`, and `add --force`. |
| `phase0.rs`, `phase1.rs` | Core VCS object model, staging, commits, branches, merges, and phase-gated invariants. |
| `support/repo.rs` | Shared test repository fixture helpers. |

## Running Tests

### Rusty (both supported feature configurations)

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
