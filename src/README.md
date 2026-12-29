# `src/` — Rusty Core Architecture, CLI & Protocol Reference

This directory implements Rusty's distributed version control core, command-line dispatch (`rusty` and `rty`), remote HTTP sync client, interactive TUI, and embedded knowledge-graph integration.

## Architecture Overview

```text
┌──────────────────────────────────────────────────────────────────────┐
│                           rusty / rty CLI                            │
│  clap parser · global --no-graph · subcommand dispatch               │
└───────────────┬──────────────────────────────────┬───────────────────┘
                │                                  │
                ▼                                  ▼
┌───────────────────────────────┐   ┌──────────────────────────────────┐
│        VCS core               │   │      Knowledge-graph layer       │
│                               │   │                                  │
│  objects  → SHA-256 store     │   │  config  → .rusty/config `kg`    │
│  index    → JSON staging map  │   │  hooks   → init/commit/checkout  │
│  tree     → directory catalogs│   │  merge   → semantic pre-check    │
│  commit   → manifests + refs  │   │  query   → neighborhood/impact   │
│  branch / checkout / merge    │   │  export  → JSON/DOT/Mermaid/MD   │
│  reset / journal / recovery   │   │  mcp     → stdio JSON-RPC        │
│  push / fetch / pull / clone  │   │                                  │
│  fsck / status / log          │   │  embedded `kg` crate             │
└───────────────┬───────────────┘   └────────────────┬─────────────────┘
                │                                    │
                ▼                                    ▼
        .rusty/objects, refs, index            .rusty/kg/manifest.json
        .rusty/operations, ledger              .rusty/kg/graph.redb
```

Rusty separates **authoritative history** (`.rusty/`) from **derived code intelligence** (`.rusty/kg/`). The VCS never reads the graph to decide history; the graph reads committed trees and working-tree files to provide context.

## Module & Subdirectory Map

| Path | Responsibility | Details |
|---|---|---|
| `main.rs`, `bin/rty.rs`, `lib.rs`, `cli.rs` | `rusty`/`rty` entry points, shared dispatch, `clap` definitions | Below |
| `repository.rs`, `objects.rs`, `index.rs`, `tree.rs`, `commit.rs` | Repo discovery, SHA-256 blobs, JSON trees/commits/index | Below |
| `add.rs`, `rm.rs`, `status.rs`, `log.rs`, `blame.rs` | Staging, three-way status, commit walk, line blame | Below |
| `branch.rs`, `checkout.rs`, `merge.rs`, `stash.rs`, `rebase.rs` | Branching, safe restore, three-way merge, stash, rebase | Below |
| `auth.rs`, `remote.rs`, `push.rs`, `fetch.rs`, `pull.rs`, `clone.rs` | Credentials & JSON REST remote synchronization | Below |
| `fsck.rs`, `path_check.rs` | Integrity auditing (`--strict`, `--lost-found`) & path traversal guards | Below |
| [`state/`](state/README.md) | Advisory lock, atomic writes, undo transactions, operation journal, refs, revisions | [`src/state/README.md`](state/README.md) |
| [`reset/`](reset/README.md) | Three-lever plan-oriented reset & `recover reset` | [`src/reset/README.md`](reset/README.md) |
| [`diff/`](diff/README.md) | Diff IR, line algorithms, rename detection, JSON v2, `--semantic` | [`src/diff/README.md`](diff/README.md) |
| [`ignore/`](ignore/README.md) | Layered `.rustyignore` / `.gitignore` matching and walk | [`src/ignore/README.md`](ignore/README.md) |
| [`tui/`](tui/README.md) | Ratatui dashboard, modals, keybindings, Unix output capture | [`src/tui/README.md`](tui/README.md) |
| [`codegraph/`](codegraph/README.md) | `kg` config, lifecycle hooks, semantic merge pre-check, `graph bench` | [`src/codegraph/README.md`](codegraph/README.md) |

---

## Repository Anatomy (`.rusty/`)

`rusty init` initializes the core repository layout (plus `.rusty/kg/` when built with the default `knowledge-graph` feature):

```text
.rusty/
├── config                     # JSON: {"remotes": {...}, "kg": {...}, "ignore": {...}}
├── HEAD                       # "ref: refs/heads/main" or a raw commit hash
├── index                      # JSON staging map: path -> {blob_hash}
├── objects/
│   ├── blobs/                 # raw file bytes, named by SHA-256
│   ├── trees/                 # JSON directory catalogs, named by SHA-256
│   └── commits/               # JSON commit manifests, named by SHA-256
├── refs/
│   ├── heads/                 # local branches
│   └── remotes/origin/        # remote-tracking branches
└── kg/                        # (optional) manifest.json + graph.redb
```

Transient and recovery paths created on demand:

```text
.rusty/
├── MERGE_HEAD / MERGE_STATE   # Active merge target and JSON conflict list
├── REBASE_STATE / stashes.json
├── REPLAY_STATE               # Paused cherry-pick or revert, paired with MERGE_STATE
├── lock                       # PID + timestamp of active writer
├── transactions/active.json   # Undo journal for multi-file VCS steps
├── operations/
│   ├── active.json            # Durable reset operation journal
│   └── <operation-id>/backups/{files/..., index, last-reset}
├── ledger/operations.jsonl    # Append-only operation history
├── ledger/refs.jsonl          # Timestamped branch and HEAD events
├── refs/recover/last-reset    # Undo pointer for the last ref-moving reset
└── lost-found/{commits,other} # Dangling objects recovered by `fsck --lost-found`
```

---

## The Object Model

- **Blobs (`objects.rs`):** `rusty hash-object <file>` hashes raw bytes with SHA-256 and stores them under `.rusty/objects/blobs/<hash>`. Identical content is deduplicated automatically.
- **Trees (`tree.rs`):** `rusty write-tree` converts the index into JSON directory catalogs mapping entry names to blob and subtree hashes. Entry names are validated against traversal (`..`) and separator attacks before writing or flattening.
- **Commits (`commit.rs`):** JSON manifests recording root tree hash, message, zero or more parent hashes, and optional author/timestamp metadata.
- **Refs & `HEAD` (`state/refs.rs`):** `HEAD` is symbolic (`ref: refs/heads/main`) or detached (raw 64-hex commit hash). Ref files hold one lowercase hex SHA-256 hash.
- **Index (`index.rs`):** `.rusty/index` is a JSON `BTreeMap<String, IndexEntry>`. Each entry has a `blob_hash`. On Unix, `add` also stages the owner's execute bit. Executable files carry `"executable": true` in both the index and the tree. The field defaults to false and is omitted for ordinary files, preserving existing tree hashes. `status` reports permission-only changes.
- **Configuration (`.rusty/config`):** JSON object storing `"remotes"`, `"kg"`, and `"ignore"`. Unknown keys are ignored for forward compatibility.

---

## Complete CLI & Shortcut Reference

Both `rusty` and `rty` share `src/cli.rs` and `src/lib.rs`. Single-letter shortcuts work with **one or two dashes** (`-f`, `--f`, and `--force` are equivalent on `add`) and are case-sensitive per command:

| Command | Flag Shortcuts (letter → long option) |
|---|---|
| Global | `g` → `--no-graph` |
| `add` | `A` → `--all`, `u` → `--update`, `n` → `--dry-run`, `f` → `--force` |
| `graph update` | `f` → `--force` |
| `status` / `check-ignore` | `i` → `--ignored` / `v` → `--verbose` |
| `commit`, `stash`, `stash push` | `m` → `--message` |
| `stash`, `stash push` | `u` → `--include-untracked`, `k` → `--keep-index` |
| `tag` | `a` → `--annotate`, `m` → `--message`, `n` → `--notes`, `d` → `--delete` |
| `gc`, `prune` | `n` → `--dry-run`; `--expire` defaults to `14d` |
| `rm` | `c` → `--cached`, `r` → `--recursive`, `f` → `--force`, `n` → `--dry-run` |
| `branch` | `a` → `--all`, `r` → `--remote`, `m` → `--move`, `d` → `--delete`, `D` → `--force-delete` |
| `switch` | `c` → `--create`, `d` → `--detach` |
| `checkout` | `b` → `--branch`, `d` → `--detach` |
| `log` | `n` → `--max-count`, `a` → `--all` |
| `login` | `s` → `--server` |
| `diff` | `c` → `--cached`, `a` → `--algorithm`, `u` → `--context`, `M` → `--find-renames`, `r` → `--rename-similarity`, `m` → `--minimal`, `w` → `--ignore-whitespace`, `S` → `--semantic`, `f` → `--format`, `s` → `--stat`, `n` → `--numstat`, `j` → `--json`, `C` → `--color` |
| `merge` | `a` → `--abort`, `s` → `--semantic-check`, `m` → `--allow-missing-graph` |
| `blame` | `L` → `--line-range`, `f` → `--first-parent`, `s` → `--short`, `m` → `--show-message`, `w` → `--working-tree`, `j` → `--json` |
| `stash show` | `p` → `--patch` |
| `rebase` | `i` → `--interactive`, `o` → `--onto`, `c` → `--continue`, `s` → `--skip`, `a` → `--abort`, `n` → `--dry-run`, `j` → `--json` |
| `reset` | `r` → `--move-ref`, `i` → `--index`, `w` → `--worktree`, `s` → `--soft`, `m` → `--mixed`, `H` → `--hard` |
| `reset`, `recover reset` | `n` → `--dry-run`, `j` → `--json`, `y` → `--yes` |
| `fsck` | `d` → `--dangling`, `u` → `--unreachable`, `c` → `--connectivity-only`, `s` → `--strict`, `l` → `--lost-found`, `j` → `--json` |
| `graph status` | `s` → `--stats`, `j` → `--json` |
| `graph index` | `i` → `--no-ignore` |
| `graph hook` | `c` → `--commit`, `f` → `--file`, `s` → `--stdin` |
| `graph export`, `graph mcp` | `f` → `--format`, `n` → `--max-nodes`; export also accepts `e` → `--edges`, `E` → `--max-edges` |
| `graph query neighborhood`, `impact` | `d` → `--depth`, `n` → `--max-nodes`, `f` → `--format`, `p` → `--pick`, `a` → `--all` (`neighborhood`: `D` → `--direction`, `e` → `--edges`; `impact`: `s` → `--include-structural`) |
| `graph query overview` | `m` → `--max-modules`, `f` → `--format` |
| `graph query symbol` / `callers` | `p` → `--pick`, `f` → `--format` (`callers`: `n` → `--max-nodes`) |
| `graph query callchain` | `F` → `--from`, `t` → `--to`, `d` → `--max-depth`, `p` → `--max-paths`, `f` → `--format` |

### Local command behavior

- **Initialization:** `repository::initialize` validates the branch before creating the target. Only recognized empty layouts and initialization temp files are accepted on retry. Bare layouts have `rusty-bare` and `format` markers, use the target as their metadata root and skip worktree and graph initialization.
- **Interactive selection (`prompt.rs`):** file decisions and Myers text edits construct an in-memory selection. `add` updates staging, `restore` edits the selected destination and `clean` confirms removals. Transactions validate selected working versions before destructive changes.
- **Commit:** `-a` stages tracked changes in memory. The index and branch are published together after validation, editing and signing. `-S` stores an ASCII-armored detached GnuPG signature over the compact stored-commit JSON before insertion of the final `signature` field.
- **Configuration:** `config.rs` overlays repository settings on `~/.rustyconfig`. Section checks and typed deserialization validate writes, including remote updates. `--show-origin` reports the selected file.

- **Interactive rebase (`rebase/interactive.rs`):** `-i` edits the linear replay sequence. `RUSTY_SEQUENCE_EDITOR` or `GIT_SEQUENCE_EDITOR` overrides the message editor (`RUSTY_EDITOR`, `GIT_EDITOR`, `VISUAL`, `EDITOR`). The plan accepts `pick`, `reword`, `squash`, `fixup`, `drop` and their one-letter forms. Reworded messages and fold actions persist in `REBASE_STATE.edits` across conflict stops. A fold uses the previous replayed commit's parent and author.
- **Replay (`cherry_pick.rs`, `revert.rs`):** reverse the patch for revert. A conflict journals provisional files and the index together with `REPLAY_STATE` (original branch, HEAD, target and direction) and `MERGE_STATE`. `--continue` validates staged resolutions and commits only patch paths. Abort and cherry-pick skip reconstruct the provisional snapshot and use guarded operation recovery.
- **Tags (`tag.rs`):** lightweight refs remain plain commit IDs. Annotated refs store `{target, annotation: {message, tagger, timestamp}}` as one atomically replaced JSON file. Revision parsing and integrity checks follow `target`. `show` displays annotations only for direct tag references.
- **Stash (`stash.rs`):** `-u` stores extra blobs in `worktree_files` only. `kept_index` defaults to false on older entries. When true, pop also accepts the saved index as a worktree starting point. Removing a saved file requires the captured contents and mode to still match.
- **Maintenance (`fsck.rs`):** `gc` and `prune` hold the writer lock through strict verification and collection. The traversal adds historical HEAD positions and objects younger than the retention interval to the normal roots. The sweep removes referring objects before their dependencies and rechecks hashes and modification times before unlinking.

- **History filters:** `--grep` and `--author` use case-insensitive substring matching. Paths after `--` are relative to the caller. A commit matches if any selected path changed against the first parent, or the empty tree for a root commit. Directory matches respect component boundaries. All filters run before `-n`.
- **Revision lookup:** `rev-parse` resolves all requested revisions before printing. `--short` starts at seven characters and lengthens ambiguous prefixes. `--show-toplevel` works before the first commit. The shared resolver accepts `HEAD@{n}` and ancestry suffixes such as `HEAD@{1}^`.

- **History (`log.rs`):** `log [REV]` walks both merge parents breadth-first, visiting each commit once. `A..B` excludes A and its ancestors from B's history; one omitted endpoint defaults to HEAD. Instead of a revision, `--all` starts at HEAD and all local, remote and tag refs. `--author` filters before `-n`. `--oneline` prints 12-character IDs and subjects; `--graph` includes parent IDs even for parents outside the selection.

- **Staging (`add.rs`):** `add` resolves all paths against the original index, deduplicates overlaps and publishes one index update. `-A` includes new non-ignored files; `-u` considers tracked files and conflicts only. Both default to the whole repository when no paths are given. `-n` hashes without storing blobs.
- **Removal (`rm.rs`):** `rm` journals tracked files, index and conflict state together. It requires `-r` for directories and `-f` to discard changes. `--cached` leaves files on disk, accepts missing files, and protects a staged version that differs from both HEAD and an existing working file. `--ignore-unmatch` skips unmatched names. `-n` runs the checks without committing. Neither force nor recursion permits following symlinks.
- **Branch management (`branch.rs`):** `branch --show-current` prints the attached branch or nothing when detached. `branch <name> [<revision>]` creates a ref at the start point without touching HEAD or the worktree. `branch -m [old] <new>` renames a branch (updating symbolic HEAD when active) and journals both refs; `-d` requires the branch to be merged into HEAD, while `-D` forces deletion of a non-current branch. Nested ref directories are pruned on deletion so names can be reused. Creation and reflog behavior is shared with `switch -c` and local tracking-branch creation.

- **Conflict resolution (`merge.rs`, `rebase.rs`):** `MERGE_STATE.conflicts` lists unresolved paths. The optional `text_conflicts` list retains the original text conflicts after staging. `rusty add` keeps a path unresolved if its staged text contains opening or closing conflict markers. Both `rusty commit -m "..."` and `rusty rebase --continue` check the staged content, so stage the file again after editing it. Deletion is a valid resolution.
- **Abort and skip:** `rusty merge --abort`, `rusty rebase --abort` and `rusty rebase --skip` preserve unrelated staged and unstaged changes independently. If recovery would overwrite a manual edit on an affected path, it stops and names the path. Save both versions of your work separately before restoring that path to the intended target and retrying. Skip undoes only the current replay; later commits still require a clean index and working tree.
- **Checkout and switch (`checkout.rs`):** `checkout -b` and `switch -c` create and switch in one transaction, preserving staged and unstaged edits at the current commit and refusing dirty trees or untracked collisions when changing revisions. Both commands resolve `refs/heads/<name>` as a local branch. New branch names cannot start with `refs/`. Short names can create a local branch from `origin/<branch>`. Use `checkout <commit>` or `--detach` to detach HEAD.
- **Path checkout (`restore.rs`):** `checkout [<revision>] -- <paths>` requires at least one path and validates the batch before writing. It restores working files and Unix executable bits from the index or the specified revision. Neither form writes the index or HEAD.
- **Clean (`clean.rs`):** previews and removals protect `.rustyignore` and `.gitignore` at every directory depth so later runs still honor the same rules.
- **Integrity audit (`fsck.rs`):** verifies object hashes, refs, and graph connectivity. Supports `--dangling false`, `--unreachable`, `--connectivity-only`, `--strict` (extra entry-name, hash-syntax, and commit-message checks), `--lost-found`, and `--json`. Exits non-zero on errors.

---

## Remote Synchronization Protocol

Remote commands talk to a JSON REST backend via `reqwest` (no external shell execution).

### Endpoints & Auth

| Method | Path | Purpose |
|---|---|---|
| `POST` | `/api/v1/auth/cli/login` | Verify email + PAT (fallbacks: `/api/v1/auth/cli-login`, `/auth/verify-token`) |
| `GET` / `POST` | `<repo>/refs` | List all remote branches or update one branch ref |
| `GET` | `<repo>/objects/<hash>/exists` | Single-object existence check |
| `POST` / `GET` | `<repo>/objects` / `<repo>/objects/<hash>` | Upload or download one object |
| `POST` | `<repo>/objects/batch-{check,store,get}` | Batch operations (100 objects/chunk on push, automatic per-object fallback) |

Credentials are stored at `~/.rusty/credentials.json` (`0600` on Unix) and sent via `Authorization: Bearer <PAT>`, `X-Rusty-Email`, and `X-Rusty-Token`. Non-loopback authentication requires HTTPS, and HTTP requests disable proxies (`no_proxy()`).

### Wire Encoding & Sync Rules

- Objects are transferred as JSON with `type`, `hash`, `data` (base64), and `encoding: "base64"`. Downloaded objects verify their SHA-256 hash against the requested digest (both base64-encoded and legacy raw UTF-8 payloads).
- **`push`:** requires an attached `HEAD`, collects all reachable objects, batch-checks missing hashes, uploads in chunks of 100, and updates the remote ref (reporting `409`/`400` conflicts). No force-push or multi-branch push.
- **`fetch`:** downloads commits → trees → blobs level by level, validates branch names, atomically updates `refs/remotes/origin/*`, and prunes deleted remote branches.
- **`pull`:** runs `fetch` followed by `merge origin/<current-branch>`.
- **`clone`:** creates the target directory, initializes, configures `origin`, fetches, and checks out `main`, `master`, or the first remote branch.

---

## Security & Trust Boundary

- `path_check.rs`: rejects absolute paths, `..` traversal, path separators in tree entries, metadata paths during restore/reset, symlinks, and special files.
- `safe_join` guards all working-tree writes across merge, checkout, and reset.
- All downloaded object hashes and remote branch names are validated before becoming filesystem paths.
- Advisory locking (`state/lock.rs`), atomic writes (`state/index.rs`), checksummed reset backups (`state/operation.rs`), and `0600` credential permissions protect local state.

---

## Contributor Reading Order & Extending Rusty

### Suggested Reading Order

1. `cli.rs` and `lib.rs` — command surface and shared dispatch.
2. `repository.rs`, `objects.rs`, `tree.rs`, `commit.rs` — content-addressed object model.
3. [`state/`](state/README.md) — locking, atomic writes, transactions, journals, recovery.
4. [`reset/`](reset/README.md) — plan-oriented reset and recovery.
5. `merge.rs` — three-way reconciliation.
6. `push.rs`, `fetch.rs`, `pull.rs`, `clone.rs`, `remote.rs`, `auth.rs` — remote REST protocol.
7. [`diff/`](diff/README.md) — revision resolution, line algorithms, renderers, semantic layer.
8. [`codegraph/`](codegraph/README.md) — lifecycle hooks and `kg` bridge.
9. [`../kg/README.md`](../kg/README.md) and [`../kg/src/mcp/README.md`](../kg/src/mcp/README.md) — knowledge-graph engine and MCP server.

### How to Add a CLI Command

1. Add a variant to `Commands` in `src/cli.rs`.
2. Implement the module and handler in `src/`.
3. Dispatch it in `src/lib.rs` so both `rusty` and `rty` support it.
4. Add unit/integration tests and update the relevant folder `README.md` if behavior or schemas change.
