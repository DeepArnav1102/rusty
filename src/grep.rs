use crate::{
    index::Index,
    path_check::safe_join,
    state::{Repository, revision::resolve_revision, worktree},
    tree::load_tree_files,
};
use anyhow::{Context, Result, bail};
use globset::Glob;
use regex::RegexBuilder;
use std::collections::HashSet;
use std::io::{self, BufWriter, Write};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Show 1-based line numbers
    #[arg(short = 'n', long)]
    pub line_number: bool,
    /// Ignore case distinctions
    #[arg(short = 'i', long)]
    pub ignore_case: bool,
    /// Treat PATTERN as a regular expression
    #[arg(short = 'E', long)]
    pub regex: bool,
    /// Search the staging index instead of the working tree
    #[arg(long, conflicts_with = "revision")]
    pub cached: bool,
    /// Search a committed revision instead of the working tree
    #[arg(long, visible_alias = "rev", value_name = "REV")]
    pub revision: Option<String>,
    /// Show NUM lines of surrounding context
    #[arg(short = 'C', long, default_value_t = 0, value_name = "NUM")]
    pub context: usize,
    /// Print only paths containing matches
    #[arg(short = 'l', long = "files-with-matches", conflicts_with = "count")]
    pub files_with_matches: bool,
    /// Print the number of matching lines per file
    #[arg(short = 'c', long = "count")]
    pub count: bool,
    /// Pattern to search for
    #[arg(value_name = "PATTERN")]
    pub pattern: String,
    /// Optional file, directory, or glob filters
    #[arg(value_name = "PATH")]
    pub paths: Vec<String>,
}

enum PathFilter {
    Prefix(String),
    Glob(globset::GlobMatcher),
}

impl PathFilter {
    fn matches(&self, path: &str) -> bool {
        match self {
            PathFilter::Prefix(prefix) => {
                prefix.is_empty() || path == prefix || path.starts_with(&format!("{prefix}/"))
            }
            PathFilter::Glob(glob) => glob.is_match(path),
        }
    }
}

fn compile_filters(paths: &[String]) -> Result<Vec<PathFilter>> {
    let mut filters = Vec::new();
    for raw in paths {
        let replaced = raw.trim().replace('\\', "/");
        if replaced.is_empty() {
            bail!("Empty path filter");
        }
        if replaced.starts_with('/') {
            bail!("Path filter must be repository-relative: {raw}");
        }
        let normalized = replaced
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect::<Vec<_>>();
        if normalized.contains(&"..") {
            bail!("Path filter is outside the repository: {raw}");
        }
        let path = normalized.join("/");
        if path.contains(['*', '?', '[', '{']) {
            let glob = Glob::new(&path)
                .with_context(|| format!("Invalid path glob: {raw}"))?
                .compile_matcher();
            filters.push(PathFilter::Glob(glob));
        } else {
            filters.push(PathFilter::Prefix(path));
        }
    }
    Ok(filters)
}

fn include_path(path: &str, filters: &[PathFilter]) -> bool {
    filters.is_empty() || filters.iter().any(|filter| filter.matches(path))
}

pub fn grep(repo: &Repository, args: Args) -> Result<()> {
    let pattern = if args.regex {
        args.pattern.clone()
    } else {
        regex::escape(&args.pattern)
    };
    let matcher = RegexBuilder::new(&pattern)
        .case_insensitive(args.ignore_case)
        .build()
        .with_context(|| format!("Invalid regular expression: {}", args.pattern))?;
    let filters = compile_filters(&args.paths)?;

    type SourceLoader = Box<dyn FnOnce() -> Result<Option<Vec<u8>>>>;
    let mut sources: Vec<(String, SourceLoader)> = Vec::new();
    if let Some(rev) = &args.revision {
        let resolved = resolve_revision(&repo.rusty_dir, rev)
            .with_context(|| format!("Failed to resolve revision '{rev}'"))?;
        for (path, blob_hash) in load_tree_files(&repo.rusty_dir, &resolved.commit.tree)? {
            if !include_path(&path, &filters) {
                continue;
            }
            let rusty = repo.rusty_dir.clone();
            sources.push((
                path,
                Box::new(move || worktree::read_blob(&rusty, &blob_hash).map(Some)),
            ));
        }
    } else if args.cached {
        for (path, entry) in Index::load(&repo.rusty_dir)?.entries {
            if !include_path(&path, &filters) {
                continue;
            }
            let rusty = repo.rusty_dir.clone();
            sources.push((
                path,
                Box::new(move || worktree::read_blob(&rusty, &entry.blob_hash).map(Some)),
            ));
        }
    } else {
        for (path, _) in Index::load(&repo.rusty_dir)?.entries {
            if !include_path(&path, &filters) {
                continue;
            }
            let root = repo.root.clone();
            let rel = path.clone();
            sources.push((
                path,
                Box::new(move || {
                    let file = safe_join(&root, &rel)?;
                    if !file.is_file() {
                        return Ok(None);
                    }
                    Ok(Some(std::fs::read(file)?))
                }),
            ));
        }
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut found = false;
    for (path, load) in sources {
        let Some(data) = load()? else {
            continue;
        };
        if data.contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&data) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let matches: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| matcher.is_match(line).then_some(index))
            .collect();
        if matches.is_empty() {
            continue;
        }
        found = true;
        if args.files_with_matches {
            writeln!(out, "{path}")?;
            continue;
        }
        if args.count {
            writeln!(out, "{path}:{}", matches.len())?;
            continue;
        }
        if args.context == 0 {
            for &index in &matches {
                write_match(&mut out, &path, index + 1, lines[index], args.line_number)?;
            }
            continue;
        }

        let matched: HashSet<usize> = matches.iter().copied().collect();
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &index in &matches {
            let start = index.saturating_sub(args.context);
            let end = (index + args.context).min(lines.len() - 1);
            if let Some(last) = ranges.last_mut()
                && start <= last.1 + 1
            {
                last.1 = last.1.max(end);
            } else {
                ranges.push((start, end));
            }
        }
        for (range_index, (start, end)) in ranges.iter().enumerate() {
            if range_index > 0 {
                writeln!(out, "--")?;
            }
            for (index, &line) in lines.iter().enumerate().take(*end + 1).skip(*start) {
                if matched.contains(&index) {
                    write_match(&mut out, &path, index + 1, line, args.line_number)?;
                } else if args.line_number {
                    writeln!(out, "{path}-{}-{}", index + 1, line)?;
                } else {
                    writeln!(out, "{path}-{}", line)?;
                }
            }
        }
    }
    out.flush()?;
    if !found {
        std::process::exit(1);
    }
    Ok(())
}

fn write_match(
    out: &mut impl Write,
    path: &str,
    line_number: usize,
    line: &str,
    numbers: bool,
) -> io::Result<()> {
    if numbers {
        writeln!(out, "{path}:{line_number}:{line}")
    } else {
        writeln!(out, "{path}:{line}")
    }
}
