//! Runnable end-to-end check for Phase 7.
//!
//! Indexes a small repository, then calls the MCP tool handlers directly
//! (without stdio) and prints one compact and one JSON result.
//!
//! ```bash
//! cargo run --example phase7_mcp
//! ```

use std::error::Error;
use std::path::Path;

use kg::Engine;
use kg::mcp::tools::{ToolConfig, call};
use serde_json::json;

fn write(root: &Path, path: &str, contents: &str) -> std::io::Result<()> {
    let full = root.join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(full, contents)
}

fn main() -> Result<(), Box<dyn Error>> {
    let workdir = std::env::temp_dir().join(format!("kg-phase7-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workdir);
    std::fs::create_dir_all(workdir.join("src"))?;

    write(
        &workdir,
        "src/store.rs",
        "pub struct Store;\n\npub fn save() -> Store { Store }\n",
    )?;
    write(
        &workdir,
        "src/lib.rs",
        "use crate::store::{save, Store};\n\npub fn load() -> Store { save() }\n",
    )?;
    write(
        &workdir,
        "src/main.rs",
        "use crate::lib::load;\n\nfn main() { let _ = load(); }\n",
    )?;

    let mut engine = Engine::open(&workdir)?;
    engine.index_repository()?;
    let query = engine.query();
    let config = ToolConfig::default();

    // A compact overview is what a model sees first.
    let overview = call(&query, "kg_get_overview", None, &config);
    assert!(!overview.is_error, "{}", overview.text);
    assert!(overview.text.contains("OVERVIEW:"));

    // JSON mode also yields structuredContent for programmatic clients.
    let json_overview = call(
        &query,
        "kg_get_overview",
        Some(&json!({ "format": "json" })),
        &config,
    );
    assert!(!json_overview.is_error, "{}", json_overview.text);
    let structured = json_overview
        .structured
        .as_ref()
        .expect("json format should expose structuredContent");
    assert_eq!(structured["schema_version"], 1);

    // Task-shaped tools share the Phase 6 query engine.
    let neighborhood = call(
        &query,
        "kg_query_neighborhood",
        Some(&json!({ "symbol": "load", "depth": 2 })),
        &config,
    );
    assert!(!neighborhood.is_error, "{}", neighborhood.text);

    let callers = call(
        &query,
        "kg_find_callers",
        Some(&json!({ "symbol": "save" })),
        &config,
    );
    assert!(!callers.is_error, "{}", callers.text);

    let symbol = call(
        &query,
        "kg_get_symbol",
        Some(&json!({ "symbol": "load" })),
        &config,
    );
    assert!(!symbol.is_error, "{}", symbol.text);

    println!("Phase 7 MCP tool smoke test passed.");
    println!("\n--- kg_get_overview (compact) ---\n{}", overview.text);
    println!(
        "\n--- kg_query_neighborhood (compact) ---\n{}",
        neighborhood.text
    );
    println!("\n--- kg_get_symbol (compact) ---\n{}", symbol.text);
    println!(
        "\n--- kg_get_overview (JSON, head) ---\n{}",
        json_overview
            .text
            .lines()
            .take(12)
            .collect::<Vec<_>>()
            .join("\n")
    );

    drop(query);
    drop(engine);
    std::fs::remove_dir_all(&workdir)?;
    Ok(())
}
