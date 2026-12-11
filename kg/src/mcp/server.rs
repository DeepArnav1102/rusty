//! Read loop, dual-era dispatch, cancellation, and stream discipline.

use std::collections::HashSet;
use std::io::{self, BufRead, Write};

use serde_json::{Map, Value, json};

use crate::query::{QueryConfig, QueryEngine};

use super::protocol::{
    self, INVALID_REQUEST, LEGACY_FALLBACK_VERSION, LEGACY_PROTOCOL_VERSIONS, MAX_REQUEST_BYTES,
    MAX_RESPONSE_BYTES, MODERN_PROTOCOL_VERSION, RpcError, SERVER_NAME, SERVER_VERSION,
};
use super::snapshot::{Snapshot, SnapshotError};
use super::tools::{self, ToolConfig, ToolOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Era {
    Undecided,
    Modern,
    Legacy,
}

/// One stdio MCP server session.
pub struct Server {
    snapshot: Snapshot,
    tool_config: ToolConfig,
    era: Era,
    legacy_initialized: bool,
    cancelled: HashSet<String>,
}

impl Server {
    pub fn new(snapshot: Snapshot, tool_config: ToolConfig) -> Self {
        Self {
            snapshot,
            tool_config,
            era: Era::Undecided,
            legacy_initialized: false,
            cancelled: HashSet::new(),
        }
    }

    /// Serve newline-delimited JSON-RPC until EOF on `reader`.
    pub fn run<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            let read = reader.read_until(b'\n', &mut buffer)?;
            if read == 0 {
                break;
            }

            let has_newline = buffer.last() == Some(&b'\n');
            let content_len = buffer.len() - usize::from(has_newline);
            if content_len > MAX_REQUEST_BYTES {
                if !has_newline {
                    drain_line(&mut reader)?;
                }
                write_response(
                    &mut writer,
                    &protocol::failure(
                        &None,
                        &RpcError::new(
                            INVALID_REQUEST,
                            format!("request exceeds the {MAX_REQUEST_BYTES} byte limit"),
                        ),
                    ),
                )?;
                continue;
            }

            if has_newline {
                buffer.pop();
            }
            if buffer.last() == Some(&b'\r') {
                buffer.pop();
            }

            let line = match std::str::from_utf8(&buffer) {
                Ok(line) => line,
                Err(_) => {
                    write_response(
                        &mut writer,
                        &protocol::failure(
                            &None,
                            &RpcError::new(protocol::PARSE_ERROR, "request is not valid UTF-8"),
                        ),
                    )?;
                    continue;
                }
            };

            if line.trim().is_empty() {
                continue;
            }

            let response = match protocol::parse_request(line) {
                Ok(request) => self.handle(request),
                Err(failure) => Some(protocol::failure(&failure.id, &failure.error)),
            };

            if let Some(response) = response {
                write_response(&mut writer, &response)?;
            }
        }

        writer.flush()?;
        self.snapshot.clear_cache();
        Ok(())
    }

    fn handle(&mut self, request: protocol::Request) -> Option<Value> {
        let id = request.id.clone();

        if request.method.starts_with("notifications/") {
            // `notifications/initialized` and unknown notifications are silent
            // by design; only cancellation is recorded.
            if request.method == "notifications/cancelled"
                && let Some(request_id) = request
                    .params_object()
                    .and_then(|params| params.get("requestId"))
            {
                self.cancelled.insert(protocol::id_key(request_id));
            }
            return None;
        }

        if request.method == "tools/call"
            && let Some(id) = &id
            && self.cancelled.remove(&protocol::id_key(id))
        {
            return None;
        }

        let modern_meta = protocol::modern_meta(request.params.as_ref());
        let era = self.era;
        let result = match (era, modern_meta) {
            (Era::Legacy, Some(_)) => Err(RpcError::new(
                INVALID_REQUEST,
                "this session selected legacy mode with initialize",
            )),
            (Era::Modern, None) => Err(RpcError::invalid_params(
                "modern requests require params._meta",
            )),
            (_, Some(meta)) => {
                if self.era == Era::Undecided {
                    self.era = Era::Modern;
                }
                match protocol::validate_modern_meta(meta) {
                    Ok(()) => self.dispatch_modern(&request),
                    Err(error) => Err(error),
                }
            }
            (_, None) => self.dispatch_legacy(&request),
        };

        Some(match result {
            Ok(result) => protocol::success(&id, result),
            Err(error) => protocol::failure(&id, &error),
        })
    }

    fn dispatch_modern(&mut self, request: &protocol::Request) -> Result<Value, RpcError> {
        match request.method.as_str() {
            "server/discover" => Ok(protocol::complete(discover_result())),
            "ping" => Ok(protocol::complete(json!({}))),
            "tools/list" => Ok(protocol::complete(json!({
                "tools": tools::tool_definitions(),
            }))),
            "tools/call" => self.call_tool(request, true),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn dispatch_legacy(&mut self, request: &protocol::Request) -> Result<Value, RpcError> {
        match request.method.as_str() {
            "initialize" => Ok(self.initialize(request)),
            "ping" => Ok(json!({})),
            "tools/list" if self.legacy_initialized => Ok(json!({
                "tools": tools::tool_definitions(),
            })),
            "tools/call" if self.legacy_initialized => self.call_tool(request, false),
            other if !self.legacy_initialized => Err(RpcError::new(
                protocol::METHOD_NOT_FOUND,
                format!("method '{other}' requires initialize first"),
            )),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn initialize(&mut self, request: &protocol::Request) -> Value {
        let requested = request
            .params_object()
            .and_then(|params| params.get("protocolVersion"))
            .and_then(Value::as_str);
        let version = match requested {
            Some(version) if LEGACY_PROTOCOL_VERSIONS.contains(&version) => version,
            _ => LEGACY_FALLBACK_VERSION,
        };
        self.era = Era::Legacy;
        self.legacy_initialized = true;
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
        })
    }

    fn call_tool(&mut self, request: &protocol::Request, modern: bool) -> Result<Value, RpcError> {
        let params = request
            .params_object()
            .ok_or_else(|| RpcError::invalid_params("tools/call requires params"))?;
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("tools/call requires a string 'name'"))?;
        if !is_known_tool(name) {
            return Err(RpcError::invalid_params(format!("unknown tool '{name}'")));
        }

        let arguments = params.get("arguments");
        if let Some(arguments) = arguments
            && !arguments.is_object()
        {
            return Err(RpcError::invalid_params("'arguments' must be an object"));
        }

        let outcome = match self.snapshot.snapshot() {
            Ok(cached) => {
                let engine = QueryEngine::new(
                    &cached.graph,
                    QueryConfig {
                        repo_name: Some(cached.repo_name.clone()),
                        ..QueryConfig::default()
                    },
                );
                let outcome = tools::call_with_state(
                    &engine,
                    name,
                    arguments,
                    &self.tool_config,
                    Some(tools::SnapshotState {
                        state: &cached.state,
                        stale: cached.stale,
                    }),
                );
                outcome
            }
            Err(SnapshotError::Busy) => {
                ToolOutcome::error("knowledge graph store is busy; retry the tool call")
            }
            Err(error) => ToolOutcome::error(error.to_string()),
        };

        Ok(tool_result(outcome, modern))
    }
}

fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "kg_get_overview"
            | "kg_query_neighborhood"
            | "kg_blast_radius"
            | "kg_diff_impact"
            | "kg_find_callers"
            | "kg_callchain"
            | "kg_get_symbol"
    )
}

fn server_info() -> Value {
    json!({ "name": SERVER_NAME, "version": SERVER_VERSION })
}

fn discover_result() -> Value {
    json!({
        "supportedVersions": [MODERN_PROTOCOL_VERSION],
        "capabilities": { "tools": {} },
        "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        "instructions": "Read-only code knowledge graph. Prefer compact output; call kg_get_symbol before broad queries. Legacy clients may use initialize.",
    })
}

fn tool_result(outcome: ToolOutcome, modern: bool) -> Value {
    let mut object = Map::new();
    object.insert(
        "content".to_string(),
        json!([{ "type": "text", "text": outcome.text }]),
    );
    object.insert("isError".to_string(), json!(outcome.is_error));
    if let Some(structured) = outcome.structured {
        object.insert("structuredContent".to_string(), structured);
    }
    object.insert(
        "_meta".to_string(),
        json!({ "token_estimate": outcome.token_estimate }),
    );
    if modern {
        object.insert("resultType".to_string(), json!("complete"));
    }
    Value::Object(object)
}

fn drain_line<R: BufRead>(reader: &mut R) -> io::Result<()> {
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let read = reader.read_until(b'\n', &mut buffer)?;
        if read == 0 || buffer.last() == Some(&b'\n') {
            return Ok(());
        }
    }
}

fn write_response<W: Write>(writer: &mut W, response: &Value) -> io::Result<()> {
    let mut line = serde_json::to_string(response)
        .unwrap_or_else(|error| format!(r#"{{"jsonrpc":"2.0","id":null,"error":{{"code":-32603,"message":"serialization failed: {error}"}}}}"#));

    if line.len() > MAX_RESPONSE_BYTES {
        let mut minimal = response.clone();
        let modern = response
            .get("result")
            .and_then(|result| result.get("resultType"))
            .is_some();
        let mut result = Map::new();
        result.insert(
            "content".to_string(),
            json!([{ "type": "text", "text": "[truncated: response exceeds the 1 MiB limit]" }]),
        );
        result.insert("isError".to_string(), json!(true));
        if modern {
            result.insert("resultType".to_string(), json!("complete"));
        }
        minimal["result"] = Value::Object(result);
        line = serde_json::to_string(&minimal).unwrap_or_else(|_| {
            r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"response too large"}}"#
                .to_string()
        });
    }

    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::persistence::SCHEMA_VERSION;
    use std::io::Cursor;
    use tempfile::tempdir;

    fn fixture() -> (tempfile::TempDir, Server) {
        let directory = tempdir().unwrap();
        let source = directory.path().join("src");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("lib.rs"),
            "pub fn load() -> u32 { 1 }\npub fn run() -> u32 { load() }\n",
        )
        .unwrap();

        let config = crate::EngineConfig {
            store_dir: directory.path().join(".kg"),
            ..Default::default()
        };
        let mut engine = Engine::open_with_config(directory.path(), config).unwrap();
        engine.index_repository().unwrap();
        drop(engine);

        std::fs::write(
            directory.path().join(".kg").join("manifest.json"),
            format!(
                r#"{{"magic":"KG_STORE","schema_version":{SCHEMA_VERSION},"generator":"test"}}"#
            ),
        )
        .unwrap();

        let snapshot = Snapshot::new(directory.path(), ".kg").unwrap();
        (directory, Server::new(snapshot, ToolConfig::default()))
    }

    fn run(server: &mut Server, lines: &[&str]) -> Vec<Value> {
        let input = lines.join("\n") + "\n";
        let mut output = Vec::new();
        server
            .run(Cursor::new(input.into_bytes()), &mut output)
            .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn modern_meta() -> Value {
        json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL_VERSION,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        })
    }

    #[test]
    fn modern_discover_then_list_then_call() {
        let (_directory, mut server) = fixture();
        let meta = modern_meta();
        let discover = json!({
            "jsonrpc":"2.0","id":1,"method":"server/discover","params": meta,
        });
        let list = json!({
            "jsonrpc":"2.0","id":2,"method":"tools/list","params": meta,
        });
        let call = json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params": {
                "_meta": meta["_meta"],
                "name":"kg_get_overview",
                "arguments": {}
            }
        });

        let responses = run(
            &mut server,
            &[&discover.to_string(), &list.to_string(), &call.to_string()],
        );
        assert_eq!(responses.len(), 3);
        assert_eq!(
            responses[0]["result"]["supportedVersions"][0],
            MODERN_PROTOCOL_VERSION
        );
        assert_eq!(responses[0]["result"]["resultType"], "complete");
        assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 7);
        assert_eq!(responses[2]["result"]["resultType"], "complete");
        assert_eq!(responses[2]["result"]["isError"], false);
    }

    #[test]
    fn legacy_initialize_then_list() {
        let (_directory, mut server) = fixture();
        let responses = run(
            &mut server,
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            ],
        );
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-06-18");
        assert!(responses[0]["result"].get("resultType").is_none());
        assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 7);
        assert!(responses[1]["result"].get("resultType").is_none());
    }

    #[test]
    fn pre_initialize_legacy_request_is_rejected() {
        let (_directory, mut server) = fixture();
        let responses = run(
            &mut server,
            &[r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#],
        );
        assert_eq!(responses[0]["error"]["code"], protocol::METHOD_NOT_FOUND);
    }

    #[test]
    fn unknown_method_and_unknown_tool_are_protocol_errors() {
        let (_directory, mut server) = fixture();
        let meta = modern_meta();
        let unknown = json!({
            "jsonrpc":"2.0","id":1,"method":"nope","params": meta,
        });
        let unknown_tool = json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params": { "_meta": meta["_meta"], "name": "nope" }
        });
        let responses = run(
            &mut server,
            &[&unknown.to_string(), &unknown_tool.to_string()],
        );
        assert_eq!(responses[0]["error"]["code"], protocol::METHOD_NOT_FOUND);
        assert_eq!(responses[1]["error"]["code"], protocol::INVALID_PARAMS);
    }

    #[test]
    fn modern_request_after_legacy_initialize_is_rejected() {
        let (_directory, mut server) = fixture();
        let initialize = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#;
        let modern = json!({
            "jsonrpc":"2.0","id":2,"method":"ping","params": modern_meta(),
        });
        let responses = run(&mut server, &[initialize, &modern.to_string()]);
        assert_eq!(responses[1]["error"]["code"], INVALID_REQUEST);
    }

    #[test]
    fn oversized_line_is_rejected_and_server_continues() {
        let (_directory, mut server) = fixture();
        let huge = "x".repeat(MAX_REQUEST_BYTES + 1);
        let responses = run(
            &mut server,
            &[&huge, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#],
        );
        assert_eq!(responses[0]["error"]["code"], INVALID_REQUEST);
        assert_eq!(responses[1]["result"], json!({}));
    }

    #[test]
    fn malformed_json_returns_parse_error() {
        let (_directory, mut server) = fixture();
        let responses = run(&mut server, &["{not json"]);
        assert_eq!(responses[0]["error"]["code"], protocol::PARSE_ERROR);
        assert_eq!(responses[0]["id"], Value::Null);
    }

    #[test]
    fn modern_tool_error_is_a_result_not_a_protocol_error() {
        let (_directory, mut server) = fixture();
        let meta = modern_meta();
        let call = json!({
            "jsonrpc":"2.0","id":1,"method":"tools/call",
            "params": { "_meta": meta["_meta"], "name":"kg_get_symbol", "arguments": { "symbol": "missing" } }
        });
        let responses = run(&mut server, &[&call.to_string()]);
        assert_eq!(responses[0]["result"]["isError"], true);
        assert_eq!(responses[0]["result"]["resultType"], "complete");
        assert!(responses[0].get("error").is_none());
    }
}
