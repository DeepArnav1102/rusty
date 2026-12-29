use crate::{path_check::safe_join, repository::write_lock, state::index::write_bytes_atomic};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, path::Path};

pub fn config(p: &Path, unset: bool, key: Option<String>, value: Option<String>) -> Result<()> {
    let _lock = if unset || value.is_some() {
        Some(write_lock(p)?)
    } else {
        None
    };
    let path = safe_join(p, "config")?;
    let mut config: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let Some(key) = key else {
        println!("{}", serde_json::to_string_pretty(&config)?);
        return Ok(());
    };
    let mut parts = key.split('.').collect::<Vec<_>>();
    ensure!(parts.iter().all(|s| !s.is_empty()), "Empty setting name");
    let leaf = parts.pop().unwrap();
    let mut node = &mut config;
    for part in parts {
        let map = node
            .as_object_mut()
            .context("Expected a configuration section")?;
        node = if value.is_some() {
            map.entry(part).or_insert_with(|| serde_json::json!({}))
        } else {
            map.get_mut(part).context("Setting not found")?
        };
    }
    let map = node
        .as_object_mut()
        .context("Expected a configuration section")?;
    if unset {
        map.remove(leaf).context("Setting not found")?;
    } else if let Some(s) = value {
        let val = if key.starts_with("ignore.") || key.starts_with("kg.") {
            serde_json::from_str(&s).unwrap_or(Value::String(s))
        } else {
            Value::String(s)
        };
        map.insert(leaf.into(), val);
    } else {
        let val = map.get(leaf).context("Setting not found")?;
        if let Some(s) = val.as_str() {
            println!("{s}")
        } else {
            println!("{val}")
        }
        return Ok(());
    }
    write_bytes_atomic(&path, &serde_json::to_vec_pretty(&config)?)
}
