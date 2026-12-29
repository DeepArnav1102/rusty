use crate::{
    index::Index,
    path_check::safe_join,
    state::{Repository, worktree},
};
use anyhow::Result;
use std::fs;

pub fn grep(
    repo: &Repository,
    numbers: bool,
    fold: bool,
    cached: bool,
    pattern: &str,
) -> Result<()> {
    let needle = fold.then(|| pattern.to_lowercase());
    let mut found = false;
    for (path, entry) in Index::load(&repo.rusty_dir)?.entries {
        let data = if cached {
            worktree::read_blob(&repo.rusty_dir, &entry.blob_hash)?
        } else {
            let file = safe_join(&repo.root, &path)?;
            if !file.is_file() {
                continue;
            }
            fs::read(file)?
        };
        if data.contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&data) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            if needle.as_ref().map_or_else(
                || line.contains(pattern),
                |s| line.to_lowercase().contains(s),
            ) {
                found = true;
                print!("{path}:");
                if numbers {
                    print!("{}:", i + 1);
                }
                println!("{line}");
            }
        }
    }
    if !found {
        std::process::exit(1)
    }
    Ok(())
}
