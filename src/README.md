# `src/` — Rusty Core Architecture, CLI & Protocol Reference

This directory implements Rusty's distributed version control core, command-line dispatch (`rusty` and `rty`), remote HTTP sync client, and embedded knowledge-graph integration.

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
├── lock                       # PID + timestamp of active writer
├── transactions/active.json   # Undo journal for multi-file VCS steps
├── operations/
│   ├── active.json            # Durable reset operation journal
│   └── <operation-id>/backups/{files/..., index, last-reset}
├── ledger/operations.jsonl    # Append-only operation history
├── refs/recover/last-reset    # Undo pointer for the last ref-moving reset
└── lost-found/{commits,other} # Dangling objects recovered by `fsck --lost-found`
```

---

## The Object Model

- **Blobs (`objects.rs`):** `rusty hash-object <file>` hashes raw bytes with SHA-256 and stores them under `.rusty/objects/blobs/<hash>`. Identical content is deduplicated automatically.
- **Trees (`tree.rs`):** `rusty write-tree` converts the index into JSON directory catalogs mapping entry names to blob and subtree hashes. Entry names are validated against traversal (`..`) and separator attacks before writing or flattening.
- **Commits (`commit.rs`):** JSON manifests recording root tree hash, message, zero or more parent hashes, and optional author/timestamp metadata.
- **Refs & `HEAD` (`state/refs.rs`):** `HEAD` is symbolic (`ref: refs/heads/main`) or detached (raw 64-hex commit hash). Ref files hold one lowercase hex SHA-256 hash.
- **Index (`index.rs`):** `.rusty/index` is a JSON `BTreeMap<String, IndexEntry>` (`{"entries": {"path": {"blob_hash": "..."}}}`). `rusty status` compares `HEAD`, the index, and the working tree.
- **Configuration (`.rusty/config`):** JSON object storing `"remotes"`, `"kg"`, and `"ignore"`. Unknown keys are ignored for forward compatibility.

---

## Complete CLI & Shortcut Reference

Both `rusty` and `rty` share `src/cli.rs` and `src/lib.rs`. Single-letter shortcuts work with **one or two dashes** (`-f`, `--f`, and `--force` are equivalent on `add`) and are case-sensitive per command:

| Command | Flag Shortcuts (letter → long option) |
|---|---|
| Global | `g` → `--no-graph` |
| `add`, `graph update` | `f` → `--force` |
| `status` / `check-ignore` | `i` → `--ignored` / `v` → `--verbose` |
| `commit` | `m` → `--message`, `a` → `--all` (also `--amend`, `--allow-empty`) |
| `log` | `n` → `--max-count`, `a` → `--all` (also `--oneline`) |
| `rm` | `c` → `--cached`, `r` → `--recursive`, `f` → `--force` |
| `branch` | `a` → `--all`, `r` → `--remote`, `d` → `--delete`, `D` → `--force-delete`, `m` → `--move` (also `--show-current`) |
| `tag` | `d` → `--delete`, `f` → `--force` |
| `cherry-pick` | `a` → `--abort`, `c` → `--continue` |
| `checkout` | `b` → create branch (also `--detach`, `-- <paths...>`) |
| `login` | `s` → `--server`, `e` → `--email` (also `--token-stdin` / `RUSTY_TOKEN`) |
| `logout` | `s` → `--server`, `a` → `--all` |
| `whoami` | `j` → `--json` |
| `remote` | `list` (`v` → `--verbose`), `add`, `set-url`, `remove` (`rm`), `rename`, `show` |
| `push` | `a` → `--all`, `u` → `--set-upstream`, `n` → `--dry-run` |
| `fetch` | `b` → `--branch`, `n` → `--dry-run` |
| `clone` | `b` → `--branch` (also `--no-checkout`) |
| `diff` | `c` → `--cached`, `a` → `--algorithm`, `u` → `--context`, `M` → `--find-renames`, `r` → `--rename-similarity`, `m` → `--minimal`, `w` → `--ignore-whitespace`, `S` → `--semantic`, `f` → `--format`, `s` → `--stat`, `n` → `--numstat`, `j` → `--json`, `C` → `--color` |
| `pull` | `r` → `--rebase`, `s` → `--semantic-check`, `m` → `--allow-missing-graph` (also `--ff-only`) |
| `merge` | `a` → `--abort`, `s` → `--semantic-check`, `m` → `--allow-missing-graph` |
| `blame` | `L` → `--line-range`, `f` → `--first-parent`, `s` → `--short`, `m` → `--show-message`, `w` → `--working-tree`, `j` → `--json` |
| `stash`, `stash push` | `m` → `--message` |
| `stash show` | `p` → `--patch` |
| `rebase` | `o` → `--onto`, `c` → `--continue`, `s` → `--skip`, `a` → `--abort`, `n` → `--dry-run`, `j` → `--json` |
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

### Merge, Stash, Rebase & `fsck` Behavior

- **Three-way merge (`merge.rs`):** finds a BFS common ancestor, classifies conflicts as both-modified, modify-delete, both-added, or binary (binary conflicts keep "ours"; text conflicts write markers and record `MERGE_STATE`). Staging a conflicted path clears it from `MERGE_STATE` so `rusty commit` can complete the merge.
- **Checkout (`checkout.rs`):** switches branches (creating a local branch from `origin/<branch>` if absent) and refuses to overwrite dirty tracked files or colliding untracked files.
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
- **`push`:** defaults to the branch's configured upstream (or `origin`) and attached `HEAD` branch (or accepts `[remote] [branch]`, `--all`, `--set-upstream`/`-u`, and `--dry-run`/`-n`). Collects reachable objects, batch-checks missing hashes (supporting `existing_typed`), uploads in chunks of 100, updates the remote ref, and updates local `refs/remotes/<remote>/<branch>`.
- **`fetch`:** defaults to `origin` (or accepts `[remote]`, `--branch`/`-b`, and `--dry-run`/`-n`). Downloads commits → trees → blobs level by level, validates branch names, atomically updates `refs/remotes/<remote>/*`, and prunes deleted remote branches.
- **`pull`:** runs `fetch` followed by `merge` (or `--rebase` / `--ff-only`) against `<remote>/<branch>`, honoring `--semantic-check` and `--allow-missing-graph`.
- **`clone`:** creates the target directory (with automatic cleanup on failure), initializes, configures `origin`, fetches, and checks out `--branch` (or `main`/`master`/first branch, unless `--no-checkout` is set).

---

## Security & Trust Boundary

- `path_check.rs`: rejects absolute paths, `..` traversal, path separators in tree entries, metadata paths during restore/reset, symlinks, and special files.
- `safe_join` guards all working-tree writes across merge, checkout, and reset.
- All downloaded object hashes and remote branch names are validated before becoming filesystem paths.
- Advisory locking (`state/lock.rs`), atomic writes (`state/index.rs`), checksummed reset backups (`state/operation.rs`), and atomic `0600` credential storage (`auth.rs`) protect local state.
- See [`SECURITY_PATCHES.md`](../SECURITY_PATCHES.md) for the recorded security patch ledger and logging rules, and [`FEATURE_LOG.md`](../FEATURE_LOG.md) for the feature changelog ledger.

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
4. Add unit/integration tests and update the relevant folder `README.md` (and `md/` guides if behavior or schemas change).
