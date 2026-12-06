//! Crash-consistency coverage for the atomic write path.
//!
//! A child test process writes fixed-size batches in a loop and is killed with
//! `SIGKILL` while it is running. The parent then reopens the store and runs
//! [`GraphStore::verify`]. Because every batch is one `redb` transaction, the
//! reopened store must contain a whole number of batches and no dangling edges.

use std::process::Command;
use std::time::Duration;

use kg::{CodeEntityNode, GraphStore, NodeKind, SourceSpan, SymbolUri, WriteBatch};

const CHILD_ENV: &str = "KG_CRASH_CHILD_STORE";
const BATCH_SIZE: usize = 32;

#[test]
fn killed_writer_leaves_a_verifiable_store() {
    let directory = tempfile::tempdir().unwrap();
    let store_path = directory.path().join("graph.redb");
    {
        let store = GraphStore::open(&store_path).unwrap();
        store.verify().unwrap();
    }

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_writer_child", "--nocapture"])
        .env(CHILD_ENV, &store_path)
        .env("RUST_TEST_THREADS", "1")
        .spawn()
        .expect("spawn crash writer");

    std::thread::sleep(Duration::from_millis(200));
    child.kill().expect("kill crash writer");
    let _ = child.wait();

    let store = GraphStore::open(&store_path).unwrap();
    let report = store.verify().expect("store must verify after a kill");
    assert_eq!(
        report.nodes % BATCH_SIZE,
        0,
        "a killed writer left a partial batch: {} nodes",
        report.nodes
    );
    assert_eq!(report.edges, 0);
    assert_eq!(report.files, usize::from(report.nodes > 0));
}

#[test]
fn crash_writer_child() {
    let Ok(path) = std::env::var(CHILD_ENV) else {
        // Normal `cargo test` runs must not enter the infinite loop.
        return;
    };

    let store = GraphStore::open(path).unwrap();
    let mut batch_index = 0u64;
    loop {
        let mut batch = WriteBatch::new();
        for node_index in 0..BATCH_SIZE {
            let name = format!("fn_{batch_index}_{node_index}");
            let uri = SymbolUri::new("crash", "src/crash.rs", None, &name, "fn").unwrap();
            let node = CodeEntityNode::try_new(
                uri,
                &name,
                NodeKind::Function,
                "src/crash.rs",
                "rust",
                SourceSpan::zero(),
            )
            .unwrap();
            batch.put_node(node);
        }
        store.write_batch(&batch).unwrap();
        batch_index = batch_index.wrapping_add(1);
    }
}
