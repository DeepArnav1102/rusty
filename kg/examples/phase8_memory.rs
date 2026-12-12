//! Measure the peak heap used while indexing a ~50k-line synthetic repository.
//!
//! ```bash
//! cargo run --release --example phase8_memory
//! ```
//!
//! The report is produced by `dhat`, which tracks live allocations rather than
//! resident set size. Use the printed `max_bytes` value in
//! `md/PHASE_8_PERFORMANCE.md`.

use std::error::Error;

use kg::testing::{SyntheticConfig, write_repository};
use kg::{Engine, EngineConfig};

#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

fn main() -> Result<(), Box<dyn Error>> {
    let _profiler = dhat::Profiler::new_heap();

    let repo = tempfile::tempdir()?;
    // 500 files x 25 functions is roughly 50k source lines.
    let config = SyntheticConfig::rust(500, 25);
    let fixture = write_repository(repo.path(), &config)?;

    let store = tempfile::tempdir()?;
    let engine_config = EngineConfig {
        store_dir: store.path().to_path_buf(),
        ..EngineConfig::default()
    };

    let mut engine = Engine::open_with_config(repo.path(), engine_config)?;
    let report = engine.index_repository()?;
    let stats = dhat::HeapStats::get();

    println!("synthetic_lines={}", fixture.lines);
    println!("files_indexed={}", report.files_indexed);
    println!("nodes_written={}", report.nodes_written);
    println!("edges_written={}", report.edges_written);
    println!("heap_max_bytes={}", stats.max_bytes);
    println!(
        "heap_max_mib={:.2}",
        stats.max_bytes as f64 / (1024.0 * 1024.0)
    );

    Ok(())
}
