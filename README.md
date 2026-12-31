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
  rusty login
  rusty remote add origin https://rustygoobackend.onrender.com/api/v1/repos/alice/demo
  rusty push -u origin main
  rusty pull
  rusty clone https://rustygoobackend.onrender.com/api/v1/repos/alice/demo demo-copy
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
| Filter by author, message, date or path | `rusty log --author Ada --grep fix -n 5` / `rusty log --since 2026-01-01 --until 2026-02-01` / `rusty log -- file.txt` |
| Emit history metadata as JSON | `rusty log --json -n 10` |
| Resolve a revision or find the repository root | `rusty rev-parse HEAD` / `rusty rev-parse --short HEAD` / `rusty rev-parse --show-toplevel` |
| Inspect an earlier HEAD | `rusty reflog` / `rusty show 'HEAD@{1}'` / `rusty rev-parse 'HEAD@{2}'` |
| Compare changes | `rusty diff` / `rusty diff --cached` / `rusty diff --semantic` |
| Script diff checks or formats | `rusty diff --exit-code` / `rusty diff --quiet` / `rusty diff --name-status` / `rusty diff --word-diff` |
| Inspect line authorship | `rusty blame -L 10,25 <file>` / `rusty blame -C <file>` / `rusty blame --ignore-whitespace <file>` |
| Audit repository integrity | `rusty fsck` / `rusty fsck --strict` / `rusty fsck --dangling` |
| Preview garbage collection | `rusty gc --dry-run` / `rusty prune -n --expire 30d` |

`init` can resume an interrupted, otherwise empty layout. It refuses to overwrite existing repository data. Bare stores put metadata directly in the target directory and support object, history, ref and maintenance commands without a working tree.

With no paths, `add -A`, `add -u`, `add -i` and `add -p` cover the whole repository. Pass `.` to limit selection to the current directory. `-u` skips new files. At interactive prompts use `y` to accept, `n` to skip, or `q` to cancel the batch. Patch mode offers whole-file choices for additions, deletions and binary files.

`status -s` shows index and worktree changes in separate columns. `-b` and `--json` include branch information and ahead/behind counts against `origin/<branch>` when available. `--ignored` includes files matching ignore rules; tracked modifications remain visible in ordinary status.

`commit` without `-m` opens `RUSTY_EDITOR` (falling back to `GIT_EDITOR`, `VISUAL`, `EDITOR` or a terminal editor). `--allow-empty` permits an unchanged tree but still requires a message. `--amend` rewrites the current tip, retaining its parents and author unless overridden. `-S` uses the default GnuPG signing key; `-S<key>` selects another.

`hash-object` stores a blob by default. `--stdin` accepts binary input. `-t tree` and `-t commit` accept Rusty JSON and check references before storage. `--hash-only` works outside a repository.

`rm` checks the whole selection before deleting files. It refuses to discard staged or local edits unless you pass `-f`. Recursive removal only selects tracked files. Use `--ignore-unmatch` to skip untracked paths, or `--` before filenames beginning with a dash.

Plain `log` previews five commits and offers interactive search in a terminal. With options or a revision it prints all matches without prompting, unless limited by `-n`. `--author` matches a case-insensitive substring. `main..topic` shows commits reachable from `topic` but not `main`. `--graph` shows arrows from each commit to its parents.

`--grep` searches the entire commit message for a case-insensitive literal substring. `--since` and `--until` accept `YYYY-MM-DD`, RFC3339, Unix epoch values or relative forms such as `2 days ago`. Use `--json` for structured commit metadata. Use `--` before files or directories, including deleted paths. Filters apply before the count limit. For example, `rusty log -n 20 --oneline --grep fix -- src` shows up to 20 matching commits that changed `src`.

`diff` shares its renderer with `show`. Use `--exit-code` or `--quiet` for scripts, `--name-only` or `--name-status` for paths, `--word-diff` for token changes and `--ext-diff` with `RUSTY_EXTERNAL_DIFF` for a custom tool. `show` accepts `-M`, `--stat`, `--json` and `--parent N` for merge commits.

`grep` treats patterns literally unless `-E`/`--regex` is passed. Search the index with `--cached` or a commit with `--revision`, restrict paths with files, directories or globs, and use `-C`, `-l`, `-c` and `-i` for context, paths-only, counts and case folding. No matches exit with status 1.

`blame` follows renames automatically; add `-C` to trace copied lines from other files, `--ignore-whitespace` to keep authorship across reformatting, or `--incremental` for grouped output. `fsck --strict` rejects whitespace-only commit messages, every diagnostic includes a remediation hint, and `--dangling` is an opt-in report flag.

`HEAD@{0}` is the current commit. `HEAD@{1}` is the previous recorded HEAD position, which can differ from the first parent `HEAD^` after a branch switch or reset. Use `rusty reflog` to see the available positions.

Use `rusty reflog show main --date` to list movements of `main` with Unix timestamps in milliseconds. `rusty reflog --branch main --json` returns selectors, full commit IDs, branch refs, timestamps and event descriptions. `main@{1}` follows the branch's own history, so switching to another branch does not change its numbering. For a deleted branch, `topic@{0}` selects its last recorded tip.

```sh
rusty reflog recover 'topic@{0}' rescued   # Create a branch without switching
rusty reflog expire --expire 90d --dry-run
rusty reflog expire --expire 90d
```

Expiry applies to all reflogs and defaults to 90 days. `--expire now` removes all older entries. Expired entries stop protecting commits from garbage collection. Branches, tags, stashes and reset recovery records still protect their own objects. Expiry does not run GC.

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
| Sign and verify a tag with GnuPG | `rusty tag -s -m "Release" v3` / `rusty tag -v v3` |
| Filter tags | `rusty tag -l 'release/*'` / `rusty tag --points-at HEAD` / `rusty tag --contains HEAD~2` / `rusty tag --merged main` |
| Replace a local tag | `rusty tag -f v3 HEAD` |
| Transfer tags on a compatible origin | `rusty push --tags` / `rusty fetch --tags` |
| Set or read a repository setting | `rusty config user.name "Ada"` / `rusty config user.name` |
| Set a global default or check its source | `rusty config --global user.name "Ada"` / `rusty config --show-origin user.name` |
| Inspect a commit or read a file at a revision | `rusty show HEAD` / `rusty show v1:src/main.rs` |
| Search tracked text for a pattern | `rusty grep -in TODO` / `rusty grep -E -n 'fn \\w+' src` / `rusty grep --cached -C 2 TODO` / `rusty grep --revision HEAD -l TODO` |
| Undo commits or a range | `rusty revert HEAD` / `rusty revert HEAD~3..HEAD` |
| Undo a merge relative to its first parent | `rusty revert -m 1 <merge>` |
| Apply non-merge commits | `rusty cherry-pick <first> <second>` / `rusty cherry-pick main..topic` |
| Stage a combined result without moving HEAD | `rusty cherry-pick -n main..topic` / `rusty revert --no-commit HEAD~2..HEAD` |
| View recorded branch and HEAD changes | `rusty reflog` |
| Find the first bad commit on a first-parent chain | `rusty bisect start <bad> <good>`, then `rusty bisect good` or `rusty bisect bad` after testing each checkout. Finish with `rusty bisect reset`. |
| Skip an untestable commit or automate the search | `rusty bisect skip` / `rusty bisect run cargo test --quiet` |
| Save or replay a search | `rusty bisect log > search.json` / `rusty bisect reset` / `rusty bisect replay search.json` |

**Bisect.** `bisect run` executes the program and arguments directly. Exit 0 marks a good commit, 1–124 marks a bad one, and 125 skips it. Other exits or signals stop the run without recording a decision. If skipped revisions prevent a unique answer, Rusty lists the possible first bad commits and the automated run exits unsuccessfully. `bisect log` records the starting endpoints and each decision. Replay checks the sequence before changing the checkout and does not rerun the test program.

Use `bisect reset` to return to the original branch. It preserves unrelated edits. If a test changed a tracked file that must be replaced, save it with `rusty stash push -m "bisect draft"` or discard the change with `rusty restore <path>` before retrying.

`restore --staged file` undoes staging without changing the working file. For a committed file `rm --cached file` instead stages deletion. During rebase `--ours` selects the current base and `--theirs` selects the commit being replayed. `restore -p` targets the working file; `restore -Sp` targets the index.

`clean -X` selects only ignored files; `-x` includes both ignored and ordinary untracked files. Add `-e PATTERN` to exclude matches. Explicit directory paths recurse. Preview with `-n` before using `-f`. Nested repository metadata, local graph stores and ignore rules are protected.

`config` reads local settings over `~/.rustyconfig`. Use `--local` or `--global` for one scope. `--type` accepts `bool`, `int`, `path` or `string`, for example `rusty config --type=bool ignore.honor_gitignore true`.

`cherry-pick` and `revert` start from a clean index and working tree. Explicit revisions run in the order supplied. `A..B` selects commits reachable from B but not A. Cherry-pick processes parents first; revert reverses that order. For merge reverts, `--mainline N` selects the parent to compare against, numbered from 1. Use `-n` (`--no-commit`) to stage all changes for one manual commit.

On conflict, completed commits remain on the branch unless you used `-n`. Rusty stages clean changes and keeps the local version of conflicting files when available. Run `rusty status`, resolve each listed path, and stage it with `add` or `rm`. Then run `rusty cherry-pick --continue` or `rusty revert --continue` to finish the remaining sequence. Unrelated staged changes stay out of the replay commit.

Use `--abort` on either command to return to the start of the entire sequence, or `rusty cherry-pick --skip` to skip just the pending pick. Rusty preserves unrelated edits and stops if undoing a provisional change would overwrite new work.

### Branching, Merging, Stash & Recovery

| Task | Command |
|---|---|
| List, show, create, rename or delete branches | `rusty branch` / `rusty branch --show-current` / `rusty branch <name> [<revision>]` / `rusty branch -m <new-name>` / `rusty branch -d <name>` |
| Switch, create, detach or restore paths | `rusty checkout <branch>` / `rusty checkout -b <name> [<revision>]` / `rusty checkout --detach <revision>` / `rusty checkout [<revision>] -- <path>...` |
| Merge a branch | `rusty merge <branch>` / `rusty merge --abort` |
| Preview or constrain a merge | `rusty merge --preview topic` / `rusty merge --ff-only topic` / `rusty merge --no-ff topic` |
| Stage a single-parent result | `rusty merge --squash topic`, then `rusty commit -m "Combine topic"` |
| Save & restore dirty changes | `rusty stash` / `rusty stash pop` / `rusty stash list` |
| Save untracked files and leave staged changes ready to commit | `rusty stash push -u --keep-index -m "draft"` |
| Save staged changes or selected paths | `rusty stash push --staged` / `rusty stash push -u -- src/ README.md` |
| Review both layers or restore on a new branch | `rusty stash show -p` / `rusty stash branch rescue 'stash@{1}'` |
| Replay commits on a new base | `rusty rebase <upstream> --dry-run` / `rusty rebase <upstream>` |
| Recreate merge history and save tracked edits | `rusty rebase --rebase-merges --autostash main` |
| Edit the last three commits | `rusty rebase -i HEAD~3` |
| Reset explicitly (preview first) | `rusty reset --mixed HEAD~1 --dry-run` / `--soft` / `--hard` |
| Undo the last ref-moving reset | `rusty recover reset --dry-run` / `--yes` |
| List reset history or restore index/worktree | `rusty recover reset --list` / `rusty recover reset --operation <id> --hard --yes` |

`branch -d` only deletes a branch already merged into `HEAD`; `-D` forces deletion of a non-current branch. `branch -m old new` renames any local branch, while `branch -m new` renames the current one. New branch names cannot start with `refs/`. Both `switch` and `checkout` accept full local references such as `refs/heads/main`.

`checkout -b` and `switch -c` create and switch atomically. Branch changes preserve staged and working edits separately on paths the destination leaves unchanged. Rusty refuses to overwrite local edits or untracked files, including files inside a directory that would become a regular file.

Use `switch -` or `checkout -` to return to the previous branch. `checkout <commit>` or `--detach` enters detached HEAD mode. `switch --orphan fresh` requires clean tracked files, removes them from the index and working tree, and leaves untracked files in place. The first commit on `fresh` has no parents.

`branch -u origin/release` sets the current branch's upstream. `branch --set-upstream-to=main topic` makes `topic` track local `main`. Inspect it with `branch --show-upstream` or `rev-parse '@{u}'`. `status --branch` reports divergence and `pull` merges the configured upstream. `branch --unset-upstream` disables even the default same-name `origin` mapping.

When a short revision matches multiple references, Rusty warns on stderr and
keeps the existing lookup order: local branch, remote-tracking ref, then tag.
For example, use `rusty rev-parse refs/heads/release` or
`rusty rev-parse refs/tags/release` to select a specific ref without a warning.

During merge or rebase, `checkout --ours -- file` or `checkout --theirs -- file` restores one side without staging it. During rebase, ours is the new base with any commits already replayed, and theirs is the commit being replayed. Run `add file` after reviewing the result.

`checkout -- <paths>` restores working files from the index. `checkout <revision> -- <paths>` restores them from a revision. Both replace the selected working files while preserving `HEAD` and all staged changes. Supply at least one path after `--`.

**Merge.** `--ff-only` refuses divergent branches. `--no-ff` prepares a two-parent merge even when a fast-forward is possible. Run `rusty commit` to finish a non-fast-forward merge. The default `--strategy three-way` combines independent text edits. `--strategy ours` records the incoming parent while keeping your entire tree. `--preview` (also `--dry-run`) lists affected paths and predicted conflicts without applying the merge.

**Conflicts and scripts.** Merge, rebase, cherry-pick and revert exit with status 1 when paused for conflicts. `rusty status` lists unmerged paths and the commands to resume or abort. `rusty status --short` marks unresolved paths with `UU`. For scripts, check `operation.kind` and `operation.conflicts` in `rusty status --json`. `operation` is `null` when no operation is active. JSON retains the underlying staged and unstaged changes for conflicted paths.

Resolve and stage files, then run `rusty commit` for a merge or `rusty <operation> --continue` for a replay. `rusty merge --abort` exits 1 if no merge is active. `rebase --json` executes the operation and prints a JSON result. Use `rebase --dry-run --json` for a read-only plan. Cherry-pick retains the original author even when resumed after conflicts.

**Merge history.** `rebase -r` (`--rebase-merges`, also `--preserve-merges`) replays each side on its own rewritten parent and recreates merges on the current branch. Other branch refs stay in place. Interactive editing is limited to linear plans.

**Local changes.** `rebase --autostash` saves tracked staged and working changes separately and reapplies them after completion or abort. Untracked files stay in place. If reapplying conflicts, the rebase has finished and Rusty keeps the backup as `stash@{0}`. Inspect it with `rusty stash list` before restoring it on a compatible base.

**Interactive rebase.** The editor lists commits oldest first. Reorder the lines or change `pick` to `reword`, `squash` (combine both messages), `fixup` (keep the preceding message), or `drop`. Include each commit exactly once. Rusty validates the linear plan before checkout. `RUSTY_SEQUENCE_EDITOR` selects the plan editor; `RUSTY_EDITOR` selects the message editor. A conflict uses the usual `rebase --continue`, `--skip`, or `--abort`.

**Tags.** `tag -s` uses the default GPG key; use `tag -u KEY -m "Release" v3` to choose a key. Verification checks the name, target and annotation against the signature. Replacing a tag with `-f` creates a new tag, so supply the message and signing option again if needed.

`push --tags` and `fetch --tags` transfer only tags and their reachable objects. They require a server with the [tag endpoint](src/README.md#wire-encoding--sync-rules). They add missing tags and refuse conflicting definitions. Fetching preserves signatures; use `tag -v` to verify them locally.

### Authentication and accounts

`rusty login` and the TUI default to `https://rustygoobackend.onrender.com`. For another deployment, set `RUSTY_SERVER` or pass `--server` to override it for one login, e.g. `rusty login --server http://localhost:3000` for local development. Rusty appends `/api/v1/auth/cli/login` to the server URL.

For RustyGoo, create the repository on the website first. Use a PAT with `repo:read` for clone, fetch and pull, plus `repo:write` for push. Copy the full repository URL from RustyGoo, including `/api/v1/repos/OWNER/REPO`. Login leaves existing remotes unchanged. Check them with `rusty remote -v` and use `rusty remote set-url origin <URL>` to change one. The URL must use the same scheme, host and port as your login.

If your RustyGoo remote still points to `api.rustygoo.publicvm.com`, sign in on the new host and update the remote, replacing `alice/demo` with your owner and repository:

```bash
rusty login
rusty remote set-url origin https://rustygoobackend.onrender.com/api/v1/repos/alice/demo
```

```bash
rusty login --server https://example.org --email alice@example.org
rusty whoami --server https://example.org --json
rusty logout --server https://example.org --account alice@example.org
```

Interactive login hides the personal access token (PAT). For automation, pipe one token line from a secret manager into `rusty login --server https://example.org --email alice@example.org --token-stdin`. The CLI verifies the account before saving it. Saved tokens are plaintext in `~/.rusty/credentials.json`, with owner-only permissions on Unix for new writes. Existing single-account files are read automatically and converted on the next update.

For temporary credentials, supply `RUSTY_SERVER`, `RUSTY_EMAIL` and `RUSTY_TOKEN` together through your environment. These credentials take precedence for the matching origin and are never saved by environment login. Unset `RUSTY_TOKEN` to stop using them. `--token-stdin` explicitly selects a new token to save.

Sync uses the most recently saved account for the remote's scheme, host and port. `whoami` verifies the selected session online; use `--server` and `--account EMAIL` to choose a profile. On verification failure `whoami --json` prints `{"verified":false}` and exits unsuccessfully.

`logout` removes the latest saved account. `logout --server URL` removes every saved account on that origin; add `--account EMAIL` to remove just one. `logout --all` clears all saved accounts. These commands affect local storage only. Revoke a PAT through the server if needed.

### Cloning a repository

```bash
rusty clone https://example.org/repos/team/project
rusty clone -b release/v1 --depth 2 --progress https://example.org/repos/team/project preview
rusty clone --no-checkout https://example.org/repos/team/project archive
```

The destination must be new. Rusty prepares the clone in a temporary sibling directory so you can retry the same destination after authentication, transfer or checkout errors. The default branch is `main`, then `master`, then the first branch in sorted order, including nested names. An empty remote leaves `main` unborn.

- `-b` / `--branch` selects the initial branch. A full clone keeps all remote branches.
- `--depth N` downloads only the selected branch and up to N generations of commits. A merge can include several parents in one generation. Run `rusty fetch` to download the full history reachable from the remote branches. Fetch complete history before pushing a shallow branch or amending its boundary commit.
- `-n` / `--no-checkout` sets the local branch and upstream and leaves the index and working tree empty. In the new clone, `rusty reset --hard HEAD --yes` populates both. This discards local changes, so use it before editing.
- `--progress` writes branch discovery and object verification counts to stderr.

### Named remotes and fetching

```bash
rusty remote add team https://example.org/repos/team/project
rusty remote -v
rusty remote get-url team
rusty remote set-url team https://example.org/repos/team/renamed
rusty fetch team release/v1 --progress
rusty remote show team
rusty branch -u team/release/v1
rusty pull
rusty fetch --all --dry-run
```

`remote` and `remote list` show configured names. `remote show` reads cached branches offline. Use HTTPS, or HTTP on loopback for development. Adding an existing name fails. `remote rename team mirror` moves its tracking refs and updates upstreams; `remote remove mirror` deletes those tracking refs and clears related upstreams. Both leave local branches intact. Manage inherited definitions with `config --global`.

`fetch` defaults to `origin`. A full fetch prunes stale branches by default; set `rusty config fetch.prune false` or override once with `--prune` or `--no-prune`. Selecting branches preserves other refs. If a stale parent or child blocks the selected branch, run a full fetch with `--prune`. `--dry-run` reads advertisements without downloading objects or publishing refs. `--all` processes remotes sequentially; each successful remote commits independently. `fetch team --tags` fetches only tags from `team`.

`branch -r` lists all cached remote branches. Checkout of a missing local branch tracks a unique remote match. For ambiguous names, choose explicitly with `rusty switch -c topic refs/remotes/team/topic` and `rusty branch -u team/topic`.

### Pulling changes

```bash
rusty pull --preview team release/v1
rusty pull --ff-only team release/v1
rusty pull --rebase --autostash
```

`pull` integrates the current branch's upstream, defaulting to `origin/<current-branch>`. Local upstreams work offline. `pull team` selects the same branch name on `team`. An explicit source applies only to this invocation. A failed fetch stops integration. A successful fetch updates the tracking ref even if integration is refused.

`--preview` (also `-n` or `--dry-run`) leaves refs, objects, the index and working files unchanged. For an uncached tip, Rusty reads commit metadata to identify the integration mode. Fetch first for a file-level merge preview or a rebase plan.

The default is merge. `--ff-only` refuses divergence. Merge also accepts `--no-ff`, `--squash`, `--strategy`, `--semantic-check` and `--allow-missing-graph`. Use `--rebase` separately to replay local commits. Resolve conflicts with `rusty add`, then `rusty commit` for a merge or `rusty rebase --continue` for a rebase. To cancel, use `rusty merge --abort` or `rusty rebase --abort`.

`--autostash` saves staged and unstaged tracked edits separately. A fast-forward restores them immediately. A pending merge keeps them saved until commit or abort; rebase restores them on completion or abort. If restoration conflicts, inspect `rusty stash list` before retrying. Untracked files stay in place and block overwrites. `--squash` cannot be combined with `--autostash`.

### Pushing branches and tags

```bash
rusty push --dry-run team topic:review/topic
rusty push -u team topic:review/topic
rusty push team HEAD:review/snapshot
rusty push team --tags
```

`push` follows the current branch's configured remote upstream, defaulting to the same branch on `origin`. If tracking was disabled or points to a local branch, specify a remote. `push team` uses the current branch name on `team`; `push team topic` publishes local `topic` without switching branches. Use `HEAD:<destination>` for a detached commit. `-u` records the destination as the source branch's upstream after success.

Ordinary updates require a fast-forward. Rusty reads remote tips before selecting objects for upload. `--dry-run` reads the advertisement and previews the action without uploading objects, setting upstreams or changing refs. Server write permissions are checked during the actual push.

**Guarded updates require a [compatible server](src/README.md#atomic-branch-updates).** `rusty push --force-with-lease team topic` allows a history rewrite only if the server still has the locally tracked tip. With no tracking ref it requires an absent branch. Use `--force-with-lease=topic:<full-commit-id>` for an explicit expectation, or `--force-with-lease=topic:` for creation only. Fetch and review unexpected changes before retrying.

`rusty push team --delete topic` deletes the remote branch and its local tracking ref. The local branch is preserved. Rusty refuses a stale cached tip and asks the server to check the advertised tip again during deletion.

**Stash.** `stash show` and `stash show -p` report staged changes relative to the base, then working changes relative to the saved index. `-u` includes non-ignored untracked files, leaving ignore rules and nested repositories in place. `--keep-index` leaves the staged versions on disk. `--staged` (`-S`) saves only staged changes and keeps independent working edits. If the two cannot be separated safely, Rusty refuses the save. Use `stash push -- <paths>` to limit a save to selected files or directories.

`stash branch <name> [stash@{n}]` requires a clean index and tracked working files. It starts at the stash's original commit, restores both layers and drops the selected stash on success. If branch creation or `stash pop` encounters a collision, the stash remains available.

**Garbage collection.** `gc` and `prune` verify the loose object store before removing unreachable objects. Both default to 14 days of retention. Preview with `rusty prune --dry-run --expire 14d`; omit `--dry-run` to apply. `--expire now` removes the age grace period. Commits retained by HEAD history, refs, stashes and recovery records remain protected, as do staged blobs and dependencies of recent objects.

### Knowledge Graph & AI Context

| Task | Command |
|---|---|
| Check graph health & counts | `rusty graph status --stats` (add `--json` for scripts) |
| Index local edits or a commit | `rusty graph index --worktree` / `rusty graph index --rev HEAD` |
| Preview a directory update | `rusty graph update src --dry-run --json` |
| Remove a directory from the graph while keeping its files | `rusty graph remove src/legacy --json` |
| Verify committed graph coverage or rebuild from HEAD | `rusty graph verify --json` / `rusty graph rebuild` |
| Back up the graph or preview recovery | `rusty graph backup` / `rusty graph recover --dry-run --json` |
| Summarize codebase architecture | `rusty graph query overview` / `--view inventory` |
| Look up a symbol | `rusty graph query symbol <name>` (filter by `--language`, `--module` or `--file`) |
| Find direct callers | `rusty graph query callers <name>` (add `--format json` for scripts) |
| Explore N-hop relationships | `rusty graph query neighborhood <name> --depth 2` |
| Analyze change blast radius | `rusty graph query impact <name>` |
| Check staged changes or a commit | `rusty graph query impact --staged -f json` / `rusty graph query impact --commit HEAD` |
| Compare branch tips | `rusty graph query impact --between main feature` |
| Trace shortest call paths | `rusty graph query callchain --from <A> --to <B>` |
| Restrict call paths | `rusty graph query callchain --from entry --to save --module src --exclude src/generated` |
| Export graph diagrams/data | `rusty graph export --format mermaid` (`json`, `dot`, `markdown`, `compact`) |
| Export a revision without replacing the active graph | `rusty graph export --rev HEAD~1 --output previous.json` |
| Start read-only MCP server | `rusty graph mcp` |

Change impact reports show callers before and after edits, including callers of deleted definitions. See [change impact and call paths](src/codegraph/README.md#change-impact-and-call-paths).

`graph index` defaults to the working tree. `graph export` defaults to the active graph and stdout. Use `-o` or `--output` with a new filename in an existing directory. See [graph snapshots and export](src/codegraph/README.md#snapshots-and-export).

`rusty graph recover --json` **performs recovery**. Use `--dry-run` to inspect the selected backup first. After restoring, run `rusty graph verify` to check whether the restored graph covers the current commit. See [graph recovery](src/codegraph/README.md#verification-and-recovery).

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
