# Security Patches Log

A chronological, append-only ledger of security patches and hardening changes applied to **Rusty** and its embedded **KG** engine.

---

## Logging Rules & Format Standard

All maintainers and contributors adding security fixes must follow these rules so the log remains consistent, auditable, and easy to reference.

### 1. Identifier & Ordering Rules
- **ID format:** `SEC-YYYY-NNN` (e.g., `SEC-2026-001`), using a zero-padded 3-digit sequence per calendar year. IDs are strictly monotonic and never reused.
- **Ordering:** Keep entries in **reverse-chronological order** (newest patch at the top of the log).
- **Immutability:** Never delete or rewrite historical entries to hide past behavior. If a patch is later replaced or reverted, add a `Superseded by` or `Reverted by` note to the metadata table and record a new `SEC-YYYY-NNN` entry.

### 2. Severity Classification

| Severity | Criteria |
|---|---|
| **Critical** | Unauthenticated remote code execution, arbitrary filesystem write outside repository/store bounds, or silent history/credential compromise. |
| **High** | Authentication/TLS downgrade, credential disclosure (e.g., world-readable files, redirect leakage), symlink traversal bypass, or integrity verification bypass. |
| **Medium** | Partial validation gap, cross-type object confusion, state corruption on failure, or local DoS/unbounded resource usage. |
| **Low** | Information exposure in local UI/logs, missing input validation caught later by downstream checks, or non-atomic metadata edges. |
| **Hardening** | Defense-in-depth improvements that eliminate unsafe patterns or duplicate security-sensitive code paths without a direct exploit path. |

### 3. Mandatory Entry Structure & Hygiene
- **Required metadata table fields:** `Patch ID`, `Date (UTC)`, `Severity`, `Status` (`Patched` | `Mitigated` | `Superseded`), `Components`, `Affected Surface`, `Verification`.
- **Required subsections:** `Summary`, `Vulnerability / Risk`, `Patch Details`, `Verification & Tests`.
- **Accuracy & redaction:** Only record file paths, symbol names, behaviors, and test results directly verified in the repository. Never commit real credentials, tokens, private URLs, or exploit payloads targeting third-party systems.
- **Test gate:** An entry may only be marked `Status: Patched` after automated regression tests (covering both rejection of the unsafe input and normal functionality) pass.

### 4. Entry Template

```markdown
## SEC-YYYY-NNN — Short Descriptive Title

| Field | Value |
|---|---|
| **Date (UTC)** | `YYYY-MM-DD` |
| **Severity** | `Critical` \| `High` \| `Medium` \| `Low` \| `Hardening` |
| **Status** | `Patched` |
| **Components** | `path/to/file.rs` |
| **Affected Surface** | Subcommands / endpoints / state touched |
| **Verification** | Exact test names & suite results |

### Summary
One to two sentences explaining what changed.

### Vulnerability / Risk
What could go wrong before the patch and under which conditions.

### Patch Details
- Concrete code/behavior changes made.

### Verification & Tests
- Regression tests added or updated and observed pass status.
```

---

## Security Patch Log

## SEC-2026-006 — Symlink & Path-Containment Hardening in Local `add`, `blame`, `stash`, and `fsck`

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Severity** | `Medium` |
| **Status** | `Patched` |
| **Components** | [`src/add.rs`](src/add.rs), [`src/blame.rs`](src/blame.rs), [`src/stash.rs`](src/stash.rs), [`src/fsck.rs`](src/fsck.rs) |
| **Affected Surface** | `rusty add`, `rusty blame --working-tree`, `rusty stash`, `rusty fsck` |
| **Verification** | `add_blame_and_stash_reject_symlinks` |

### Summary
Closed symlink-following gaps in explicit `rusty add` and `rusty blame --working-tree`, and routed `stash::save_store` and `fsck` `HEAD` checks through `safe_join`.

### Vulnerability / Risk
- `add_file` in `src/add.rs` called `canonicalize()` before checking `symlink_metadata`, allowing an explicit `rusty add <symlink>` pointing to an in-repo file or directory to follow the link and stage its target instead of refusing symlinks.
- `run_blame` and `resolve_repo_rel_path` in `src/blame.rs` resolved symlinks via `canonicalize_deepest_existing` and read working-tree files via `repo_root.join(rel_path)` instead of `safe_join` + `symlink_metadata`, allowing `blame --working-tree` on a symlinked file to inspect its target rather than rejecting the symlink.
- `stash::save_store` and `fsck` `HEAD` existence check used raw `.join(...)` rather than `safe_join`.

### Patch Details
- Added explicit `fs::symlink_metadata` rejection for symlinks in `src/add.rs` plus `safe_join(&repo_root, &rel_path)` verification before staging.
- Added `safe_join` traversal validation in `src/blame.rs::resolve_repo_rel_path` and `safe_join` + `symlink_metadata` regular-file verification in `run_blame --working-tree`.
- Updated `stash::save_store` and `fsck::run_fsck`'s `HEAD` check to use `safe_join`.

### Verification & Tests
- Added `add_blame_and_stash_reject_symlinks` in `tests/phase1.rs` (verifying symlink refusal across `add`, `blame --working-tree`, and `.rusty/stashes.json`).

---

## SEC-2026-005 — Multi-Server Credential Scoping, Token Redaction, Atomic `0600` Storage & TUI Auth Unification

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Severity** | `High` |
| **Status** | `Patched` |
| **Components** | [`src/auth.rs`](src/auth.rs), `src/tui/app.rs` (removed), [`src/lib.rs`](src/lib.rs) |
| **Affected Surface** | `rusty login`, `rusty whoami`, TUI login modal, `~/.rusty/credentials.json` |
| **Verification** | `credentials_debug_redacts_token`, `login_falls_back_through_404_to_verify_token_with_0600_creds`, `login_retains_credentials_across_multiple_servers`, `login_does_not_forward_pat_on_redirect` |

### Summary
Unified CLI and TUI authentication onto a single hardened `auth::authenticate_and_save` path, eliminated the world-readable credential file creation window, masked interactive terminal PAT input, redacted tokens in `Debug` output and TUI state, and added multi-server credential scoping.

### Vulnerability / Risk
- **TUI auth bypass:** `submit_auth_login` in `src/tui/app.rs` previously built its own `reqwest::blocking::Client` with default redirects enabled, proxy env vars enabled, no `authenticated_url` HTTPS check, and wrote credentials via un-permissioned `std::fs::write`. A malicious redirect or plaintext non-loopback server URL in TUI login could leak the user's PAT.
- **Permission TOCTOU window:** `save_credentials` previously called `fs::write` (creating `~/.rusty/credentials.json` under the process umask) before setting `0o600` permissions.
- **Secret exposure:** Interactive CLI login echoed the PAT on the terminal, `#[derive(Debug)]` on `Credentials` printed raw tokens in debug formatting, and TUI state retained `auth_token` in memory after login submission or cancellation.
- **Fallback bug & single-server overwrite:** HTTP `404` responses from `/api/v1/auth/cli/login` and `/api/v1/auth/cli-login` failed before reaching `/auth/verify-token`, and logging into a second server overwrote credentials for the first server.

### Patch Details
- Extracted `auth::authenticate_and_save` and updated `tui::app::App::submit_auth_login` to call it, inheriting `authenticated_url`, `redirect::Policy::none()`, `no_proxy()`, and normalized origin scoping.
- Replaced `fs::write` in `save_store` with exclusive temp-file creation (`OpenOptions::create_new(true)` + Unix `mode(0o600)`), `sync_all`, and atomic `rename`.
- Added `EchoGuard` (`libc::tcgetattr`/`tcsetattr` with `Drop` restoration) in `read_secret_line` when `stdin.is_terminal()`.
- Implemented custom `fmt::Debug` on `Credentials` outputting `"[REDACTED]"` for `token`, and cleared `App.auth_token` on TUI login success and `Esc` cancel.
- Added backwards-compatible `StoredCredentials` (`servers` map + flattened `active` record) so `require_auth` matches credentials per normalized server origin.

### Verification & Tests
- Added `auth::tests::credentials_debug_redacts_token` in `src/auth.rs`.
- Added `login_falls_back_through_404_to_verify_token_with_0600_creds` (asserting `0o600` mode) and `login_retains_credentials_across_multiple_servers` in `tests/phase0.rs`.

---

## SEC-2026-004 — Remote Name/URL Validation at `remote add` & Typed Batch-Check Support

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Severity** | `Medium` |
| **Status** | `Patched` |
| **Components** | [`src/remote.rs`](src/remote.rs), [`src/push.rs`](src/push.rs) |
| **Affected Surface** | `rusty remote add`, `rusty push`, `.rusty/config` |
| **Verification** | `remote_add_validates_names_urls_and_malformed_config`, `push_uses_typed_existence_check_on_cross_type_digest_collision`, `push_reports_detached_head_cleanly` |

### Summary
Enforced strict validation of remote names, remote URLs, and `.rusty/config` structure in `add_remote`, validated `get_ref` inputs/outputs, and added typed existence-check support (`existing_typed`) with strict hash/type membership validation in `check_objects_batch` and `push`.

### Vulnerability / Risk
- `add_remote` previously accepted arbitrary remote names (including path traversal syntax like `../evil`), non-HTTPS/query/credentialed URLs, and could panic or silently corrupt malformed `.rusty/config` values, deferring URL security failures until `push`/`fetch`.
- Untyped `batch-check` responses could cause `push` to skip uploading a `tree` or `commit` if a remote already stored a `blob` with the same SHA-256 digest.

### Patch Details
- Validated remote names in `add_remote` (`validate_component` + whitespace rejection), validated URLs via `auth::authenticated_url`, guarded `.rusty/config` JSON object types explicitly, and reported updates clearly instead of silently overwriting.
- Validated `branch` and returned `commitHash` in `get_ref`.
- Added optional `existing_typed` to `BatchCheckResult`, validated every returned hash/type against requested hashes and `blob|tree|commit`, and checked exact `(kind, hash)` presence in `push` when provided.

### Verification & Tests
- Added `remote_add_validates_names_urls_and_malformed_config`, `push_uses_typed_existence_check_on_cross_type_digest_collision`, and `push_reports_detached_head_cleanly` in `tests/phase0.rs`.

---

## SEC-2026-003 — Repository Path-Containment Hardening in `rm --cached`

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Severity** | `Low` |
| **Status** | `Patched` |
| **Components** | [`src/rm.rs`](src/rm.rs) |
| **Affected Surface** | `rusty rm --cached` |
| **Verification** | `rm_cached_unstages_already_deleted_file_and_rejects_outside_paths` |

### Summary
Replaced `Path::canonicalize()`-based relative resolution in `rm_cached` with `ignore::repo_relative` on a canonicalized repository root plus `validate_worktree_path`.

### Vulnerability / Risk
- Absolute paths previously skipped canonicalization before `strip_prefix`, making symlinked repository roots inconsistent, while relative paths failed when the tracked file had already been deleted from disk.

### Patch Details
- Canonicalized `repo_root` and routed both `rm_cached` and `rm_cached_recursive` through `crate::ignore::repo_relative` and `crate::path_check::validate_worktree_path`.

### Verification & Tests
- Added `rm_cached_unstages_already_deleted_file_and_rejects_outside_paths` in `tests/phase1.rs`.

---

## SEC-2026-002 — Symlink & Directory/File Tracking-Ref Hardening in `fetch` and `Transaction`

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Severity** | `Medium` |
| **Status** | `Patched` |
| **Components** | [`src/fetch.rs`](src/fetch.rs), [`src/state/transaction.rs`](src/state/transaction.rs) |
| **Affected Surface** | `rusty fetch`, `rusty pull`, `.rusty/refs/remotes/origin/` |
| **Verification** | `fetch_handles_directory_to_file_and_file_to_directory_ref_transitions`, `fetch_rejects_symlink_under_remote_tracking_refs` |

### Summary
Hardened remote tracking-ref inspection and atomic `Transaction` updates to reject symlinks/special files across `refs/remotes/origin/` while safely handling directory-to-file and file-to-directory branch transitions.

### Vulnerability / Risk
- Stale tracking-ref directories could wedge `fetch` or trigger `NotADirectory` errors during `fs::read_dir`, while symlink checks needed to apply across nested tracking-ref walks before and during `Transaction` preparation/rollback.

### Patch Details
- Walked `refs/remotes/origin` before validation in `fetch_locked`, refusing symlinks and non-regular/non-directory entries (`Unsafe tracking ref` / `Invalid tracking ref destination`), and checking whether directory destinations contain only stale refs slated for pruning.
- Updated `Transaction` (`prepare`, `replace`, `rollback`) to verify regular-file-only trees under removable remote-ref directories, prune empty parent directories up to `refs/remotes/origin`, and clean up empty directories safely with `path.is_dir()`.

### Verification & Tests
- Added `fetch_handles_directory_to_file_and_file_to_directory_ref_transitions` and `fetch_rejects_symlink_under_remote_tracking_refs` in `tests/phase0.rs`.

---

## SEC-2026-001 — Failed-Clone Cleanup & URL-Derived Destination Validation

| Field | Value |
|---|---|
| **Date (UTC)** | `2026-12-28` |
| **Severity** | `Low` |
| **Status** | `Patched` |
| **Components** | [`src/clone.rs`](src/clone.rs), [`src/branch.rs`](src/branch.rs) |
| **Affected Surface** | `rusty clone` |
| **Verification** | `clone_cleans_up_destination_on_failure_and_checks_out_nested_branch` |

### Summary
Removed process-wide `set_current_dir` mutation from `clone`, validated URL-derived destination directory names with `validate_component`, and added an automatic cleanup guard for failed clones.

### Vulnerability / Risk
- Untrusted or malformed URLs ending in `.` or `..` were not validated via `validate_component` when deriving a destination folder name, and failed `clone` invocations left partial `.rusty/` repositories on disk after mutating the process working directory.

### Patch Details
- Added `CleanupDir` drop guard initialized only after confirming `target_path` did not previously exist.
- Validated URL-derived destination names with `validate_component` and rejected empty `directory` arguments.
- Replaced `env::set_current_dir` with explicit canonical path passing to `init_at`, `add_remote`, `fetch`, and `checkout`.

### Verification & Tests
- Added `clone_cleans_up_destination_on_failure_and_checks_out_nested_branch` in `tests/phase0.rs`.

---

## Prior Security Baseline

Earlier security controls verified in the codebase prior to this ledger:

| Area | Control | Primary Module(s) |
|---|---|---|
| **Path & ref traversal** | Lexical component checks (`..`, `/`, `\`, `:`, NUL, control chars, Windows reserved names) and symlink-rejecting `safe_join` | [`src/path_check.rs`](src/path_check.rs), [`src/state/refs.rs`](src/state/refs.rs) |
| **HTTP transport & redirects** | HTTPS enforcement (loopback-only `http://`), `redirect::Policy::none()`, `no_proxy()` on HTTP, URL credential/query/fragment rejection | [`src/auth.rs`](src/auth.rs) |
| **Content integrity** | SHA-256 verification on downloaded objects (`FetchedObject::bytes`), `verify_batch` duplicate/type checks, `fsck --strict` | [`src/remote.rs`](src/remote.rs), [`src/fsck.rs`](src/fsck.rs) |
| **Crash safety** | Advisory `.rusty/lock`, atomic temp+sync+rename writes, checksummed reset backups & phased operation journals | [`src/state/`](src/state/README.md), [`src/reset/`](src/reset/README.md) |
| **MCP server** | Read-only snapshot locks, 1 MiB frame cap, 768 KiB payload cap, read budgets, 5 s deadline, signature/docstring sanitization | [`kg/src/mcp/`](kg/src/mcp/README.md) |
