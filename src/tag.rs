use crate::{
    path_check::{safe_join, validate_object_hash},
    repository::{check_ref_name, resolve, write_lock},
    state::index::write_bytes_atomic,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Tag {
    pub target: String,
    pub annotation: Option<Annotation>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Annotation {
    pub message: String,
    pub tagger: Option<String>,
    pub timestamp: Option<u64>,
}

pub(crate) fn parse(text: &str) -> Result<Tag> {
    let text = text.trim();
    let tag = if text.starts_with('{') {
        let tag: Tag = serde_json::from_str(text)?;
        ensure!(
            tag.annotation
                .as_ref()
                .is_some_and(|a| !a.message.trim().is_empty()),
            "Missing tag message"
        );
        tag
    } else {
        Tag {
            target: text.into(),
            annotation: None,
        }
    };
    validate_object_hash(&tag.target)?;
    Ok(tag)
}

fn list_tags(p: &Path, notes: bool) -> Result<()> {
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
        let tag = parse(&id)?;
        if notes && let Some(note) = tag.annotation {
            println!(
                "{name}  {}",
                note.message.lines().next().unwrap_or_default()
            );
        } else {
            println!("{name}");
        }
    }
    Ok(())
}

pub fn tag(
    p: &Path,
    delete: bool,
    name: Option<String>,
    revision: Option<String>,
    message: Option<String>,
    notes: bool,
) -> Result<()> {
    let Some(name) = name else {
        return list_tags(p, notes);
    };
    check_ref_name(&name)?;
    let _lock = write_lock(p)?;
    let path = safe_join(p, &format!("refs/tags/{name}"))?;
    if delete {
        fs::remove_file(path)?;
    } else {
        ensure!(!path.try_exists()?, "Tag {name} already exists");
        let id = resolve(p, revision.as_deref().unwrap_or("HEAD"))?;
        if let Some(message) = message {
            ensure!(!message.trim().is_empty(), "Empty tag message");
            let note = Annotation {
                message,
                tagger: crate::commit::resolve_commit_author(p),
                timestamp: crate::commit::current_unix_timestamp(),
            };
            write_bytes_atomic(
                &path,
                &serde_json::to_vec(&Tag {
                    target: id,
                    annotation: Some(note),
                })?,
            )?;
        } else {
            write_bytes_atomic(&path, id.as_bytes())?;
        }
    }
    Ok(())
}
