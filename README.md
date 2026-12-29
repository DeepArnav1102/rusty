<div align="center">

<img src="./Rusty%20Speed%20Crab%20Logo.png" alt="Rusty the speed crab" width="280" />

# Rusty

### A content-addressed, crash-safe distributed VCS with a built-in code knowledge graph — written in Rust.

**Git-like version control · Semantic code intelligence · Read-only MCP server · Ratatui terminal UI**

[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust&style=flat-square)](https://www.rust-lang.org/)
[![MSRV](https://img.shields.io/badge/MSRV-1.88-blue?style=flat-square)](https://www.rust-lang.org/)
[![License: Permission required](https://img.shields.io/badge/License-Permission%20required-orange.svg?style=flat-square)](./LICENSE)
[![TUI](https://img.shields.io/badge/TUI-Ratatui%200.30-purple?style=flat-square)](https://github.com/ratatui-org/ratatui)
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
- **Interactive Terminal UI:** Run `rusty` without arguments (or `rusty tui`) to manage status, staging, commits, branches, merges, and remotes from a Ratatui dashboard.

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

- **Launch the interactive TUI:** run `rusty` (or `rty`) with no subcommand inside any repository.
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
| Initialize a repository | `rusty init` / `rusty init -b trunk project` / `rusty init --bare store` |
| Inspect working tree & staging | `rusty status` / `rusty status --ignored` / `rusty status -sb` / `rusty status --json` |
| Stage selected files or directories | `rusty add src README.md` / `rusty add .` / `rusty add -f <ignored>` |
| Stage all changes, or only tracked changes | `rusty add -A` / `rusty add -u` |
| Select files or individual changes | `rusty add -i` / `rusty add -p src` / `rusty restore -p file` |
| Preview staging or removal | `rusty add -nA` / `rusty rm -rn src` |
| Delete tracked files and stage their removal | `rusty rm a.txt b.txt` / `rusty rm -r src` |
| Stop tracking files but keep them on disk | `rusty rm --cached <path>...` |
| Commit staged changes | `rusty commit -m "Message"` |
| Commit tracked edits or replace the last commit | `rusty commit -am "Update"` / `rusty commit --amend --no-edit` |
| Set the author or sign with GnuPG | `rusty commit --author "Ada <ada@example.org>" -m "Update"` / `rusty commit -S -m "Release"` |
| Compute a hash without storing bytes | `rusty hash-object --hash-only file` / `rusty hash-object --stdin --hash-only` |
| Store a typed object or write a staged subtree | `rusty hash-object -t tree tree.json` / `rusty write-tree --prefix src/` |
| View recent history | `rusty log` / `rusty log --oneline -n 10` |
| Inspect branch history | `rusty log main..topic` / `rusty log --all --graph --oneline` |
| Filter by author, message or path | `rusty log --author Ada --grep fix -n 5` / `rusty log -- file.txt` |
| Resolve a revision or find the repository root | `rusty rev-parse HEAD` / `rusty rev-parse --short HEAD` / `rusty rev-parse --show-toplevel` |
| Inspect an earlier HEAD | `rusty reflog` / `rusty show 'HEAD@{1}'` / `rusty rev-parse 'HEAD@{2}'` |
| Compare changes | `rusty diff` / `rusty diff --cached` / `rusty diff --semantic` |
| Inspect line authorship | `rusty blame -L 10,25 <file>` |
| Audit repository integrity | `rusty fsck` / `rusty fsck --strict` |
| Preview garbage collection | `rusty gc --dry-run` / `rusty prune -n --expire 30d` |

`init` can resume an interrupted, otherwise empty layout. It refuses to overwrite existing repository data. Bare stores put metadata directly in the target directory and support object, history, ref and maintenance commands without a working tree.

With no paths, `add -A`, `add -u`, `add -i` and `add -p` cover the whole repository. Pass `.` to limit selection to the current directory. `-u` skips new files. At interactive prompts use `y` to accept, `n` to skip, or `q` to cancel the batch. Patch mode offers whole-file choices for additions, deletions and binary files.

`status -s` shows index and worktree changes in separate columns. `-b` and `--json` include branch information and ahead/behind counts against `origin/<branch>` when available. `--ignored` includes files matching ignore rules; tracked modifications remain visible in ordinary status.

`commit` without `-m` opens `RUSTY_EDITOR` (falling back to `GIT_EDITOR`, `VISUAL`, `EDITOR` or a terminal editor). `--allow-empty` permits an unchanged tree but still requires a message. `--amend` rewrites the current tip, retaining its parents and author unless overridden. `-S` uses the default GnuPG signing key; `-S<key>` selects another.

`hash-object` stores a blob by default. `--stdin` accepts binary input. `-t tree` and `-t commit` accept Rusty JSON and check references before storage. `--hash-only` works outside a repository.

`rm` checks the whole selection before deleting files. It refuses to discard staged or local edits unless you pass `-f`. Recursive removal only selects tracked files. Use `--ignore-unmatch` to skip untracked paths, or `--` before filenames beginning with a dash.

Plain `log` previews five commits and offers interactive search in a terminal. With options or a revision it prints all matches without prompting, unless limited by `-n`. `--author` matches a case-insensitive substring. `main..topic` shows commits reachable from `topic` but not `main`. `--graph` shows arrows from each commit to its parents.

`--grep` searches the entire commit message for a case-insensitive literal substring. Use `--` before files or directories, including deleted paths. Filters apply before the count limit. For example, `rusty log -n 20 --oneline --grep fix -- src` shows up to 20 matching commits that changed `src`.

`HEAD@{0}` is the current commit. `HEAD@{1}` is the previous recorded HEAD position, which can differ from the first parent `HEAD^` after a branch switch or reset. Use `rusty reflog` to see the available positions.

### Everyday commands

| Task | Command |
|---|---|
| Switch branches or create one atomically | `rusty switch main` / `rusty switch -c topic [<revision>]` / `rusty switch --detach <revision>` |
| Restore from the index or unstage from HEAD | `rusty restore file` / `rusty restore --staged file` / `rusty checkout [<revision>] -- file` |
| Choose a conflict side, then stage the resolution | `rusty restore --ours file` / `rusty restore --theirs file`, then `rusty add file` |
| Move files or directories with staged entries | `rusty mv old.txt new.txt` / `rusty mv -n src docs dest/` (use `-f` to replace files) |
| Preview untracked files or remove them | `rusty clean -n` / `rusty clean -f` (add `-d` to recurse) |
| Select files for cleanup | `rusty clean -i build/` / `rusty clean -nX -e '*.keep' build/` |
| Explain ignored and non-matching paths | `rusty check-ignore --stdin --non-matching --json` (one path per line) |
| List, create or delete tags | `rusty tag` / `rusty tag v1 HEAD` / `rusty tag -d v1` |
| Annotate a release and read its message | `rusty tag -a v2 -m "Second release"` / `rusty tag -n` / `rusty show v2` |
| Set or read a repository setting | `rusty config user.name "Ada"` / `rusty config user.name` |
| Set a global default or check its source | `rusty config --global user.name "Ada"` / `rusty config --show-origin user.name` |
| Inspect a commit or read a file at a revision | `rusty show HEAD` / `rusty show v1:src/main.rs` |
| Search tracked text for a literal string | `rusty grep -in TODO` / `rusty grep --cached TODO` |
| Undo a non-merge commit with a new commit | `rusty revert HEAD` |
| Apply one non-merge commit | `rusty cherry-pick <revision>` |
| View recorded branch and HEAD changes | `rusty reflog` |
| Find the first bad commit on a first-parent chain | `rusty bisect start <bad> <good>`, then `rusty bisect good` or `rusty bisect bad` after testing each checkout. Finish with `rusty bisect reset`. |

`restore --staged file` undoes staging without changing the working file. For a committed file `rm --cached file` instead stages deletion. During rebase `--ours` selects the current base and `--theirs` selects the commit being replayed. `restore -p` targets the working file; `restore -Sp` targets the index.

`clean -X` selects only ignored files; `-x` includes both ignored and ordinary untracked files. Add `-e PATTERN` to exclude matches. Explicit directory paths recurse. Preview with `-n` before using `-f`. Nested repository metadata, local graph stores and ignore rules are protected.

`config` reads local settings over `~/.rustyconfig`. Use `--local` or `--global` for one scope. `--type` accepts `bool`, `int`, `path` or `string`, for example `rusty config --type=bool ignore.honor_gitignore true`.

`cherry-pick` and `revert` start from a clean index and working tree. On conflict, Rusty pauses without moving the branch. It stages clean changes and keeps the local version of conflicting files when available. Run `rusty status`, resolve each listed path, and stage it with `add` or `rm`. Then run `rusty cherry-pick --continue` or `rusty revert --continue`. Unrelated staged changes stay out of the replay commit.

Use `--abort` on either command to cancel, or `rusty cherry-pick --skip` to skip the pending pick. Rusty preserves unrelated edits and stops if undoing a provisional change would overwrite new work.

### Branching, Merging, Stash & Recovery

| Task | Command |
|---|---|
| List, show, create, rename or delete branches | `rusty branch` / `rusty branch --show-current` / `rusty branch <name> [<revision>]` / `rusty branch -m <new-name>` / `rusty branch -d <name>` |
| Switch, create, detach or restore paths | `rusty checkout <branch>` / `rusty checkout -b <name> [<revision>]` / `rusty checkout --detach <revision>` / `rusty checkout [<revision>] -- <path>...` |
| Merge a branch | `rusty merge <branch>` / `rusty merge --abort` |
| Save & restore dirty changes | `rusty stash` / `rusty stash pop` / `rusty stash list` |
| Save untracked files and leave staged changes ready to commit | `rusty stash push -u --keep-index -m "draft"` |
| Replay commits on a new base | `rusty rebase <upstream> --dry-run` / `rusty rebase <upstream>` |
| Edit the last three commits | `rusty rebase -i HEAD~3` |
| Reset explicitly (preview first) | `rusty reset --mixed HEAD~1 --dry-run` / `--soft` / `--hard` |
| Undo the last ref-moving reset | `rusty recover reset --dry-run` |

`branch -d` only deletes a branch already merged into `HEAD`; `-D` forces deletion of a non-current branch. `branch -m old new` renames any local branch, while `branch -m new` renames the current one. New branch names cannot start with `refs/`. Both `switch` and `checkout` accept full local references such as `refs/heads/main`.

`checkout -b` and `switch -c` create and switch atomically, preserving staged and unstaged edits when creating at the current commit. `checkout <commit>` or `--detach` enters detached HEAD mode.

`checkout -- <paths>` restores working files from the index. `checkout <revision> -- <paths>` restores them from a revision. Both replace the selected working files while preserving `HEAD` and all staged changes. Supply at least one path after `--`.

**Interactive rebase.** The editor lists commits oldest first. Reorder the lines or change `pick` to `reword`, `squash` (combine both messages), `fixup` (keep the preceding message), or `drop`. Include each commit exactly once. Rusty validates the linear plan before checkout. `RUSTY_SEQUENCE_EDITOR` selects the plan editor; `RUSTY_EDITOR` selects the message editor. A conflict uses the usual `rebase --continue`, `--skip`, or `--abort`.

**Stash.** `-u` includes non-ignored untracked files, leaving ignore rules and nested repositories in place. `--keep-index` leaves the staged versions on disk. If `stash pop` encounters a conflicting local file, the stash remains available.

**Garbage collection.** `gc` and `prune` verify the loose object store before removing unreachable objects. Both default to 14 days of retention. Preview with `rusty prune --dry-run --expire 14d`; omit `--dry-run` to apply. `--expire now` removes the age grace period. Commits retained by HEAD history, refs, stashes and recovery records remain protected, as do staged blobs and dependencies of recent objects.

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
| [Original command inventory](docs/COMMAND_INVENTORY.md) | Historical Git comparison used to select the everyday commands |
| [`src/`](src/README.md) | Core VCS architecture, `.rusty/` anatomy, SHA-256/JSON object model, full CLI flag shortcuts, merging, remote REST sync protocol, security boundaries, and contributor reading order |
| [`src/state/`](src/state/README.md) | Advisory locking, atomic writes, undo transactions, reset operation journal, rollback/roll-forward recovery, and revision parsing |
| [`src/reset/`](src/reset/README.md) | Plan-first three-lever reset model (`--move-ref`, `--index`, `--worktree`), validation, and `recover reset` |
| [`src/diff/`](src/diff/README.md) | Diff algorithms (`myers`, `patience`, `histogram`, `minimal`, `auto`), rename detection, JSON schema v2, binary rules, and `--semantic` diff |
| [`src/ignore/`](src/ignore/README.md) | Layered `.rustyignore` / `.gitignore` rules, config overrides, and directory walk behavior |
| [`src/tui/`](src/tui/README.md) | Ratatui dashboard architecture, keyboard/mouse controls, and Unix stdout capture |
| [`src/codegraph/`](src/codegraph/README.md) | `.rusty/config` `kg` settings, lifecycle hooks, panic boundaries, semantic merge pre-checks, and `rusty graph bench` |
| [`kg/`](kg/README.md) | Embedded & standalone `kg` engine: schema, Tree-sitter languages, query engine, and Rust embedding API |
| [`kg/src/mcp/`](kg/src/mcp/README.md) | Dual-era MCP stdio JSON-RPC specification, 7 tools, concise views, client setup, and safety limits |
| [`kg/fuzz/`](kg/fuzz/README.md) | Nightly `cargo-fuzz` targets (`codec`, `uri`, `mcp_framing`) |
| [`tests/`](tests/README.md) | Unit, integration, upgrade, and example-verification test guides |
| [`benchmarks/`](benchmarks/README.md) | `rusty diff` vs. `git diff` and `kg` token/latency benchmark suites (see also [`BENCHMARK.md`](BENCHMARK.md)) |
| [`scripts/`](scripts/README.md) | CI documentation checks (`check_examples.py`) and upgrade checks (`check_upgrade.py`) |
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
