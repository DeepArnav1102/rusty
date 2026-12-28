use anyhow::{Context, Result, bail};
use std::fs;
use std::path::Path;

use crate::branch::collect_branch_files;
use crate::codegraph;
use crate::objects;
use crate::path_check::{safe_join, validate_ref_path};
use crate::state::lock::{Mutation, begin};
use crate::state::revision::resolve_revision;
use crate::state::transaction::Transaction;

fn validate_tag_name(name: &str) -> Result<()> {
    if name.trim() != name || name.is_empty() || name.starts_with('-') {
        bail!("Invalid tag name '{}'", name);
    }
    if name.eq_ignore_ascii_case("HEAD") || name.contains(['~', '^']) {
        bail!("Unsafe tag name '{}': ambiguous revision syntax", name);
    }
    validate_ref_path(&format!("refs/tags/{name}"))
        .with_context(|| format!("Unsafe tag name '{}'", name))?;
    Ok(())
}

pub fn list_tags(repo_path: &Path) -> Result<()> {
    let tags_dir = safe_join(repo_path, "refs/tags")?;
    if !tags_dir.exists() {
        return Ok(());
    }

    let mut tags = Vec::new();
    collect_branch_files(&tags_dir, &tags_dir, &mut tags)?;
    tags.sort();

    for tag in tags {
        println!("{}", tag);
    }
    Ok(())
}

pub fn create_tag(
    repo_path: &Path,
    name: &str,
    target_rev: Option<&str>,
    force: bool,
) -> Result<()> {
    let _lock = begin(repo_path, Mutation::Normal)?;
    validate_tag_name(name)?;

    let rev = target_rev.unwrap_or("HEAD");
    let target_hash = resolve_revision(repo_path, rev)?.commit_id;
    objects::verify(repo_path, "commits", &target_hash)?;

    let rel_ref = format!("refs/tags/{name}");
    let tag_path = safe_join(repo_path, &rel_ref)?;
    if tag_path.try_exists()? && !force {
        bail!("Tag '{}' already exists (use -f to overwrite)", name);
    }

    let mut tx = Transaction::new(repo_path, "tag");
    tx.metadata(&rel_ref, format!("{target_hash}\n"));
    tx.commit()?;

    let kg_config = codegraph::requested_config(repo_path);
    codegraph::on_tag(repo_path, &target_hash, &kg_config)?;

    println!(
        "Tagged '{}' at {}",
        name,
        &target_hash[..8.min(target_hash.len())]
    );
    Ok(())
}

pub fn delete_tag(repo_path: &Path, name: &str) -> Result<()> {
    let _lock = begin(repo_path, Mutation::Normal)?;
    validate_tag_name(name)?;

    let rel_ref = format!("refs/tags/{name}");
    let tag_path = safe_join(repo_path, &rel_ref)?;
    match fs::symlink_metadata(&tag_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => bail!("Refusing to delete non-file tag '{}'", name),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("Tag '{}' not found", name);
        }
        Err(e) => return Err(e.into()),
    }

    let old_hash = fs::read_to_string(&tag_path)?.trim().to_string();
    let mut tx = Transaction::new(repo_path, "tag -d");
    tx.remove(&rel_ref);
    tx.commit()?;

    println!(
        "Deleted tag '{}' (was {})",
        name,
        &old_hash[..8.min(old_hash.len())]
    );
    Ok(())
}
