use crate::{
    diff::differ::{Differ, MyersDiffer, Op},
    index::IndexEntry,
    objects,
    state::worktree,
};
use anyhow::{Result, bail, ensure};
use std::{
    fs,
    io::{self, Read, Seek, Write},
    path::Path,
};

pub fn confirm(question: &str) -> Result<bool> {
    loop {
        eprint!("{question} [y/n/q] ");
        io::stderr().flush()?;
        let mut line = String::new();
        ensure!(
            io::stdin().read_line(&mut line)? > 0,
            "Input ended; cancelled"
        );
        match line.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" | "" => return Ok(false),
            "q" | "quit" => bail!("Cancelled"),
            _ => continue,
        }
    }
}

#[derive(PartialEq)]
pub struct Version {
    bytes: Vec<u8>,
    executable: bool,
}
impl Version {
    pub fn disk(path: &Path, fallback: bool) -> Result<Option<Self>> {
        if !worktree::file_type(path)?.is_some_and(|t| t.is_file()) {
            return Ok(None);
        }
        Ok(Some(Self {
            bytes: fs::read(path)?,
            executable: crate::index::executable(&fs::symlink_metadata(path)?).unwrap_or(fallback),
        }))
    }
    pub fn stored(p: &Path, entry: Option<&IndexEntry>) -> Result<Option<Self>> {
        entry
            .map(|e| {
                Ok(Self {
                    bytes: worktree::read_blob(p, &e.blob_hash)?,
                    executable: e.executable,
                })
            })
            .transpose()
    }
    pub fn entry(&self) -> IndexEntry {
        IndexEntry {
            blob_hash: objects::hash_bytes(&self.bytes),
            executable: self.executable,
        }
    }
}

/// Delay object publication until all prompts succeed. Spill larger selections
/// to a private temporary file instead of keeping the whole batch in memory.
pub struct Selections {
    data: tempfile::SpooledTempFile,
    lengths: Vec<usize>,
}

impl Selections {
    pub fn new() -> Self {
        Self {
            data: tempfile::spooled_tempfile(1024 * 1024),
            lengths: Vec::new(),
        }
    }

    pub fn push(&mut self, chosen: Option<Version>) -> Result<()> {
        if let Some(version) = chosen {
            self.data.write_all(&version.bytes)?;
            self.lengths.push(version.bytes.len());
        }
        Ok(())
    }

    pub fn publish(mut self, repo: &Path) -> Result<()> {
        self.data.rewind()?;
        let mut bytes = Vec::new();
        for length in self.lengths {
            bytes.resize(length, 0);
            self.data.read_exact(&mut bytes)?;
            objects::publish(repo, "blobs", &bytes)?;
        }
        Ok(())
    }
}

/// Compute a selection without publishing any blobs.
pub fn select(
    label: &str,
    old: Option<Version>,
    new: Option<Version>,
    patch: bool,
) -> Result<Option<Version>> {
    let selected = if old == new {
        old
    } else if patch
        && let (Some(a), Some(b)) = (&old, &new)
        && !a.bytes.contains(&0)
        && !b.bytes.contains(&0)
        && let (Ok(x), Ok(y)) = (std::str::from_utf8(&a.bytes), std::str::from_utf8(&b.bytes))
    {
        let executable = if a.executable != b.executable
            && confirm(&format!("{label}: change executable bit?"))?
        {
            b.executable
        } else {
            a.executable
        };
        Some(Version {
            bytes: hunks(label, x, y)?.into_bytes(),
            executable,
        })
    } else if confirm(&format!("{label} (whole file)?"))? {
        new
    } else {
        old
    };
    Ok(selected)
}

fn hunks(label: &str, x: &str, y: &str) -> Result<String> {
    let a = x.split_inclusive('\n').collect::<Vec<_>>();
    let b = y.split_inclusive('\n').collect::<Vec<_>>();
    let mut result = String::new();
    let ops = MyersDiffer.diff(&a, &b);
    let mut ops = ops.iter().peekable();
    let mut line = 1;
    while let Some(op) = ops.peek() {
        if let Op::Equal { a_index, len, .. } = **op {
            result.extend(a[a_index..a_index + len].iter().copied());
            line += len;
            ops.next();
            continue;
        }
        let (mut before, mut after) = (String::new(), String::new());
        eprintln!("@@ {label}:{line} @@");
        while let Some(op) = ops.next_if(|op| !matches!(op, Op::Equal { .. })) {
            match *op {
                Op::Delete { a_index } => {
                    before.push_str(a[a_index]);
                    line += 1;
                    eprintln!("-{}", a[a_index].trim_end_matches('\n'));
                }
                Op::Insert { b_index } => {
                    after.push_str(b[b_index]);
                    eprintln!("+{}", b[b_index].trim_end_matches('\n'));
                }
                Op::Equal { .. } => unreachable!(),
            }
        }
        result.push_str(if confirm("Apply this hunk?")? {
            &after
        } else {
            &before
        });
    }
    Ok(result)
}
