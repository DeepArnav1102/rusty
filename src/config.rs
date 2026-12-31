use crate::{path_check::safe_join, repository::write_lock, state::index::write_bytes_atomic};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, path::Path};

fn global_path() -> Result<std::path::PathBuf> {
    safe_join(
        &dirs::home_dir().context("Missing home directory")?,
        ".rustyconfig",
    )
}
pub(crate) fn read(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(serde_json::json!({}));
    }
    let v: Value = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(v.is_object(), "Invalid configuration root");
    Ok(v)
}
fn overlay(base: &mut Value, local: Value) {
    if let (Some(map), Some(entries)) = (base.as_object_mut(), local.as_object()) {
        for (k, v) in entries {
            overlay(map.entry(k).or_insert(Value::Null), v.clone());
        }
    } else {
        *base = local;
    }
}
pub fn effective(p: &Path) -> Result<Value> {
    let mut config = global_path()
        .and_then(|path| read(&path))
        .unwrap_or_else(|_| serde_json::json!({}));
    overlay(&mut config, read(&safe_join(p, "config")?)?);
    Ok(config)
}
pub fn validate(config: &Value) -> Result<()> {
    ensure!(config.is_object(), "Invalid configuration root");
    for section in ["remotes", "ignore", "kg", "user", "fetch"] {
        if let Some(v) = config.get(section) {
            ensure!(v.is_object(), "Invalid section {section}");
        }
    }
    if let Some(prune) = config["fetch"].get("prune") {
        ensure!(
            prune.is_boolean(),
            "Invalid fetch.prune: expected a boolean"
        );
    }
    for section in ["remotes", "user"] {
        if let Some(entries) = config[section].as_object() {
            ensure!(
                entries
                    .values()
                    .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())),
                "Invalid {section} setting"
            );
        }
    }
    serde_json::from_value::<crate::ignore::RepoConfig>(config.clone())
        .context("Invalid ignore settings")?;
    crate::codegraph::config::KgConfig::parse(&config.to_string())
        .context("Invalid kg settings")?;
    Ok(())
}
fn typed(s: &str, kind: Option<&str>, key: &str) -> Result<Value> {
    Ok(match kind {
        Some("bool") => match s.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => true.into(),
            "0" | "false" | "off" | "no" => false.into(),
            _ => anyhow::bail!("Invalid boolean"),
        },
        Some("int") => s.parse::<i64>().context("Invalid integer")?.into(),
        Some("path") if s.starts_with("~/") => dirs::home_dir()
            .context("Missing home directory")?
            .join(&s[2..])
            .display()
            .to_string()
            .into(),
        None if key.starts_with("kg.") || key.starts_with("ignore.") || key == "fetch.prune" => {
            serde_json::from_str(s).unwrap_or_else(|_| s.into())
        }
        _ => s.into(),
    })
}

pub fn config(args: crate::cli::ConfigArgs) -> Result<()> {
    let kind = if args.bool {
        Some("bool")
    } else if args.int {
        Some("int")
    } else if args.path {
        Some("path")
    } else {
        args.kind.as_deref()
    };
    let crate::cli::ConfigArgs {
        unset,
        key,
        value,
        global,
        local,
        show_origin,
        ..
    } = args;
    let writing = unset || value.is_some();
    let p = if global {
        None
    } else {
        Some(crate::find_repo_path()?)
    };
    let path = if let Some(p) = &p {
        safe_join(p, "config")?
    } else {
        global_path()?
    };
    let _guard = if writing {
        p.as_deref().map(write_lock).transpose()?
    } else {
        None
    };
    let _global_lock = if global && writing {
        let f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(safe_join(path.parent().unwrap(), ".rustyconfig.lock")?)?;
        lock_global(&f)?;
        Some(f)
    } else {
        None
    };
    let mut config = read(&path)?;
    let mut origins = vec![(path.clone(), config.clone())];
    if !writing && !local && !global {
        let home = global_path()?;
        let mut base = read(&home)?;
        origins.push((home, base.clone()));
        overlay(&mut base, config);
        config = base;
    }
    if show_origin {
        for (path, v) in origins {
            if let Some(k) = &key {
                if k.split('.').try_fold(&v, |v, k| v.get(k)).is_some() {
                    print!("file:{}\t", path.display());
                    break;
                }
            } else {
                println!("file:{}\t{v}", path.display());
            }
        }
        if key.is_none() {
            return Ok(());
        }
    }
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
        let val = typed(&s, kind, &key)?;
        if let Some(field) = key.strip_prefix("kg.") {
            crate::codegraph::config::validate_setting(p.as_deref(), field, &val)
                .with_context(|| format!("Invalid {key}"))?;
        }
        map.insert(leaf.into(), val);
    } else {
        let val = map.get(leaf).context("Setting not found")?;
        let converted;
        let val = if kind.is_some() {
            converted = typed(val.as_str().unwrap_or(&val.to_string()), kind, &key)?;
            &converted
        } else {
            val
        };
        if let Some(s) = val.as_str() {
            println!("{s}")
        } else {
            println!("{val}")
        }
        return Ok(());
    }
    validate(&config)?;
    write_bytes_atomic(&path, &serde_json::to_vec_pretty(&config)?)
}

fn lock_global(_file: &fs::File) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the file is held open through the atomic config write.
        if unsafe { libc::flock(_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}
