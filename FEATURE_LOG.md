# Feature Changelog Ledger

A chronological, append-only ledger of user-facing features and enhancements implemented in **Rusty** and its embedded **KG** engine.

---

## Logging Rules & Format Standard

All maintainers and contributors adding new capabilities must follow these rules so the feature history remains consistent, discoverable, and easy to audit.

### 1. Identifier & Ordering Rules
- **ID format:** `FEAT-YYYY-NNN` (e.g., `FEAT-2026-001`), using a zero-padded 3-digit sequence per calendar year. IDs are strictly monotonic and never reused.
- **Ordering:** Keep entries in **reverse-chronological order** (newest feature at the top of the ledger).
- **Immutability:** Never delete or rewrite historical entries. If a feature is later changed, deprecated, or replaced, add a `Superseded by` or `Updated by` note to the metadata table and record a new `FEAT-YYYY-NNN` entry.

### 2. Category Tags

| Category | Scope |
|---|---|
| **Accounts** | `login`, `logout`, `whoami`, credential storage, authentication UX |
| **Remote** | `remote`, `push`, `fetch`, `pull`, `clone`, tracking refs, sync protocol |
| **VCS Core** | `init`, `add`, `rm`, `status`, `commit`, `branch`, `checkout`, `merge`, `rebase`, `stash`, `reset`, `fsck`, `diff`, `blame` |
| **Knowledge Graph** | `kg` indexing, parsers, resolver, storage, queries, exports, semantic merge/diff |
| **MCP** | `rusty graph mcp` / `kg mcp` protocol, tools, views, budgets |
| **TUI** | Ratatui views, keybindings, modals, output capture |
| **CLI & Ergonomics** | Flags, aliases, shortcuts, machine-readable JSON outputs |

### 3. Mandatory Entry Structure & Hygiene
- **Required metadata table fields:** `Feature ID`, `Date (UTC)`, `Category`, `Status` (`Implemented` | `Experimental` | `Deprecated` | `Superseded`), `Components`, `User Surface`, `Verification`.
- **Required subsections:** `Summary`, `Motivation`, `Behavior & Usage`, `Verification & Tests`.
- **Accuracy:** Only cite exact CLI flags, file paths, symbol names, configuration keys, and test results directly verified in the repository.
- **Test gate:** An entry may only be marked `Status: Implemented` after automated unit/integration tests covering both normal paths and edge/error cases pass.

### 4. Entry Template

```markdown
## FEAT-YYYY-NNN — Short Feature Title

| Field | Value |
|---|---|
| **Date (UTC)** | `YYYY-MM-DD` |
| **Category** | `Accounts` \| `Remote` \| `VCS Core` \| `Knowledge Graph` \| `MCP` \| `TUI` \| `CLI & Ergonomics` |
| **Status** | `Implemented` |
| **Components** | `path/to/file.rs` |
| **User Surface** | Commands / flags / config keys introduced |
| **Verification** | Exact test names & suite results |

### Summary
One to two sentences describing what the feature does.

### Motivation
What workflow gap or limitation this solves.

### Behavior & Usage
- Concise bullets or examples showing flags, defaults, and edge cases.

### Verification & Tests
- Automated tests verifying the feature and backwards compatibility.
```

---

## Feature Log

## FEAT-2026-009 — Complete Removal of Interactive TUI & TUI Crates

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `CLI & Ergonomics` |
| **Status** | `Implemented` |
| **Components** | [`Cargo.toml`](Cargo.toml), [`Cargo.lock`](Cargo.lock), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs), [`src/status.rs`](src/status.rs) |
| **User Surface** | Removed `rusty tui` / `rty tui`, removed default no-arg TUI launch, required subcommand on bare `rusty`/`rty` |
| **Verification** | `cargo test --locked --offline --no-fail-fast`, `cargo test --locked --offline --no-fail-fast --no-default-features`, `tests/cli.rs` |

### Summary
Removed the `src/tui/` module, `rusty tui` CLI subcommand, and `ratatui` / `crossterm` dependencies completely so Rusty builds and operates strictly as a CLI and MCP binary.

### Motivation
Simplify the codebase, eliminate TUI terminal/crossterm/ratatui crate dependencies, and focus exclusively on the CLI, VCS core, remote sync, and knowledge-graph/MCP interfaces.

### Behavior & Usage
- Deleted `src/tui/` (`app.rs`, `capture.rs`, `mod.rs`, `README.md`, `state.rs`, `theme.rs`, `ui.rs`).
- Removed `Commands::Tui` and changed `Cli::command` from `Option<Commands>` to required `Commands` so invoking `rusty` or `rty` without a subcommand displays CLI usage/help instead of launching a terminal UI.
- Replaced `crossterm::style::Stylize` in `src/status.rs` with direct ANSI color formatting matching `src/diff/renderer.rs`, and removed `ratatui` and `crossterm` from `Cargo.toml` and `Cargo.lock`.

### Verification & Tests
- Verified all CLI, unit, integration, and documentation checks compile and pass with `--locked --offline` after refreshing `Cargo.lock`.

---

## FEAT-2026-008 — Commit Options (`-a`, `--amend`, `--allow-empty`), `log` Flags, `show` & `rev-parse`

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `VCS Core` |
| **Status** | `Implemented` |
| **Components** | [`src/commit.rs`](src/commit.rs), [`src/log.rs`](src/log.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `commit [-a\|--all] [--amend] [--allow-empty]`, `log [<rev>] [-n\|--max-count N] [--oneline] [-a\|--all]`, `show [<rev>]`, `rev-parse <rev> [--short \| --abbrev-ref]` |
| **Verification** | `rm_worktree_commit_options_log_show_and_rev_parse` |

### Summary
Added tracked-file auto-staging, commit amending, empty commits, non-interactive `log` filtering/formatting, `rusty show`, and `rusty rev-parse`.

### Motivation
Common day-to-day workflows (amending commit messages, auto-staging modified tracked files, viewing diffs for a specific commit, scripting hash lookups, and viewing more than 5 commits) previously required manual workarounds.

### Behavior & Usage
- `rusty commit -m "<msg>" [-a|--all] [--amend] [--allow-empty]` (`--amend` refuses during an active merge/cherry-pick).
- `rusty log [<rev>] [-n|--max-count <N>] [--oneline] [-a|--all]` (plain `rusty log` retains top-5 + interactive TTY search).
- `rusty show [<rev>]` prints commit metadata and unified diff against the first parent (or empty tree for root commits).
- `rusty rev-parse <rev> [--short | --abbrev-ref]` resolves any revision to a 64-hex hash, 8-char prefix, or symbolic branch/tag name.

### Verification & Tests
- Added `rm_worktree_commit_options_log_show_and_rev_parse` in `tests/phase1.rs`.

---

## FEAT-2026-007 — Working-Tree `rm`, Full `branch` Lifecycle & Expanded `checkout` Modes

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `VCS Core` |
| **Status** | `Implemented` |
| **Components** | [`src/rm.rs`](src/rm.rs), [`src/branch.rs`](src/branch.rs), [`src/checkout.rs`](src/checkout.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `rm [-f\|--force] [-r] <path>`, `branch [<name> [<start>]] [-d\|-D] [-m] [--show-current]`, `checkout [-b <new> [<start>]] [--detach] [-- <paths...>]` |
| **Verification** | `branch_start_point_delete_rename_and_show_current`, `checkout_create_detach_and_restore_paths`, `rm_worktree_commit_options_log_show_and_rev_parse` |

### Summary
Added full local branch lifecycle management (`start-point`, `-d`/`-D`, `-m`, `--show-current`), `checkout -b`/`--detach`/`-- <paths...>`, and safe working-tree `rusty rm`.

### Motivation
`branch`, `checkout`, and `rm` previously supported only creation/listing, branch switching, and `--cached` index removal.

### Behavior & Usage
- `rusty rm [-r] [-f|--force] <path>`: removes tracked files from both index and working tree via `Transaction` (refusing staged/modified changes unless `-f` is passed).
- `rusty branch`: supports `<name> [<start-point>]`, `-d`/`-D` (enforcing merge ancestry on `-d` and pruning `.rusty/config` upstreams), `-m [<old>] <new>`, and `--show-current`.
- `rusty checkout`: supports `-b <new> [<start>]`, `--detach` (and commit/tag detached checkout), and `-- <paths...>` to restore working-tree files from the index.

### Verification & Tests
- Added `branch_start_point_delete_rename_and_show_current`, `checkout_create_detach_and_restore_paths`, and `rm_worktree_commit_options_log_show_and_rev_parse` in `tests/phase1.rs`.

---

## FEAT-2026-006 — `cherry-pick` Command with Conflict Resolution & Knowledge-Graph Hook

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `VCS Core` |
| **Status** | `Implemented` |
| **Components** | [`src/cherry_pick.rs`](src/cherry_pick.rs), [`src/rebase.rs`](src/rebase.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `rusty cherry-pick [<commit> \| --continue \| --abort]` |
| **Verification** | `cherry_pick_clean_and_conflict_continue_abort` |

### Summary
Implemented `rusty cherry-pick` reusing `rebase::plan_cherry_pick`, complete with conflict marker staging (`MERGE_HEAD`/`MERGE_STATE`), `--continue`/`--abort`, and `codegraph::on_cherry_pick` synchronization.

### Motivation
`src/codegraph/hooks.rs` already exposed `on_cherry_pick`, and `src/rebase.rs` already contained three-way commit replay logic, but users had no CLI command to apply an individual commit onto `HEAD`.

### Behavior & Usage
- `rusty cherry-pick <rev>`: replays a single non-merge commit onto attached `HEAD`, committing cleanly when conflict-free or pausing with `MERGE_STATE` on conflicts.
- `rusty cherry-pick --continue` / `--abort`: finalizes resolved conflicts or restores the pre-operation tree cleanly.

### Verification & Tests
- Added `cherry_pick_clean_and_conflict_continue_abort` in `tests/phase1.rs`.

---

## FEAT-2026-005 — Lightweight `tag` Management & Tag Revision Resolution

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `VCS Core` |
| **Status** | `Implemented` |
| **Components** | [`src/tag.rs`](src/tag.rs), [`src/state/revision.rs`](src/state/revision.rs), [`src/state/transaction.rs`](src/state/transaction.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `rusty tag [<name> [<rev>]] [-d\|--delete] [-f\|--force]` |
| **Verification** | `tag_create_list_delete_resolve_and_fsck` |

### Summary
Implemented lightweight tag creation, listing, overwriting, and deletion under `.rusty/refs/tags/`, wired `codegraph::on_tag`, and enabled tag resolution across all revision-accepting commands.

### Motivation
`roots.rs` and `codegraph::hooks` already supported `refs/tags/` and `on_tag`, but users had no CLI `tag` command or revision-parser support for tag names.

### Behavior & Usage
- `rusty tag`: lists tags alphabetically.
- `rusty tag <name> [<rev>] [-f|--force]`: validates tag names against traversal/ambiguous syntax and atomically writes `refs/tags/<name>`.
- `rusty tag -d <name>`: deletes an existing tag atomically.
- Tag names resolve anywhere `resolve_revision` is used (`diff`, `log`, `show`, `blame`, `checkout`, `branch`, `reset`, `rev-parse`, `fsck`).

### Verification & Tests
- Added `tag_create_list_delete_resolve_and_fsck` in `tests/phase1.rs`.

---

## FEAT-2026-004 — Multi-Remote Tracking, Branch Upstreams & `push`/`fetch`/`pull`/`clone` Options

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `Remote` |
| **Status** | `Implemented` |
| **Updated by** | `FEAT-2026-009` (`src/tui/state.rs` removed) |
| **Components** | [`src/fetch.rs`](src/fetch.rs), [`src/push.rs`](src/push.rs), [`src/pull.rs`](src/pull.rs), [`src/clone.rs`](src/clone.rs), [`src/branch.rs`](src/branch.rs), [`src/checkout.rs`](src/checkout.rs), [`src/state/transaction.rs`](src/state/transaction.rs), `src/tui/state.rs` (removed), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `push [remote] [branch] [-a\|--all] [-u\|--set-upstream] [-n\|--dry-run]`, `fetch [remote] [-b\|--branch] [-n\|--dry-run]`, `pull [remote] [branch] [-r\|--rebase] [--ff-only]`, `clone [-b\|--branch] [--no-checkout]`, `.rusty/config` `"upstreams"` |
| **Verification** | `multi_remote_fetch_dry_run_branch_filter_push_options_and_upstreams`, `pull_supports_remote_branch_ff_only_and_rebase`, `clone_supports_branch_and_no_checkout` |

### Summary
Generalized remote synchronization beyond hardcoded `origin`, added branch upstream tracking in `.rusty/config`, and implemented standard multi-branch, dry-run, rebase, fast-forward-only, and checkout options across `push`, `fetch`, `pull`, `clone`, `branch`, `checkout`, and TUI status.

### Motivation
Users could configure named remotes via `rusty remote add` but could not fetch from, push to, pull from, or inspect tracking branches for any remote other than `origin`, nor preview/customize sync operations (`--dry-run`, `--rebase`, `--ff-only`, `--all`, `-u`, `-b`, `--no-checkout`).

### Behavior & Usage
- **Multi-remote refs:** `Transaction` and `fetch` now support `refs/remotes/<remote>/<branch>`, `branch -r` lists `<remote>/<branch>` across all remotes, and `checkout <branch>` auto-tracks unique branches from non-`origin` remotes (recording their upstream).
- **`push`:** `rusty push [remote] [branch] [--all|-a] [--set-upstream|-u] [--dry-run|-n]`; defaults to the branch's configured upstream (or `origin`) and updates local `refs/remotes/<remote>/<branch>` on success.
- **`fetch`:** `rusty fetch [remote] [--branch|-b <name>] [--dry-run|-n]`; `--branch` fetches a single remote branch without pruning sibling tracking refs.
- **`pull`:** `rusty pull [remote] [branch] [--rebase|-r] [--ff-only]`; `--ff-only` fails cleanly on diverged history and `--rebase` replays local commits onto `refs/remotes/<remote>/<branch>`.
- **`clone`:** `rusty clone <url> [dir] [--branch|-b <name>] [--no-checkout]`; supports checking out a specific branch or fetching refs/objects with an empty working tree.

### Verification & Tests
- Added `multi_remote_fetch_dry_run_branch_filter_push_options_and_upstreams`, `pull_supports_remote_branch_ff_only_and_rebase`, and `clone_supports_branch_and_no_checkout` in `tests/phase0.rs`.

---

## FEAT-2026-003 — Full Remote Management (`list`, `set-url`, `remove`, `rename`, `show`)

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `Remote` |
| **Status** | `Implemented` |
| **Components** | [`src/remote.rs`](src/remote.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `rusty remote [list [-v] \| add \| set-url \| remove\|rm \| rename \| show]` |
| **Verification** | `remote_management_list_set_url_rename_show_and_remove` |

### Summary
Expanded `rusty remote` from `add`-only into full lifecycle management (`list`, `set-url`, `remove`/`rm`, `rename`, and `show`), with bare `rusty remote` defaulting to `list`.

### Motivation
Users previously had to manually edit `.rusty/config` JSON and delete `.rusty/refs/remotes/*` files by hand to inspect, rename, change URLs for, or remove configured remotes.

### Behavior & Usage
- `rusty remote` / `rusty remote list [-v|--verbose]`: lists configured remotes alphabetically (with URLs under `-v`).
- `rusty remote set-url <name> <url>`: updates an existing remote URL (validating with `authenticated_url`).
- `rusty remote remove <name>` (alias `rm`): removes the remote from `.rusty/config`, prunes any matching `"upstreams"` entries, and safely deletes regular files under `refs/remotes/<name>/` (refusing symlinks).
- `rusty remote rename <old> <new>`: renames the remote in `"remotes"` and `"upstreams"` and moves `refs/remotes/<old>` to `refs/remotes/<new>`.
- `rusty remote show [name]`: displays URLs and local tracking branches per remote.

### Verification & Tests
- Added `remote_management_list_set_url_rename_show_and_remove` in `tests/phase0.rs`.

---

## FEAT-2026-002 — Non-Interactive `login`, Per-Server `logout`, and Scriptable `whoami --json`

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `Accounts` |
| **Status** | `Implemented` |
| **Components** | [`src/auth.rs`](src/auth.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `rusty login [-s\|--server] [-e\|--email] [--token-stdin]` / `RUSTY_TOKEN`, `rusty logout [-s\|--server] [-a\|--all]`, `rusty whoami [-j\|--json]` |
| **Verification** | `non_interactive_login_whoami_json_and_per_server_logout` |

### Summary
Added non-interactive authentication via `--email`/`--token-stdin` and `RUSTY_TOKEN`, per-server selective `logout --server`, and redacted JSON output for `whoami --json`.

### Motivation
CI jobs and multi-server workflows lacked non-interactive login, could not sign out of a single server without deleting all stored logins, and could not parse `whoami` cleanly in scripts.

### Behavior & Usage
- `rusty login --server <url> --email <email> --token-stdin`: reads the PAT from `stdin` non-interactively (or reads `RUSTY_TOKEN` when set alongside `--email`).
- `rusty logout --server <url>`: removes only that server's entry from `~/.rusty/credentials.json` and promotes a remaining server if present; `rusty logout` / `--all` clears all stored credentials.
- `rusty whoami --json` (`-j`): outputs `{"authenticated", "active", "servers"}` with `email`, `username`, and `server` (never exposing `token`).

### Verification & Tests
- Added `non_interactive_login_whoami_json_and_per_server_logout` in `tests/phase0.rs`.

---

## FEAT-2026-001 — Semantic Check & Graph-Fallback Flags for `rusty pull`

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Category** | `Remote` |
| **Status** | `Implemented` |
| **Components** | [`src/pull.rs`](src/pull.rs), [`src/cli.rs`](src/cli.rs), [`src/lib.rs`](src/lib.rs) |
| **User Surface** | `rusty pull [-s\|--semantic-check <off\|warn\|strict>] [-m\|--allow-missing-graph]` |
| **Verification** | `pull_respects_semantic_check_and_allow_missing_graph` |

### Summary
Exposed `--semantic-check` (`-s`) and `--allow-missing-graph` (`-m`) on `rusty pull` with parity to `rusty merge`.

### Motivation
Repositories configured with `kg.semantic_check = "strict"` previously could not bypass a missing/unusable graph or override the policy during `rusty pull`, forcing users into manual `fetch` + `merge` steps.

### Behavior & Usage
- `rusty pull --semantic-check off|warn|strict` overrides `.rusty/config`'s `kg.semantic_check` for the merge step.
- `rusty pull --allow-missing-graph` downgrades a missing/unusable graph store to an advisory even in `strict` mode.

### Verification & Tests
- Added `pull_respects_semantic_check_and_allow_missing_graph` in `tests/codegraph.rs`.
