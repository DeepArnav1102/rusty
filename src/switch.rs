use crate::checkout::{Target, change_head};
use anyhow::{Context, Result};
use std::path::Path;

/// Unlike checkout, switch only detaches when explicitly requested.
pub fn switch(
    p: &Path,
    orphan: Option<&str>,
    create: Option<&str>,
    detach: bool,
    target: Option<&str>,
) -> Result<()> {
    let request = if let Some(name) = orphan {
        Target::Orphan(name)
    } else if let Some(name) = create {
        Target::Create(name, target.unwrap_or("HEAD"))
    } else if detach {
        Target::Detach(target.unwrap_or("HEAD"))
    } else {
        Target::Branch(target.context("Expected a branch")?)
    };
    change_head(p, "switch", request)
}
