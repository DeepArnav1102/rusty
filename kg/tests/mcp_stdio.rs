//! End-to-end stdio tests for `kg mcp`.
//!
//! These spawn the built binary, drive one request per line, and assert that
//! stdout carries only JSON-RPC messages.

use std::io::Write;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use serde_json::Value;
use tempfile::tempdir;

const KG: &str = env!("CARGO_BIN_EXE_kg");

fn fixture_repo() -> tempfile::TempDir {
    let directory = tempdir().unwrap();
    let source = directory.path().join("src");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(
        source.join("lib.rs"),
        "pub fn load() -> u32 { 1 }\npub fn run() -> u32 { load() }\n",
    )
    .unwrap();
    directory
}

fn index(repo: &Path) {
    let status = Command::new(KG)
        .arg("index")
        .arg("--path")
        .arg(repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "kg index failed: {status}");
}

fn run_mcp(repo: &Path, requests: &[String]) -> (ExitStatus, Vec<String>, String) {
    let mut child = Command::new(KG)
        .arg("mcp")
        .arg("--path")
        .arg(repo)
        .arg("--log-level")
        .arg("error")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    {
        let stdin = child.stdin.as_mut().unwrap();
        for request in requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    drop(child.stdin.take());

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let lines = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();
    (output.status, lines, stderr)
}

fn modern_meta() -> Value {
    serde_json::json!({
        "_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}
        }
    })
}

#[test]
fn modern_client_completes_discover_list_and_call() {
    let repo = fixture_repo();
    index(repo.path());

    let meta = modern_meta();
    let requests = vec![
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": meta,
        })
        .to_string(),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": meta,
        })
        .to_string(),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {
                "_meta": meta["_meta"],
                "name": "kg_get_symbol",
                "arguments": { "symbol": "load" }
            }
        })
        .to_string(),
    ];

    let (status, lines, stderr) = run_mcp(repo.path(), &requests);
    assert!(status.success(), "stderr: {stderr}");
    assert_eq!(lines.len(), 3);

    // Every stdout line must be a JSON-RPC message.
    let responses: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("stdout line must be JSON"))
        .collect();
    assert_eq!(responses[0]["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(
        responses[0]["result"]["capabilities"]["tools"],
        serde_json::json!({})
    );
    assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 7);
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(responses[2]["result"]["resultType"], "complete");
}

#[test]
fn modern_named_callers_respect_budget_and_invalidate_on_freshness_change() {
    let repo = fixture_repo();
    let mut source = String::from("fn load() {}\n");
    for n in 0..80 {
        source.push_str(&format!("fn caller_number_{n}() {{ load(); }}\n"));
    }
    std::fs::write(repo.path().join("src/lib.rs"), source).unwrap();
    index(repo.path());

    let call = |state: Option<&str>, budget: usize| {
        let mut args = serde_json::json!({
            "view": "named", "symbol": "load", "token_budget": budget
        });
        if let Some(state) = state {
            args["if_state"] = state.into();
        }
        let request = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {
                "_meta": modern_meta()["_meta"], "name": "kg_find_callers", "arguments": args
            }
        });
        let (status, lines, stderr) = run_mcp(repo.path(), &[request.to_string()]);
        assert!(status.success(), "{stderr}");
        assert_eq!(lines.len(), 1);
        let response: Value = serde_json::from_str(&lines[0]).unwrap();
        let result = &response["result"];
        assert_eq!(result["resultType"], "complete");
        assert_eq!(result["isError"], false, "{response}");
        assert!(result.get("structuredContent").is_none());
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
        result["content"][0]["text"].as_str().unwrap().to_owned()
    };

    let short = call(None, 256);
    assert!(short.len() <= 1024 && short.ends_with("[truncated: byte limit]\n"));
    let state = short.split_whitespace().nth(1).unwrap();
    assert_eq!(call(Some(state), 256), "unchanged");
    let full = call(Some(state), 4096);
    assert_eq!(full.matches("caller_number_").count(), 80);
    assert!(full.contains("stale=false"));
    std::fs::write(repo.path().join(".kg/STALE"), "").unwrap();
    let stale = call(Some(state), 256);
    assert!(stale.contains("stale=true") && !stale.contains(state));
}

#[test]
fn legacy_client_completes_initialize_and_tools_list() {
    let repo = fixture_repo();
    index(repo.path());

    let requests = vec![
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1.0.0"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kg_get_overview","arguments":{}}}"#.to_string(),
    ];

    let (status, lines, stderr) = run_mcp(repo.path(), &requests);
    assert!(status.success(), "stderr: {stderr}");
    assert_eq!(lines.len(), 3, "notifications must not produce a response");

    let responses: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(responses[0]["result"].get("resultType").is_none());
    assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 7);
    assert!(responses[1]["result"].get("resultType").is_none());
    assert_eq!(responses[2]["result"]["isError"], false);
}

#[test]
fn missing_store_exits_one_and_creates_nothing() {
    let directory = tempdir().unwrap();
    let (status, lines, _stderr) = run_mcp(directory.path(), &[]);
    assert_eq!(status.code(), Some(1));
    assert!(lines.is_empty());
    assert!(!directory.path().join(".kg").exists());
}

#[test]
fn server_survives_tool_errors_and_bad_requests() {
    let repo = fixture_repo();
    index(repo.path());

    let meta = modern_meta();
    let requests = vec![
        "{not json".to_string(),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {
                "_meta": meta["_meta"],
                "name": "kg_get_symbol",
                "arguments": { "symbol": "does-not-exist" }
            }
        })
        .to_string(),
        serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": meta,
        })
        .to_string(),
    ];

    let (status, lines, stderr) = run_mcp(repo.path(), &requests);
    assert!(status.success(), "stderr: {stderr}");
    assert_eq!(lines.len(), 3);
    let responses: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses[0]["error"]["code"], -32700);
    assert_eq!(responses[1]["result"]["isError"], true);
    assert_eq!(responses[2]["result"]["tools"].as_array().unwrap().len(), 7);
}
