# `src/ignore/` — Layered Ignore Rules & Tree Walk

This module implements working-tree ignore matching and filtered directory traversal using Git-compatible glob semantics via the `ignore` crate.

## Module Map

| File | Responsibility |
|---|---|
| `mod.rs` | `IgnoreConfig`, layered rule loading (`IgnoreEngine`), and path matching for `status`, `add`, `check-ignore`, and `diff`. |
| `walk.rs` | Filtered working-tree directory walker respecting ignore layers and pruning internal `.rusty` and `.git` directories. |
| `tests.rs` | Unit tests covering nested `.rustyignore`, `.gitignore` fallback, negation, directory rules, case sensitivity, and environment overrides. |

## Rule Syntax & Layer Precedence

`.rustyignore` uses `.gitignore`-compatible syntax (including `#` comments, directory rules ending in `/`, wildcards, `**` globstars, and `!` negation patterns). Rules are evaluated in layered order (deepest/highest priority first):

1. Nested `.rustyignore` files (deepest directory first)
2. Nested `.gitignore` files (when `honor_gitignore` is enabled)
3. `.rusty/info/exclude`
4. User-global ignore file (default `~/.rusty/ignore`)

Internal repository directories (`.rusty`, `.git`) are always excluded from working-tree tracking.

## Configuration & Environment Overrides

Ignore behavior can be configured in `.rusty/config` under `"ignore"` or overridden via environment variables:

| Config key (`ignore.*`) | Env Override | Default | Meaning |
|---|---|---|---|
| `honor_gitignore` | `RUSTY_IGNORE_GITIGNORE` | `true` | Also apply `.gitignore` files as a lower-precedence layer. |
| `case_insensitive` | `RUSTY_IGNORE_CASE` | `false` (`true` on Windows) | Match ignore patterns case-insensitively. |
| `global_file` | `RUSTY_GLOBAL_IGNORE` | `~/.rusty/ignore` | Path to user-global ignore rules (empty string disables). |

## CLI Interactions

- `rusty add --force <path>` (`-f`): disables ignore filtering (`use_ignore = false`) to stage explicitly ignored files.
- `rusty status --ignored` (`-i`): reports ignored paths and already-tracked files that match ignore rules.
- `rusty check-ignore -v <paths...>`: prints the matching source file and rule pattern; exits `0` when any supplied path is ignored.
- `rusty diff`: filters untracked working-tree paths through `IgnoreEngine::discover` while keeping files already tracked in `HEAD` or `index` visible.
