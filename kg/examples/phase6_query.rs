//! Runnable end-to-end check for Phase 6.
//!
//! Indexes a small repository, then exercises overview, neighborhood, impact,
//! callchain, and the deterministic serializers through [`Engine::query`].
//!
//! ```bash
//! cargo run --example phase6_query
//! ```

use std::error::Error;
use std::path::Path;

use kg::{
    BlastRadiusOptions, CallchainOptions, Engine, NeighborhoodOptions, OutputFormat,
    OverviewOptions, QueryOutput, RenderOptions, RiskLevel, TraversalDirection,
};

fn write(root: &Path, path: &str, contents: &str) -> std::io::Result<()> {
    let full = root.join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(full, contents)
}

fn main() -> Result<(), Box<dyn Error>> {
    let workdir = std::env::temp_dir().join(format!("kg-phase6-{}", std::process::id()));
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
    let index = engine.index_repository()?;
    let query = engine.query();

    // 1. Repository overview lists modules, languages, and the main entrypoint.
    let overview = query.overview(OverviewOptions::default())?;
    assert!(overview.files >= 3);
    assert!(
        overview
            .languages
            .iter()
            .any(|language| language.language == "rust")
    );
    assert!(
        overview
            .entrypoints
            .iter()
            .any(|entrypoint| entrypoint.name == "main")
    );

    // 2. A callers neighborhood includes callers and callees without duplicates.
    let neighborhood = query.neighborhood(
        "load",
        NeighborhoodOptions {
            direction: TraversalDirection::Both,
            ..Default::default()
        },
    )?;
    assert!(
        neighborhood
            .nodes
            .iter()
            .any(|symbol| symbol.name == "main")
    );
    assert!(
        neighborhood
            .nodes
            .iter()
            .any(|symbol| symbol.name == "save")
    );
    let unique: std::collections::HashSet<_> = neighborhood
        .nodes
        .iter()
        .map(|symbol| symbol.uri.as_str())
        .collect();
    assert_eq!(unique.len(), neighborhood.nodes.len());

    // 3. Blast radius separates direct from transitive dependents and explains risk.
    let impact = query.blast_radius("save", BlastRadiusOptions::default())?;
    assert!(
        impact
            .direct_callers
            .iter()
            .any(|symbol| symbol.name == "load")
    );
    assert!(
        impact
            .transitive_dependents
            .iter()
            .any(|symbol| symbol.name == "main")
    );
    assert_eq!(impact.risk, RiskLevel::Critical);
    assert!(!impact.risk_reasons.is_empty());

    // 4. Callchain returns the shortest path from main to save.
    let chain = query.callchain("main", "save", CallchainOptions::default())?;
    let names: Vec<_> = chain.paths[0]
        .symbols
        .iter()
        .map(|symbol| symbol.name.as_str())
        .collect();
    assert_eq!(names.first().copied(), Some("main"));
    assert_eq!(names.last().copied(), Some("save"));

    // 5. Every format renders deterministically from the same report.
    let compact = QueryOutput::Neighborhood(&neighborhood)
        .render(OutputFormat::Compact, RenderOptions::default());
    let compact_again = QueryOutput::Neighborhood(&neighborhood)
        .render(OutputFormat::Compact, RenderOptions::default());
    assert_eq!(compact, compact_again);
    let json = QueryOutput::Impact(&impact).render(OutputFormat::Json, RenderOptions::default());
    assert!(json.contains("\"schema_version\""));

    println!("Phase 6 query engine smoke test passed.");
    println!(
        "Indexed {} file(s): {} nodes, {} edges; {} module(s), risk={}, {} callchain hop(s)",
        index.files_indexed,
        overview.nodes,
        overview.edges,
        overview.modules.len(),
        impact.risk,
        chain.paths[0].edges.len()
    );
    println!("\n--- compact neighborhood ---\n{compact}");
    println!(
        "--- impact JSON (head) ---\n{}",
        json.lines().take(12).collect::<Vec<_>>().join("\n")
    );

    drop(query);
    drop(engine);
    std::fs::remove_dir_all(&workdir)?;
    Ok(())
}
