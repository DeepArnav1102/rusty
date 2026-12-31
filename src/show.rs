use crate::{
    commit, diff,
    repository::{resolve, snapshot},
    state::worktree,
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, Write},
    path::Path,
};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Commit, tag or REV:path expression
    #[arg(default_value = "HEAD")]
    pub object: String,
    /// Detect renames in the displayed diff
    #[arg(short = 'M', long)]
    pub find_renames: bool,
    /// Show a diffstat instead of a patch
    #[arg(long, conflicts_with = "json")]
    pub stat: bool,
    /// Emit commit metadata and diff as JSON
    #[arg(long)]
    pub json: bool,
    /// Select a 1-based parent to compare a merge commit against
    #[arg(long, value_name = "N")]
    pub parent: Option<usize>,
}

pub fn show(p: &Path, args: Args) -> Result<()> {
    if let Some((rev, path)) = args.object.split_once(':') {
        ensure!(!path.trim().is_empty(), "Path cannot be empty");
        ensure!(
            args.parent.is_none() && !args.stat && !args.json,
            "Options do not apply to REV:path"
        );
        let files = snapshot(p, &resolve(p, rev)?)?;
        let blob = files.get(path).context("Path not in snapshot")?;
        io::stdout().write_all(&worktree::read_blob(p, &blob.blob_hash)?)?;
        return Ok(());
    }
    let resolved = crate::state::revision::resolve_revision(p, &args.object)?;
    let id = resolved.commit_id.clone();
    let (c, info) = commit::get_commit_details(p, &id)?;
    let parent_index = match args.parent {
        Some(n) => {
            ensure!(
                n >= 1 && n <= c.parents.len(),
                "Commit {id} has {} parent(s), cannot select parent {n}",
                c.parents.len()
            );
            Some(n)
        }
        None => (!c.parents.is_empty()).then_some(1),
    };
    let from = match parent_index {
        Some(n) => c.parents[n - 1].clone(),
        None => "@empty".to_string(),
    };
    let format = if args.json {
        diff::renderer::DiffFormat::Json
    } else if args.stat {
        diff::renderer::DiffFormat::Stat
    } else {
        diff::renderer::DiffFormat::Unified
    };
    let dargs = diff::DiffArgs {
        from: Some(from),
        to: Some(id.clone()),
        cached: false,
        quiet: false,
        ext_diff: false,
        pathspec: vec![],
        algorithm: diff::differ::DiffAlgorithm::Myers,
        context: 3,
        find_renames: args.find_renames,
        rename_similarity: 50,
        minimal: false,
        ignore_whitespace: false,
        semantic: false,
        format,
        color: Default::default(),
    };
    let built = diff::build_diff(p, &dargs)?;
    if args.json {
        let value = serde_json::json!({
            "commit": id,
            "tree": c.tree,
            "parents": c.parents,
            "selected_parent": parent_index,
            "author": info.author,
            "timestamp": info.timestamp,
            "message": c.message,
            "tag": resolved.annotation,
            "diff": built,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    if let Some(note) = resolved.annotation {
        println!("tag {}", args.object);
        if let Some(tagger) = note.tagger {
            println!("Tagger: {tagger}");
        }
        if let Some(timestamp) = note.timestamp {
            println!("Tagged at: {timestamp}");
        }
        println!("\n{}\n", note.message);
    }
    println!("commit {id}\ntree {}", c.tree);
    if let Some(parent) = parent_index.and_then(|n| c.parents.get(n - 1))
        && c.parents.len() > 1
    {
        println!("Parent: {parent}");
    }
    if let Some(author) = info.author {
        println!("Author: {author}")
    }
    if let Some(time) = info.timestamp {
        println!("Timestamp: {time}")
    }
    println!("\n{}\n", c.message);
    let renderer = diff::renderer::build_renderer(format, Default::default());
    let mut stdout = io::stdout();
    renderer.render(&built, &mut stdout)?;
    stdout.flush()?;
    Ok(())
}
