use crate::{
    commit, diff,
    repository::{resolve, snapshot},
    state::worktree,
};
use anyhow::{Context, Result};
use std::{
    io::{self, Write},
    path::Path,
};

fn diff(p: &Path, from: &str, to: &str) -> Result<()> {
    diff::run_diff(
        p,
        &diff::DiffArgs {
            from: Some(from.into()),
            to: Some(to.into()),
            cached: false,
            pathspec: vec![],
            algorithm: diff::differ::DiffAlgorithm::Myers,
            context: 3,
            find_renames: false,
            rename_similarity: 50,
            minimal: false,
            ignore_whitespace: false,
            semantic: false,
            format: Default::default(),
            color: Default::default(),
        },
        &mut io::stdout(),
    )
}

pub fn show(p: &Path, spec: &str) -> Result<()> {
    if let Some((rev, path)) = spec.split_once(':') {
        let files = snapshot(p, &resolve(p, rev)?)?;
        let blob = files.get(path).context("Path not in snapshot")?;
        io::stdout().write_all(&worktree::read_blob(p, &blob.blob_hash)?)?;
        return Ok(());
    }
    let resolved = crate::state::revision::resolve_revision(p, spec)?;
    if let Some(note) = resolved.annotation {
        println!("tag {spec}");
        if let Some(tagger) = note.tagger {
            println!("Tagger: {tagger}");
        }
        if let Some(timestamp) = note.timestamp {
            println!("Tagged at: {timestamp}");
        }
        println!("\n{}\n", note.message);
    }
    let id = resolved.commit_id;
    let (c, info) = commit::get_commit_details(p, &id)?;
    println!("commit {id}\ntree {}", c.tree);
    if let Some(author) = info.author {
        println!("Author: {author}")
    }
    if let Some(time) = info.timestamp {
        println!("Timestamp: {time}")
    }
    println!("\n{}\n", c.message);
    if let Some(parent) = c.parents.first() {
        diff(p, parent, &id)?;
    } else {
        for (name, entry) in snapshot(p, &id)? {
            let data = worktree::read_blob(p, &entry.blob_hash)?;
            println!("--- /dev/null\n+++ b/{name}");
            if let Ok(text) = std::str::from_utf8(&data) {
                println!("@@ -0,0 +1,{} @@", text.lines().count());
                for line in text.lines() {
                    println!("+{line}")
                }
            } else {
                println!("Binary file added")
            }
        }
    }
    Ok(())
}
