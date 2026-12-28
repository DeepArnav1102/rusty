# `scripts/` — CI & Release Verification Scripts

Automation scripts used by [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) and [`../RELEASE.md`](../RELEASE.md) to validate documented examples and cross-version repository compatibility.

## Scripts

| Script | Purpose |
|---|---|
| `check_examples.py` | Extracts and executes the Bash quick-start blocks from `README.md` (`## Quick Start`), `kg/README.md` (`## Quick start`), and `src/diff/DIFF_MANUAL_TESTING.md`, asserting expected repository and graph outputs in an isolated temp directory. |
| `check_upgrade.py` | Creates a repository, binary content, graph, and distinct staged/unstaged changes using a `previous` Rusty binary, then verifies that the `candidate` binary reads the old graph, passes `fsck --strict` and `graph verify`, commits only staged changes, and preserves ancestry. |

## Usage

```bash
# Build current binaries and verify documented examples
cargo build --locked --bins
cargo build --locked --manifest-path kg/Cargo.toml --bin kg
python3 scripts/check_examples.py

# Verify upgrade compatibility against a previous release binary
python3 scripts/check_upgrade.py /path/to/previous/rusty target/release/rusty
```
