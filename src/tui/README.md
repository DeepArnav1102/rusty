# `src/tui/` — Interactive Ratatui Terminal UI

This module implements Rusty's terminal user interface built on `ratatui` and `crossterm`. Running `rusty` (or `rty`) with no subcommand, or invoking `rusty tui`, opens the dashboard.

## Module Map

| File | Responsibility |
|---|---|
| `mod.rs` | Public module exports (`run_tui`). |
| `app.rs` | Event loop, keyboard/mouse input handling, modal workflows, and command dispatch. |
| `ui.rs` | Layout rendering for the sidebar, dashboard, status/log/branch/merge views, output pane, and modals. |
| `state.rs` | UI state structs (`NavSection`, `ActiveModal`, repository status snapshots, scroll offsets). |
| `theme.rs` | Color palette and styling constants. |
| `capture.rs` | Unix stdout/stderr pipe capture so backend CLI commands populate the output pane without corrupting the alternate screen. |

## Keyboard & Mouse Controls

| Key | Action |
|---|---|
| `1` / `Esc` | Dashboard (or close active modal) |
| `2` / `s` | Status |
| `3` / `a` | Add / stage modal |
| `4` / `c` | Commit modal |
| `5` / `l` | Log |
| `6` / `b` | Branches / create branch |
| `7` / `o` | Checkout |
| `8` / `m` | Merge |
| `9` / `p` | Push |
| `f` / `u` | Fetch / Pull |
| `r` | Remote |
| `Tab` | Login modal |
| `i` | Initialize repository (or confirm re-init) |
| `w` / `O` | Whoami / Logout |
| `R` | `rm --cached` |
| `x` | Abort merge (in Merge view) or clear output |
| `?` / `h` | Help |
| `q` / `Ctrl+C` | Quit |
| `↑`/`k`, `↓`/`j`, `Enter` | Navigate sidebar and trigger selected action |
| `PageUp` / `PageDown` | Scroll command output pane |
| Mouse | Click sidebar items, quick actions, list items, and modal buttons |

## Platform Behavior

On Unix, `capture.rs` redirects command output into a captured buffer displayed inside the TUI output pane. On non-Unix platforms, backend commands run directly without stdout capture.
