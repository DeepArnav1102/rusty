use crate::{
    path_check::{safe_join, validate_object_hash},
    repository::{check_ref_name, resolve, write_lock},
    state::index::write_bytes_atomic,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
pub(crate) mod sync;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[arg(short,long,requires="name",conflicts_with_all=["revision","verify","force","message"])]
    delete: bool,
    /// Create an annotated tag
    #[arg(short, long, requires = "message")]
    annotate: bool,
    /// Sign the tag with the default GPG key
    #[arg(short, long, requires = "message")]
    sign: bool,
    /// Sign with a specific GPG key
    #[arg(short = 'u', long, requires = "message")]
    local_user: Option<String>,
    /// Verify the tag's detached GPG signature
    #[arg(short,long,requires="name",conflicts_with_all=["revision","force","message"])]
    verify: bool,
    /// Replace an existing tag
    #[arg(short, long, requires = "name")]
    force: bool,
    /// Tag message (implies --annotate)
    #[arg(short, long, requires = "name")]
    message: Option<String>,
    /// List tags with the first annotation line
    #[arg(short = 'n', long, conflicts_with = "name")]
    notes: bool,
    /// List tag names matching shell glob patterns
    #[arg(short,long,num_args=0..,default_missing_value="*",conflicts_with="name")]
    list: Vec<String>,
    /// List tags containing this commit
    #[arg(long, conflicts_with = "name")]
    contains: Option<String>,
    /// List tags at a specific revision
    #[arg(long, conflicts_with = "name")]
    points_at: Option<String>,
    /// List tags reachable from this revision
    #[arg(long, conflicts_with = "name")]
    merged: Option<String>,
    name: Option<String>,
    revision: Option<String>,
}

#[derive(PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Tag {
    pub target: String,
    pub annotation: Option<Annotation>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Annotation {
    pub message: String,
    pub tagger: Option<String>,
    pub timestamp: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl Tag {
    fn bytes(&self) -> Result<Vec<u8>> {
        if self.annotation.is_none() {
            Ok(self.target.as_bytes().to_vec())
        } else {
            Ok(serde_json::to_vec(self)?)
        }
    }
    fn payload(&self, name: &str) -> Result<Vec<u8>> {
        let note = self.annotation.as_ref().context("Tag is not signed")?;
        Ok(serde_json::to_vec(&(
            "rusty-tag-v1",
            name,
            &self.target,
            &note.message,
            &note.tagger,
            note.timestamp,
        ))?)
    }
    fn verify(&self, name: &str) -> Result<()> {
        let signature = self
            .annotation
            .as_ref()
            .and_then(|n| n.signature.as_ref())
            .context("Tag is not signed")?;
        let tmp = tempfile::tempdir()?;
        let sig = tmp.path().join("signature");
        let payload = tmp.path().join("payload");
        fs::write(&sig, signature)?;
        fs::write(&payload, self.payload(name)?)?;
        let status = std::process::Command::new("gpg")
            .args(["--batch", "--verify"])
            .arg(sig)
            .arg(payload)
            .status()
            .context("Cannot run gpg to verify tag")?;
        ensure!(status.success(), "Invalid signature for tag '{name}'");
        println!("Verified tag {name}");
        Ok(())
    }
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

fn local_tags(p: &Path) -> Result<std::collections::BTreeMap<String, Tag>> {
    let mut tags = std::collections::BTreeMap::new();
    let root = safe_join(p, "refs/tags")?;
    if !root.try_exists()? {
        return Ok(tags);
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
        check_ref_name(&name)?;
        tags.insert(name, parse(&id)?);
    }
    Ok(tags)
}

fn list_tags(p: &Path, args: &Args) -> Result<()> {
    let patterns = args
        .list
        .iter()
        .map(|s| globset::Glob::new(s).map(|g| g.compile_matcher()))
        .collect::<Result<Vec<_>, _>>()?;
    let points = args
        .points_at
        .as_deref()
        .map(|s| resolve(p, s))
        .transpose()?;
    let contains = args
        .contains
        .as_deref()
        .map(|s| resolve(p, s))
        .transpose()?;
    let merged = args
        .merged
        .as_deref()
        .map(|s| crate::merge::collect_ancestors(p, &resolve(p, s)?))
        .transpose()?;
    for (name, tag) in local_tags(p)? {
        if (!patterns.is_empty() && !patterns.iter().any(|g| g.is_match(&name)))
            || points.as_ref().is_some_and(|id| *id != tag.target)
            || merged
                .as_ref()
                .is_some_and(|ids| !ids.contains(&tag.target))
        {
            continue;
        }
        if let Some(id) = &contains
            && !crate::merge::is_ancestor(p, id, &tag.target)?
        {
            continue;
        }
        if args.notes
            && let Some(note) = tag.annotation
        {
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

pub fn tag(p: &Path, args: Args) -> Result<()> {
    let Some(name) = args.name else {
        return list_tags(p, &args);
    };
    check_ref_name(&name)?;
    let path = safe_join(p, &format!("refs/tags/{name}"))?;
    if args.verify {
        return parse(&fs::read_to_string(path)?)?.verify(&name);
    }
    let _lock = write_lock(p)?;
    if args.delete {
        fs::remove_file(&path)?;
        let root = safe_join(p, "refs/tags")?;
        for parent in path.ancestors().skip(1) {
            if parent == root || !parent.starts_with(&root) || fs::remove_dir(parent).is_err() {
                break;
            }
        }
    } else {
        ensure!(
            !path.try_exists()? || (args.force && path.is_file()),
            "Tag {name} already exists"
        );
        let id = resolve(p, args.revision.as_deref().unwrap_or("HEAD"))?;
        let mut tag = Tag {
            target: id,
            annotation: None,
        };
        if let Some(message) = args.message {
            ensure!(!message.trim().is_empty(), "Empty tag message");
            tag.annotation = Some(Annotation {
                message,
                tagger: crate::commit::resolve_commit_author(p),
                timestamp: crate::commit::current_unix_timestamp(),
                signature: None,
            });
            if args.sign || args.local_user.is_some() {
                let sig = crate::commit::sign(
                    &tag.payload(&name)?,
                    args.local_user.as_deref().unwrap_or(""),
                    "tag",
                )?;
                tag.annotation.as_mut().unwrap().signature = Some(sig);
            }
        }
        write_bytes_atomic(&path, &tag.bytes()?)?;
    }
    Ok(())
}
