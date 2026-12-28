# `kg/src/mcp/` — Read-Only MCP Server Specification

`kg` exposes a local, daemonless, read-only **Model Context Protocol (MCP)** server over standard input/output. One process serves one client session, and EOF on `stdin` shuts it down.

Two entry points read the exact same graph store:

```bash
# Via Rusty (discovers repository & .rusty/config)
rusty graph mcp

# Via standalone kg
kg mcp --path /path/to/repo --store-dir .rusty/kg
```

## Module Map

| File | Responsibility |
|---|---|
| `mod.rs` | Public exports (`McpConfig`, `McpError`, `run_stdio`). |
| `protocol.rs` | Bounded newline-delimited JSON-RPC 2.0 frame reader (`read_frame`), parser, and dual-era response helpers. |
| `server.rs` | Worker queue (capacity 4), era negotiation, `notifications/cancelled` tracking, and stdout/stderr stream discipline. |
| `snapshot.rs` | Read-only store snapshot validation, shared lock management, and `if_state` state tokens. |
| `tools.rs` | Tool schemas, bounded query execution, adaptive `token_budget` pagination, and concise view formatters. |

## Protocol Eras & Stream Discipline

- **Transport:** newline-delimited JSON-RPC 2.0 on `stdin`/`stdout`.
- **Modern protocol:** `2026-07-28` (stateless), using `server/discover`, per-request `_meta.io.modelcontextprotocol/protocolVersion`, and `result.resultType = "complete"`.
- **Legacy protocol:** `2025-11-25` and `2025-06-18`, selected via `initialize` → `notifications/initialized` → `tools/*`.
- **Era isolation:** once `initialize` succeeds, the process remains legacy-only and rejects modern metadata; `ping` is always allowed. Unsupported protocol versions return `-32022 UnsupportedProtocolVersionError` with `data.supported`.
- **Stream discipline:** `stdout` carries JSON-RPC messages only; diagnostics and tracing go strictly to `stderr`.
- **Exit codes:** `1` for missing repository/manifest/graph or invalid CLI flags; `2` for fatal storage/internal errors. Per-request protocol/tool errors keep the server alive.

## Tools

| Tool | Purpose | Required Arguments |
|---|---|---|
| `kg_get_overview` | Repository counts, languages, modules, core types, and entrypoints. | none |
| `kg_query_neighborhood` | Callers, callees, and related symbols within `k` hops. | `symbol` |
| `kg_blast_radius` | Direct and transitive dependents, affected files, and risk level. | `symbol` |
| `kg_find_callers` | Direct callers with file and line locations. | `symbol` |
| `kg_callchain` | Shortest call path(s) between two symbols. | `from`, `to` |
| `kg_diff_impact` | Aggregated blast radius for supplied `paths` or `symbols`. | `paths` or `symbols` |
| `kg_get_symbol` | Symbol URI, kind, file, span, signature, and docstring. | `symbol` |

### Common Parameters & Pagination

- `symbol`: full `sym://` URI, qualified name (`Linker::link`), or unique short name (`link`).
- `format`: `llm`, `compact`, or `json` where supported.
- `token_budget`: approximate byte budget (`4 bytes/token`, default `4,096` tokens). Oversized pages halve automatically until they fit or one row remains.
- `cursor` / `next_cursor`: deterministic offset pagination for detailed `kg_query_neighborhood` and `kg_blast_radius` reports (restart pagination if the graph changes; `graph_truncated: true` indicates traversal cap hit).
- `if_state`: pass the `state` token from a prior identical tool + argument call (including `cursor` and `format`) to receive a cheap `unchanged` response when the store is unmodified.

### Concise MCP Views

For token-efficient agent navigation, pass one of these opt-in argument objects (omit `format` and `cursor`):

| Tool | Example Arguments |
|---|---|
| `kg_get_overview` | `{"view":"inventory","max_entries":50,"offset":0}` |
| `kg_get_symbol` | `{"symbol":"create_commit","view":"brief"}` or `{"symbol":"create_commit","field":"span"}` |
| `kg_find_callers` | `{"symbol":"create_commit","view":"named","tests":"locations"}` |
| `kg_find_callers` | `{"symbol":"create_commit","snapshot":"<copied digits>","expand":["src/codegraph/hooks.rs:738"]}` |
| `kg_query_neighborhood` | `{"symbol":"validate_worktree_path","view":"named","edges":"calls","direction":"callees","depth":2}` |
| `kg_callchain` | `{"from":"run_diff","to":"similarity_ratio","view":"named"}` |
| `kg_blast_radius` | `{"symbol":"load_text_lines","additional":["normalize_ws"],"depth":2,"view":"named","risk":true}` |

- `field` accepts `uri`, `span`, or `doc`.
- Copy the caller `snapshot` digits verbatim when using `expand` (distinct from the `state` header).
- Send `if_state` only when you still retain the exact prior answer; honor `stale=true` and `[truncated]`.

## Client Configuration

### Generic stdio MCP client (`rusty` or standalone `kg`)

```json
{
  "mcpServers": {
    "rusty": {
      "command": "rusty",
      "args": ["graph", "mcp"]
    }
  }
}
```

Or using standalone `kg` (note: `kg` defaults `--store-dir` to `.kg`, so pass `.rusty/kg` explicitly for Rusty repositories):

```json
{
  "mcpServers": {
    "kg": {
      "command": "kg",
      "args": ["mcp", "--path", "/path/to/repo", "--store-dir", ".rusty/kg"]
    }
  }
}
```

### OpenCode V2 (`opencode.jsonc`)

```json
{
  "mcp": {
    "servers": {
      "rusty": {"type": "local", "command": ["rusty", "graph", "mcp"], "protocol": "legacy", "codemode": false}
    }
  }
}
```

### CLI Flags

- `rusty graph mcp`: `--max-nodes <N>` (`-n`, default `200`), `--format <llm|compact|json>` (`-f`, default `llm`).
- `kg mcp`: `--path <DIR>` (default `.`), `--store-dir <DIR>` (default `.kg`), `--max-nodes <N>` (default `200`, max `1000`), `--format` (default `llm`), `--log-level` (default `info`).

## Safety Limits

| Limit | Value |
|---|---|
| Default / hard max nodes per response | `200` / `1,000` |
| Max traversal depth (`neighborhood` / `impact` / `callchain`) | `5` / `32` / `32` |
| Max `callchain` paths | `5` |
| Request / response frame cap | `1 MiB` / `1 MiB` |
| Tool payload cap (text + structured data) | `768 KiB` |
| Graph reads per tool call | `100,000` nodes and `100,000` edges |
| Lookup cap (indexed nodes / adjacent edges) | `5,000` / `8,192` |
| Callchain search budget | `5,000` visited nodes / `16,384` predecessor candidates |
| Cooperative execution deadline | `5 seconds` |

The server acquires a shared lock during each query, releases it between calls, validates the store on load without ever creating one, and sanitizes/bounds signatures (`256` chars) and docstrings (`512` chars) in `kg_get_symbol` as untrusted source text.

## Raw Stdio Smoke Test

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  | rusty graph mcp
```
