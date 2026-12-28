<div align="center">

<img src="./Rusty%20Speed%20Crab%20Logo.png" alt="Rusty the speed crab" width="280" />

# Rusty

### A content-addressed, crash-safe distributed VCS with a built-in code knowledge graph — written in Rust.

**Git-like version control · Semantic code intelligence · Read-only MCP server**

[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust&style=flat-square)](https://www.rust-lang.org/)
[![MSRV](https://img.shields.io/badge/MSRV-1.88-blue?style=flat-square)](https://www.rust-lang.org/)
[![License: Permission required](https://img.shields.io/badge/License-Permission%20required-orange.svg?style=flat-square)](./LICENSE)
[![Storage](https://img.shields.io/badge/Graph-redb-9cf?style=flat-square)](https://github.com/cberner/redb)
[![MCP](https://img.shields.io/badge/MCP-stdio%20%2F%20JSON--RPC-ff69b4?style=flat-square)](https://modelcontextprotocol.io/)
[![Platform](https://img.shields.io/badge/Platform-Linux%20%7C%20macOS%20%7C%20Windows-lightgrey?style=flat-square)](#installation)

[Why Rusty](#why-rusty) · [Installation](#installation) · [Quick Start](#quick-start) · [Usage Guide](#usage-guide) · [Documentation Map](#documentation-map) · [Contributing](#contributing) · [License](#license)

</div>

---

## Why Rusty

**Rusty** is a distributed version control system built from scratch in Rust around three ideas: **inspectable history**, **explicit crash safety**, and **built-in semantic code intelligence**.

- **Inspectable, content-addressed VCS:** Blobs, trees, commits, and refs are stored under `.rusty/` using SHA-256 content addressing and readable JSON manifests. Run `rusty` or its short alias `rty` from any repository.
- **Safety without guesswork:** Atomic file replacement, advisory locks, durable operation journals, checksummed backups, `rusty fsck`, and explicit three-lever `rusty reset` protect your working tree and history.
- **Embedded Code Knowledge Graph (`kg`):** Automatically parses **Rust**, **Python**, **TypeScript/TSX**, and **Go** with Tree-sitter into an embedded `redb` graph under `.rusty/kg/`. Query callers, call chains, and blast radius in milliseconds, run semantic merge pre-checks, or expose the graph to AI agents over a read-only stdio **MCP** server — with no daemon and no external database.

> **Design center:** correctness over cleverness, explainability over compression, and semantic context over raw line diffs.
> The knowledge graph is strictly **derived state** — if you disable it (`--no-graph` or `--no-default-features`), core version control continues unaffected.

---

## Installation

### Requirements

| Requirement | Notes |
|---|---|
| **Rust 1.88+** (2024 edition) | Required toolchain (`rust-version = "1.88"`). |
| **Cargo** | Builds and installs `rusty`, `rty`, and `kg`. |
| **C compiler** (`cc`, `gcc`, or `clang`) | Compiles native Tree-sitter grammars in the default build. |

> [!NOTE]
> Linux x86-64 is continuously verified in [CI](.github/workflows/ci.yml); macOS and Windows are best effort. Obtain [written permission](#license) before using or distributing Rusty under the current license terms.

### Install from source

```bash
git clone https://github.com/DeepArnav1102/rusty.git
cd rusty
cargo install --path . --locked
```

Cargo installs both **`rusty`** and **`rty`** into `~/.cargo/bin`. If neither command is found, add `~/.cargo/bin` to your `PATH`. To upgrade an existing install, re-run with `--force`.

### Optional builds

```bash
# Minimal VCS-only build (excludes Tree-sitter parsers and embedded knowledge graph)
cargo install --path . --locked --no-default-features

# Standalone `kg` engine binary (for graph-only workflows, benchmarks, and MCP)
cargo install --path kg --locked
```

### Verify installation

```bash
rusty --version
rty --version
rusty graph --help
```

---

## Quick Start

Create a repository, commit Rust code, query its knowledge graph, merge a branch, and export a Mermaid diagram:

```bash
# 1. Create a repository
mkdir demo && cd demo
rusty init

# 2. Write some code
cat > greet.rs <<'EOF'
pub fn hello(name: &str) -> String {
    format!("Hello, {name}!")
}

pub fn main() {
    println!("{}", hello("Rusty"));
}
EOF

# 3. Stage and commit
rusty add greet.rs
rusty status
rusty commit -m "Add greeting"

# 4. Inspect history and the graph
rusty log
rusty graph status --stats
rusty graph query overview
rusty graph query neighborhood hello
rusty graph query impact hello

# 5. Branch and merge
rusty branch feature/greeting
rusty checkout feature/greeting
sed -i 's/Hello/Hi/' greet.rs
rusty add greet.rs
rusty commit -m "Use a shorter greeting"
rusty checkout main
rusty merge feature/greeting

# 6. Export the graph
rusty graph export --format mermaid > graph.mmd
```

### Next steps

- **Connect an AI coding agent via MCP:** run `rusty graph mcp` inside your repository, or point your MCP client to `["rusty", "graph", "mcp"]`. See [MCP configuration](kg/src/mcp/README.md#client-configuration).
- **Sync with a remote server:**

  ```bash
  rusty remote add origin http://localhost:3000/repos/alice/demo
  rusty login --server http://localhost:3000
  rusty push
  rusty pull
  rusty clone http://localhost:3000/repos/alice/demo demo-copy
  ```

---

## Usage Guide

Every command works identically with `rusty` or `rty`. Pass `-g` / `--no-graph` globally to skip knowledge-graph updates for a single invocation, and run `rusty <command> --help` for full options.

### Core VCS Workflow

| Task | Command |
|---|---|
| Initialize a repository | `rusty init` |
| Inspect working tree & staging | `rusty status` / `rusty status --ignored` |
| Stage files or deletions | `rusty add <path>` / `rusty add .` / `rusty add -f <ignored>` |
| Remove or unstage files | `rusty rm <path>` / `rusty rm --cached <path>` |
| Commit staged changes | `rusty commit -m "Message"` (`-a`, `--amend`, `--allow-empty`) |
| View history & inspect commits | `rusty log [-n N] [--oneline] [--all]` / `rusty show [<rev>]` / `rusty rev-parse <rev>` |
| Compare changes | `rusty diff` / `rusty diff --cached` / `rusty diff --semantic` |
| Inspect line authorship | `rusty blame -L 10,25 <file>` |
| Audit repository integrity | `rusty fsck` / `rusty fsck --strict` |

### Branching, Merging, Stash & Recovery

| Task | Command |
|---|---|
| List, create, delete, or rename branches | `rusty branch [-a]` / `<name> [<start>]` / `-d <name>` / `-m <new>` / `--show-current` |
| Manage tags | `rusty tag` / `rusty tag <name> [<rev>]` / `rusty tag -d <name>` |
| Switch branches, detach, or restore paths | `rusty checkout <branch\|rev>` / `-b <new>` / `-- <paths...>` |
| Merge or cherry-pick commits | `rusty merge <branch>` / `rusty cherry-pick <commit>` |
| Save & restore dirty changes | `rusty stash` / `rusty stash pop` / `rusty stash list` |
| Replay commits on a new base | `rusty rebase <upstream> --dry-run` / `rusty rebase <upstream>` |
| Reset explicitly (preview first) | `rusty reset --mixed HEAD~1 --dry-run` / `--soft` / `--hard` |
| Undo the last ref-moving reset | `rusty recover reset --dry-run` |

### Remotes & Accounts

| Task | Command |
|---|---|
| Authenticate (interactive or CI) | `rusty login [-s <url>]` / `rusty login -s <url> -e <email> --token-stdin` |
| Inspect or remove account login | `rusty whoami [--json]` / `rusty logout [-s <url> \| --all]` |
| Manage remotes | `rusty remote [-v]` / `add` / `set-url` / `rename` / `remove` / `show` |
| Sync & clone | `rusty fetch [remote]` / `rusty push [remote] [branch] [-u] [-a] [-n]` / `rusty pull [--rebase \| --ff-only]` / `rusty clone <url> [-b <branch>] [--no-checkout]` |

### Knowledge Graph & AI Context

| Task | Command |
|---|---|
| Check graph health & counts | `rusty graph status --stats` |
| Rebuild or repair the graph | `rusty graph rebuild` / `rusty graph verify` |
| Summarize codebase architecture | `rusty graph query overview` / `--view inventory` |
| Look up a symbol | `rusty graph query symbol <name>` |
| Find direct callers | `rusty graph query callers <name>` |
| Explore N-hop relationships | `rusty graph query neighborhood <name> --depth 2` |
| Analyze change blast radius | `rusty graph query impact <name>` |
| Trace shortest call paths | `rusty graph query callchain --from <A> --to <B>` |
| Export graph diagrams/data | `rusty graph export --format mermaid` (`json`, `dot`, `markdown`, `compact`) |
| Start read-only MCP server | `rusty graph mcp` |

---

## Documentation Map

Technical specifications, internal architectures, protocol contracts, and benchmarks live inside the folder that owns them:

| Folder | What's Documented |
|---|---|
| [`src/`](src/README.md) | Core VCS architecture, `.rusty/` anatomy, SHA-256/JSON object model, full CLI flag shortcuts, merging, remote REST sync protocol, security boundaries, and contributor reading order |
| [`src/state/`](src/state/README.md) | Advisory locking, atomic writes, undo transactions, reset operation journal, rollback/roll-forward recovery, and revision parsing |
| [`src/reset/`](src/reset/README.md) | Plan-first three-lever reset model (`--move-ref`, `--index`, `--worktree`), validation, and `recover reset` |
| [`src/diff/`](src/diff/README.md) | Diff algorithms (`myers`, `patience`, `histogram`, `minimal`, `auto`), rename detection, JSON schema v2, binary rules, and `--semantic` diff |
| [`src/ignore/`](src/ignore/README.md) | Layered `.rustyignore` / `.gitignore` rules, config overrides, and directory walk behavior |
| [`src/codegraph/`](src/codegraph/README.md) | `.rusty/config` `kg` settings, lifecycle hooks, panic boundaries, semantic merge pre-checks, and `rusty graph bench` |
| [`kg/`](kg/README.md) | Embedded & standalone `kg` engine: schema, Tree-sitter languages, query engine, and Rust embedding API |
| [`kg/src/mcp/`](kg/src/mcp/README.md) | Dual-era MCP stdio JSON-RPC specification, 7 tools, concise views, client setup, and safety limits |
| [`kg/fuzz/`](kg/fuzz/README.md) | Nightly `cargo-fuzz` targets (`codec`, `uri`, `mcp_framing`) |
| [`tests/`](tests/README.md) | Unit, integration, upgrade, and example-verification test guides |
| [`benchmarks/`](benchmarks/README.md) | `rusty diff` vs. `git diff` and `kg` token/latency benchmark suites (see also [`BENCHMARK.md`](BENCHMARK.md)) |
| [`scripts/`](scripts/README.md) | CI documentation checks (`check_examples.py`) and upgrade checks (`check_upgrade.py`) |
| [`md/`](md/README.md) | Architecture Decision Records (ADRs), codebase audit, and manual testing guides |
| [`SECURITY_PATCHES.md`](SECURITY_PATCHES.md) | Security patch ledger, logging rules, and verified patch history |
| [`FEATURE_LOG.md`](FEATURE_LOG.md) | Feature changelog ledger, logging rules, and implemented enhancements |
| [`RELEASE.md`](RELEASE.md) | Compatibility contracts, release gates, and distribution policy |

---

## Contributing

Contributions are welcome! Before opening a pull request, format, lint, and run all three test suites:

```bash
cargo fmt --all
cargo clippy --all-targets --all-features
cargo test --locked --no-fail-fast
cargo test --locked --no-fail-fast --no-default-features
cargo test --locked --no-fail-fast --manifest-path kg/Cargo.toml
```

### Contributor Guidelines

- Keep history formats inspectable and document any new `.rusty/` JSON schemas in [`src/`](src/README.md).
- Route all working-tree mutations through existing safety helpers (`safe_join`, `path_check`, atomic writes, and state transactions).
- Never make the derived knowledge graph a prerequisite for core VCS correctness unless `kg.required` is explicitly configured.
- Keep graph traversals bounded with explicit depth, node, and budget caps.
- Add tests for both success paths and failure modes, and update the relevant folder's `README.md` when behavior changes.
- Start with the [contributor reading order](src/README.md#contributor-reading-order--extending-rusty).

When filing a bug report, please include the exact command, `rusty --version`, `rustc --version`, feature flags used, redacted `.rusty/config`, and `rusty fsck --json` / `rusty graph status --stats` output where relevant.

---

## License

Rusty requires **prior written permission** to use, copy, modify, or redistribute its code or documentation. Permission does not grant rights to use these materials as a blueprint for a clone. Contact the maintainers through this repository to request permission.

See [`LICENSE`](./LICENSE) for full terms. Separately licensed components such as [`kg/`](./kg/Cargo.toml) retain their original **MIT OR Apache-2.0** licenses ([`kg/LICENSE-MIT`](kg/LICENSE-MIT), [`kg/LICENSE-APACHE`](kg/LICENSE-APACHE)).

---

<div align="center">

**Rusty** — history you can read, structure you can query, and a crab that moves fast.

<img src="./Rusty%20Speed%20Crab%20Logo.png" alt="Rusty the speed crab" width="96" />

</div>
