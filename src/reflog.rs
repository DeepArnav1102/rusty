use crate::{path_check::safe_join, state};
use anyhow::Result;
use std::{fs, path::Path};

pub fn reflog(p: &Path) -> Result<()> {
    let mut events = Vec::new();
    for name in ["ledger/refs.jsonl", "ledger/operations.jsonl"] {
        let path = safe_join(p, name)?;
        if !path.try_exists()? {
            continue;
        }
        for line in fs::read_to_string(path)?.lines().filter(|s| !s.is_empty()) {
            if name == "ledger/refs.jsonl" {
                events.push(serde_json::from_str::<(u128, String)>(line)?);
            } else {
                let r: state::operation::LedgerRecord = serde_json::from_str(line)?;
                if r.status == "completed" || r.status == "rolled_forward" {
                    events.push((
                        u128::from(r.timestamp_unix_ms) * 1_000_000,
                        format!(
                            "reset: {} -> {}",
                            r.from_commit.as_deref().unwrap_or("(unborn)"),
                            r.to_commit
                        ),
                    ));
                }
            }
        }
    }
    events.sort_by_key(|(time, _)| *time);
    for (_, entry) in events.into_iter().rev() {
        println!("{entry}");
    }
    Ok(())
}
