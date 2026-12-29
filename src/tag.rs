use crate::{
    path_check::{safe_join, validate_object_hash},
    repository::{check_ref_name, resolve, write_lock},
    state::index::write_bytes_atomic,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

fn list_tags(p: &Path) -> Result<()> {
    let root = safe_join(p, "refs/tags")?;
    if !root.try_exists()? {
        return Ok(());
    }
    for item in walkdir::WalkDir::new(&root).sort_by_file_name() {
        let item = item?;
        if item.file_type().is_dir() {
            continue;
        }
        ensure!(
            item.file_type().is_file(),
            "Unsafe ref: {}",
            item.path().display()
        );
        let name = item
            .path()
            .strip_prefix(&root)?
            .to_str()
            .context("Non UTF-8 ref")?
            .replace('\\', "/");
        let id = fs::read_to_string(safe_join(&root, &name)?)?;
        validate_object_hash(id.trim())?;
        println!("{name}");
    }
    Ok(())
}

pub fn tag(p: &Path, delete: bool, name: Option<String>, revision: Option<String>) -> Result<()> {
    let Some(name) = name else {
        return list_tags(p);
    };
    check_ref_name(&name)?;
    let _lock = write_lock(p)?;
    let path = safe_join(p, &format!("refs/tags/{name}"))?;
    if delete {
        fs::remove_file(path)?;
    } else {
        ensure!(!path.try_exists()?, "Tag {name} already exists");
        let id = resolve(p, revision.as_deref().unwrap_or("HEAD"))?;
        write_bytes_atomic(&path, id.as_bytes())?;
    }
    Ok(())
}
