use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use crate::commit::{Commit, CommitMetadata, get_commit_details};
use crate::path_check::validate_ref_path;
use crate::state::revision::resolve_revision;
use crate::state::worktree::read_blob;
use crate::tree::load_tree_files;

const MAX_LCS_CELLS: usize = 250_000;
const UNCOMMITTED_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone)]
pub struct BlameOptions {
    pub file: Option<String>,
    pub rev: String,
    pub lines: Option<String>,
    pub first_parent: bool,
    pub short: bool,
    pub show_message: bool,
    pub working_tree: bool,
    pub ignore_whitespace: bool,
    pub find_copies: bool,
    pub incremental: bool,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileCommitChangeSummary {
    commit_hash: String,
    short_commit: String,
    author: String,
    date: String,
    message: String,
    added: usize,
    deleted: usize,
    diff_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlameLine {
    pub line_number: usize,
    pub commit: String,
    pub short_commit: String,
    pub author: String,
    pub timestamp: Option<u64>,
    pub date: String,
    pub message: String,
    pub content: String,
}

#[derive(Debug, Clone)]
struct BlameOwner {
    commit_hash: String,
    author: Option<String>,
    timestamp: Option<u64>,
    message: String,
    is_uncommitted: bool,
}

pub fn run_blame(repo_path: &Path, options: &BlameOptions) -> Result<()> {
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;
    let cwd = std::env::current_dir()?.canonicalize()?;

    let interactive = options.file.is_none();
    let chosen_file = match &options.file {
        Some(file) => file.clone(),
        None => {
            if options.json
                || options.incremental
                || !io::stdin().is_terminal()
                || !io::stdout().is_terminal()
            {
                bail!("Missing <FILE>. Usage: rusty blame <FILE> [REV]");
            }
            match prompt_for_file(repo_path, &options.rev)? {
                Some(file) => file,
                None => return Ok(()),
            }
        }
    };

    let rel_path = resolve_repo_rel_path(&repo_root, &cwd, &chosen_file)?;
    let mut effective_options = options.clone();
    effective_options.file = Some(chosen_file);
    if interactive && !effective_options.short {
        effective_options.show_message = true;
    }

    let lines = compute_blame(repo_path, &repo_root, &rel_path, &effective_options)?;

    if effective_options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&lines).context("Failed to serialize blame JSON")?
        );
        return Ok(());
    }

    if effective_options.incremental {
        if !lines.is_empty() {
            print!("{}", render_blame_incremental(&lines, &rel_path));
        }
        return Ok(());
    }

    if !lines.is_empty() {
        print!("{}", render_blame_text(&lines, &effective_options));
    }

    if interactive {
        show_interactive_file_changes(repo_path, &rel_path, &effective_options.rev, &lines)?;
    }

    Ok(())
}

fn prompt_for_file(repo_path: &Path, rev: &str) -> Result<Option<String>> {
    validate_rev_expression(rev)?;
    let resolved = resolve_revision(repo_path, rev)
        .with_context(|| format!("Failed to resolve revision '{}'", rev))?;
    let tree_files = load_tree_files(repo_path, &resolved.commit.tree)?;

    if tree_files.is_empty() {
        println!("No tracked files at revision '{}'.", rev);
        return Ok(None);
    }

    println!("Tracked files at {}:", rev);
    let max_preview = 25usize;
    for path in tree_files.keys().take(max_preview) {
        println!("  {}", path);
    }
    if tree_files.len() > max_preview {
        println!("  ... ({} more file(s))", tree_files.len() - max_preview);
    }

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    loop {
        print!("\nEnter file path to blame (or 'e' to exit): ");
        io::stdout().flush()?;

        let mut input = String::new();
        if reader.read_line(&mut input)? == 0 {
            return Ok(None);
        }
        let trimmed = input.trim();
        if trimmed.eq_ignore_ascii_case("e") {
            return Ok(None);
        }
        if trimmed.is_empty() {
            println!("Please enter a file path, or 'e' to exit.");
            continue;
        }
        return Ok(Some(trimmed.to_string()));
    }
}

fn show_interactive_file_changes(
    repo_path: &Path,
    rel_path: &str,
    rev: &str,
    blamed_lines: &[BlameLine],
) -> Result<()> {
    let summaries = collect_file_commit_changes(repo_path, rel_path, rev, blamed_lines)?;
    if summaries.is_empty() {
        return Ok(());
    }

    println!("\nChanges made to '{}':", rel_path);
    for s in &summaries {
        println!(
            "  {}  {}  {}  (+{}, -{})  {}",
            s.short_commit, s.author, s.date, s.added, s.deleted, s.message
        );
    }

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    loop {
        print!("\nSee line diff for commit? (enter hash/prefix, 'all', or 'e' to exit): ");
        io::stdout().flush()?;

        let mut input = String::new();
        if reader.read_line(&mut input)? == 0 {
            break;
        }
        let query = input.trim();
        if query.is_empty() || query.eq_ignore_ascii_case("e") {
            break;
        }

        if query.eq_ignore_ascii_case("all") {
            for s in &summaries {
                print_commit_file_diff(s);
            }
            continue;
        }

        let matched: Vec<&FileCommitChangeSummary> = summaries
            .iter()
            .filter(|s| s.commit_hash.starts_with(query))
            .collect();

        match matched.len() {
            0 => println!("No commit matching '{}' in '{}'.", query, rel_path),
            1 => print_commit_file_diff(matched[0]),
            n => println!("Ambiguous prefix '{}' (matches {} commits).", query, n),
        }
    }

    Ok(())
}

fn collect_file_commit_changes(
    repo_path: &Path,
    rel_path: &str,
    rev: &str,
    blamed_lines: &[BlameLine],
) -> Result<Vec<FileCommitChangeSummary>> {
    let mut seen_hashes = HashSet::new();
    let mut commit_hashes = Vec::new();
    for line in blamed_lines {
        if line.commit != UNCOMMITTED_HASH && seen_hashes.insert(line.commit.clone()) {
            commit_hashes.push(line.commit.clone());
        }
    }

    if commit_hashes.is_empty()
        && let Ok(resolved) = resolve_revision(repo_path, rev)
    {
        commit_hashes.push(resolved.commit_id);
    }

    let mut tree_cache = HashMap::new();
    let mut blob_cache = HashMap::new();
    let mut commit_cache = HashMap::new();
    let mut summaries = Vec::new();

    for hash in commit_hashes {
        let (commit, meta) = load_commit_cached(repo_path, &hash, &mut commit_cache)?;
        let cur_tree = load_tree_cached(repo_path, &commit.tree, &mut tree_cache)?;
        let cur_lines: Vec<String> = match cur_tree.get(rel_path) {
            Some(blob) => load_blob_lines(repo_path, rel_path, blob, &mut blob_cache)?
                .as_ref()
                .clone(),
            None => Vec::new(),
        };

        let parent_lines: Vec<String> = match commit.parents.first() {
            Some(parent_hash) => {
                let (p_commit, _) = load_commit_cached(repo_path, parent_hash, &mut commit_cache)?;
                let p_tree = load_tree_cached(repo_path, &p_commit.tree, &mut tree_cache)?;
                match p_tree.get(rel_path) {
                    Some(blob) => load_blob_lines(repo_path, rel_path, blob, &mut blob_cache)?
                        .as_ref()
                        .clone(),
                    None => Vec::new(),
                }
            }
            None => Vec::new(),
        };

        let diff_lines = compute_file_diff_lines(&parent_lines, &cur_lines);
        let added = diff_lines.iter().filter(|l| l.starts_with("+ ")).count();
        let deleted = diff_lines.iter().filter(|l| l.starts_with("- ")).count();
        let owner = BlameOwner {
            commit_hash: hash.clone(),
            author: meta.author.clone(),
            timestamp: meta.timestamp,
            message: commit.message.clone(),
            is_uncommitted: false,
        };

        summaries.push(FileCommitChangeSummary {
            short_commit: hash[..8.min(hash.len())].to_string(),
            commit_hash: hash,
            author: meta.author.unwrap_or_else(|| "unknown".to_string()),
            date: format_owner_date(repo_path, &owner),
            message: commit.message.lines().next().unwrap_or("").to_string(),
            added,
            deleted,
            diff_lines,
        });
    }

    Ok(summaries)
}

fn compute_file_diff_lines(old_lines: &[String], new_lines: &[String]) -> Vec<String> {
    let matches = align_lines(old_lines, new_lines, false);
    let mut out = Vec::new();
    let (mut old_idx, mut new_idx) = (0usize, 0usize);

    for (m_old, m_new) in matches {
        while old_idx < m_old {
            out.push(format!("- {}", old_lines[old_idx]));
            old_idx += 1;
        }
        while new_idx < m_new {
            out.push(format!("+ {}", new_lines[new_idx]));
            new_idx += 1;
        }
        old_idx = m_old + 1;
        new_idx = m_new + 1;
    }

    while old_idx < old_lines.len() {
        out.push(format!("- {}", old_lines[old_idx]));
        old_idx += 1;
    }
    while new_idx < new_lines.len() {
        out.push(format!("+ {}", new_lines[new_idx]));
        new_idx += 1;
    }

    out
}

fn print_commit_file_diff(summary: &FileCommitChangeSummary) {
    const MAX_DIFF_PREVIEW: usize = 60;
    const GREEN: &str = "\x1b[32m";
    const RED: &str = "\x1b[31m";
    const RESET: &str = "\x1b[0m";

    println!(
        "\n--- {} ({} | {}) ---\n    {}",
        summary.short_commit, summary.author, summary.date, summary.message
    );
    if summary.diff_lines.is_empty() {
        println!("    (no line changes compared to first parent)");
        return;
    }

    let use_color = io::stdout().is_terminal();
    for line in summary.diff_lines.iter().take(MAX_DIFF_PREVIEW) {
        if use_color && line.starts_with("+ ") {
            println!("    {}{}{}", GREEN, line, RESET);
        } else if use_color && line.starts_with("- ") {
            println!("    {}{}{}", RED, line, RESET);
        } else {
            println!("    {}", line);
        }
    }
    if summary.diff_lines.len() > MAX_DIFF_PREVIEW {
        println!(
            "    ... ({} more diff line(s))",
            summary.diff_lines.len() - MAX_DIFF_PREVIEW
        );
    }
}

pub fn compute_blame(
    repo_path: &Path,
    repo_root: &Path,
    rel_path: &str,
    options: &BlameOptions,
) -> Result<Vec<BlameLine>> {
    validate_rev_expression(&options.rev)?;

    let resolved = resolve_revision(repo_path, &options.rev)
        .with_context(|| format!("Failed to resolve revision '{}'", options.rev))?;

    let mut tree_cache: HashMap<String, BTreeMap<String, String>> = HashMap::new();
    let mut blob_cache: HashMap<String, Arc<Vec<String>>> = HashMap::new();
    let mut commit_cache: HashMap<String, (Commit, CommitMetadata)> = HashMap::new();

    let head_tree_files = load_tree_cached(repo_path, &resolved.commit.tree, &mut tree_cache)?;

    let (target_lines, mut initial_owners, mut initial_mapping) = if options.working_tree {
        if !options.rev.eq_ignore_ascii_case("HEAD") {
            bail!("--working-tree can only be used with HEAD (default revision)");
        }
        let disk_path = repo_root.join(rel_path);
        if !disk_path.is_file() {
            bail!("File '{}' does not exist in the working tree", rel_path);
        }
        let disk_bytes = fs::read(&disk_path)
            .with_context(|| format!("Failed to read working-tree file '{}'", rel_path))?;
        let disk_text = decode_utf8_lines(rel_path, &disk_bytes)?;
        let total = disk_text.len();

        let mut owners = vec![None; total];
        let mut head_mapping = Vec::new();

        if let Some(head_blob) = head_tree_files.get(rel_path) {
            let head_lines = load_blob_lines(repo_path, rel_path, head_blob, &mut blob_cache)?;
            let matches = align_lines(&head_lines, &disk_text, options.ignore_whitespace);
            head_mapping = vec![None; head_lines.len()];
            let mut matched_wt = vec![false; total];
            for (h_idx, wt_idx) in matches {
                head_mapping[h_idx] = Some(wt_idx);
                matched_wt[wt_idx] = true;
            }
            let now_ts = current_unix_secs();
            for (wt_idx, is_matched) in matched_wt.iter().enumerate() {
                if !is_matched {
                    owners[wt_idx] = Some(uncommitted_owner(now_ts));
                }
            }
        } else {
            let now_ts = current_unix_secs();
            for owner in &mut owners {
                *owner = Some(uncommitted_owner(now_ts));
            }
        }

        (disk_text, owners, head_mapping)
    } else {
        let blob_hash = head_tree_files.get(rel_path).ok_or_else(|| {
            anyhow::anyhow!(
                "Path '{}' does not exist at revision '{}'",
                rel_path,
                options.rev
            )
        })?;
        let lines = load_blob_lines(repo_path, rel_path, blob_hash, &mut blob_cache)?;
        let mapping: Vec<Option<usize>> = (0..lines.len()).map(Some).collect();
        let owners = vec![None; lines.len()];
        (lines.as_ref().clone(), owners, mapping)
    };

    let total_lines = target_lines.len();
    let (range_start, range_end) = parse_line_range(options.lines.as_deref(), total_lines)?;

    if total_lines == 0 {
        return Ok(Vec::new());
    }

    // Track only lines that are both in the requested range and not yet owned
    // (for example when --working-tree already attributed uncommitted lines).
    for item in &mut initial_mapping {
        if let Some(target_idx) = *item
            && (target_idx < range_start - 1
                || target_idx >= range_end
                || initial_owners[target_idx].is_some())
        {
            *item = None;
        }
    }

    if initial_mapping.iter().any(Option::is_some) {
        attribute_lines(
            repo_path,
            rel_path,
            &resolved.commit_id,
            initial_mapping,
            options,
            &mut initial_owners,
            &mut tree_cache,
            &mut blob_cache,
            &mut commit_cache,
        )?;
    }

    let mut out = Vec::with_capacity(range_end - range_start + 1);
    for idx in (range_start - 1)..range_end {
        let owner = initial_owners[idx].clone().unwrap_or_else(|| BlameOwner {
            commit_hash: resolved.commit_id.clone(),
            author: None,
            timestamp: None,
            message: resolved.commit.message.clone(),
            is_uncommitted: false,
        });

        let date = format_owner_date(repo_path, &owner);
        let short_commit = owner.commit_hash[..8.min(owner.commit_hash.len())].to_string();
        let author = owner.author.unwrap_or_else(|| "unknown".to_string());

        out.push(BlameLine {
            line_number: idx + 1,
            commit: owner.commit_hash,
            short_commit,
            author,
            timestamp: owner.timestamp,
            date,
            message: owner.message,
            content: target_lines[idx].clone(),
        });
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn attribute_lines(
    repo_path: &Path,
    rel_path: &str,
    start_commit_id: &str,
    start_mapping: Vec<Option<usize>>,
    options: &BlameOptions,
    owners: &mut [Option<BlameOwner>],
    tree_cache: &mut HashMap<String, BTreeMap<String, String>>,
    blob_cache: &mut HashMap<String, Arc<Vec<String>>>,
    commit_cache: &mut HashMap<String, (Commit, CommitMetadata)>,
) -> Result<()> {
    let mut queue = VecDeque::new();
    let mut queued_set = HashSet::new();
    let mut pending_mappings: HashMap<(String, String), Vec<Option<usize>>> = HashMap::new();

    let start_key = (start_commit_id.to_string(), rel_path.to_string());
    pending_mappings.insert(start_key.clone(), start_mapping);
    queue.push_back(start_key.clone());
    queued_set.insert(start_key);

    let mut steps = 0usize;
    let max_steps = 100_000usize;

    while let Some(key) = queue.pop_front() {
        queued_set.remove(&key);
        steps += 1;
        if steps > max_steps {
            bail!("Commit history traversal exceeded safety limit (possible cycle)");
        }
        let (commit_id, cur_path) = key;

        let Some(mut cur_mapping) = pending_mappings.remove(&(commit_id.clone(), cur_path.clone()))
        else {
            continue;
        };

        // Drop any lines already attributed by another branch path.
        for slot in &mut cur_mapping {
            if let Some(target_idx) = *slot
                && owners[target_idx].is_some()
            {
                *slot = None;
            }
        }
        if !cur_mapping.iter().any(Option::is_some) {
            continue;
        }

        let (commit, meta) = load_commit_cached(repo_path, &commit_id, commit_cache)?;
        let cur_tree = load_tree_cached(repo_path, &commit.tree, tree_cache)?;
        let Some(cur_blob_hash) = cur_tree.get(&cur_path).cloned() else {
            continue;
        };

        let parents_to_check: Vec<String> = if options.first_parent {
            commit.parents.iter().take(1).cloned().collect()
        } else {
            commit.parents.clone()
        };

        if parents_to_check.is_empty() {
            assign_remaining(&commit_id, &commit, &meta, &cur_mapping, owners);
            continue;
        }

        let mut remaining_mapping = cur_mapping;

        for parent_id in parents_to_check {
            if !remaining_mapping.iter().any(Option::is_some) {
                break;
            }
            if parent_id == commit_id {
                continue;
            }

            let (parent_commit, _) = load_commit_cached(repo_path, &parent_id, commit_cache)?;
            let parent_tree = load_tree_cached(repo_path, &parent_commit.tree, tree_cache)?;
            let parent_source = if parent_tree.contains_key(&cur_path) {
                Some((cur_path.clone(), parent_tree[&cur_path].clone()))
            } else {
                find_parent_source(
                    repo_path,
                    &cur_tree,
                    &parent_tree,
                    &cur_path,
                    &cur_blob_hash,
                    options.find_copies,
                    options.ignore_whitespace,
                    blob_cache,
                )?
            };
            let Some((parent_path, parent_blob_hash)) = parent_source else {
                continue;
            };

            let parent_key = (parent_id.clone(), parent_path.clone());
            if parent_blob_hash == cur_blob_hash {
                enqueue_mapping(
                    parent_key,
                    remaining_mapping.clone(),
                    &mut pending_mappings,
                    &mut queue,
                    &mut queued_set,
                );
                remaining_mapping.fill(None);
                break;
            }

            let cur_lines = load_blob_lines(repo_path, &cur_path, &cur_blob_hash, blob_cache)?;
            let parent_lines =
                load_blob_lines(repo_path, &parent_path, &parent_blob_hash, blob_cache)?;
            let matches = align_lines(&parent_lines, &cur_lines, options.ignore_whitespace);

            let mut parent_mapping = vec![None; parent_lines.len()];
            let mut forwarded_any = false;
            for (p_idx, c_idx) in matches {
                if let Some(target_idx) = remaining_mapping[c_idx] {
                    parent_mapping[p_idx] = Some(target_idx);
                    remaining_mapping[c_idx] = None;
                    forwarded_any = true;
                }
            }

            if forwarded_any {
                enqueue_mapping(
                    parent_key,
                    parent_mapping,
                    &mut pending_mappings,
                    &mut queue,
                    &mut queued_set,
                );
            }
        }

        if remaining_mapping.iter().any(Option::is_some) {
            assign_remaining(&commit_id, &commit, &meta, &remaining_mapping, owners);
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn find_parent_source(
    repo_path: &Path,
    cur_tree: &BTreeMap<String, String>,
    parent_tree: &BTreeMap<String, String>,
    cur_path: &str,
    cur_blob_hash: &str,
    find_copies: bool,
    ignore_whitespace: bool,
    blob_cache: &mut HashMap<String, Arc<Vec<String>>>,
) -> Result<Option<(String, String)>> {
    let cur_lines = load_blob_lines(repo_path, cur_path, cur_blob_hash, blob_cache)?;
    if cur_lines.is_empty() {
        return Ok(None);
    }
    let candidates: Vec<(&String, &String)> = parent_tree
        .iter()
        .filter(|(path, _)| {
            path.as_str() != cur_path && (find_copies || !cur_tree.contains_key(*path))
        })
        .collect();
    // Exact content match is always the strongest rename/copy signal.
    for (path, hash) in &candidates {
        if *hash == cur_blob_hash {
            return Ok(Some(((*path).clone(), (*hash).clone())));
        }
    }
    let mut best: Option<(usize, String, String)> = None;
    for (path, hash) in candidates {
        let parent_lines = load_blob_lines(repo_path, path, hash, blob_cache)?;
        if parent_lines.is_empty() {
            continue;
        }
        let matches = align_lines(&parent_lines, &cur_lines, ignore_whitespace);
        let total = parent_lines.len() + cur_lines.len();
        let similarity = (matches.len() * 200).checked_div(total).unwrap_or(100);
        if similarity >= 50
            && best
                .as_ref()
                .is_none_or(|(score, _, _)| similarity > *score)
        {
            best = Some((similarity, (*path).clone(), (*hash).clone()));
        }
    }
    Ok(best.map(|(_, path, hash)| (path, hash)))
}

fn enqueue_mapping(
    parent_key: (String, String),
    mapping: Vec<Option<usize>>,
    pending_mappings: &mut HashMap<(String, String), Vec<Option<usize>>>,
    queue: &mut VecDeque<(String, String)>,
    queued_set: &mut HashSet<(String, String)>,
) {
    if let Some(existing) = pending_mappings.get_mut(&parent_key) {
        for (dst, src) in existing.iter_mut().zip(mapping) {
            if dst.is_none() {
                *dst = src;
            }
        }
    } else {
        pending_mappings.insert(parent_key.clone(), mapping);
    }

    if queued_set.insert(parent_key.clone()) {
        queue.push_back(parent_key);
    }
}

fn assign_remaining(
    commit_id: &str,
    commit: &Commit,
    meta: &CommitMetadata,
    mapping: &[Option<usize>],
    owners: &mut [Option<BlameOwner>],
) {
    let owner = BlameOwner {
        commit_hash: commit_id.to_string(),
        author: meta.author.clone(),
        timestamp: meta.timestamp,
        message: commit.message.clone(),
        is_uncommitted: false,
    };

    for target_idx in mapping.iter().flatten() {
        if owners[*target_idx].is_none() {
            owners[*target_idx] = Some(owner.clone());
        }
    }
}

fn uncommitted_owner(timestamp: u64) -> BlameOwner {
    BlameOwner {
        commit_hash: UNCOMMITTED_HASH.to_string(),
        author: Some("Not Committed Yet".to_string()),
        timestamp: Some(timestamp),
        message: "Uncommitted working-tree changes".to_string(),
        is_uncommitted: true,
    }
}

fn load_commit_cached(
    repo_path: &Path,
    commit_id: &str,
    cache: &mut HashMap<String, (Commit, CommitMetadata)>,
) -> Result<(Commit, CommitMetadata)> {
    if let Some(cached) = cache.get(commit_id) {
        return Ok(cached.clone());
    }
    let loaded = get_commit_details(repo_path, commit_id)?;
    cache.insert(commit_id.to_string(), loaded.clone());
    Ok(loaded)
}

fn load_tree_cached(
    repo_path: &Path,
    tree_hash: &str,
    cache: &mut HashMap<String, BTreeMap<String, String>>,
) -> Result<BTreeMap<String, String>> {
    if let Some(cached) = cache.get(tree_hash) {
        return Ok(cached.clone());
    }
    let files = load_tree_files(repo_path, tree_hash)?;
    cache.insert(tree_hash.to_string(), files.clone());
    Ok(files)
}

fn load_blob_lines(
    repo_path: &Path,
    rel_path: &str,
    blob_hash: &str,
    cache: &mut HashMap<String, Arc<Vec<String>>>,
) -> Result<Arc<Vec<String>>> {
    if let Some(cached) = cache.get(blob_hash) {
        return Ok(Arc::clone(cached));
    }
    let bytes = read_blob(repo_path, blob_hash)?;
    let lines = Arc::new(decode_utf8_lines(rel_path, &bytes)?);
    cache.insert(blob_hash.to_string(), Arc::clone(&lines));
    Ok(lines)
}

fn decode_utf8_lines(rel_path: &str, bytes: &[u8]) -> Result<Vec<String>> {
    if bytes.iter().take(8000).any(|&b| b == 0) {
        bail!("Cannot blame binary file '{}'", rel_path);
    }
    let text = std::str::from_utf8(bytes)
        .with_context(|| format!("Cannot blame non-UTF-8 file '{}'", rel_path))?;
    Ok(text.lines().map(str::to_string).collect())
}

/// Align identical lines between `old_lines` and `new_lines` using prefix/suffix
/// trimming plus LCS (or a linear-space greedy fallback for massive diffs).
fn align_lines(
    old_lines: &[String],
    new_lines: &[String],
    ignore_whitespace: bool,
) -> Vec<(usize, usize)> {
    let old_norm = ignore_whitespace.then(|| {
        old_lines
            .iter()
            .map(|line| strip_whitespace(line))
            .collect::<Vec<_>>()
    });
    let new_norm = ignore_whitespace.then(|| {
        new_lines
            .iter()
            .map(|line| strip_whitespace(line))
            .collect::<Vec<_>>()
    });
    let equal = |old_idx: usize, new_idx: usize| match (&old_norm, &new_norm) {
        (Some(old), Some(new)) => old[old_idx] == new[new_idx],
        _ => old_lines[old_idx] == new_lines[new_idx],
    };

    let old_len = old_lines.len();
    let new_len = new_lines.len();

    let mut prefix = 0usize;
    while prefix < old_len && prefix < new_len && equal(prefix, prefix) {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while prefix + suffix < old_len
        && prefix + suffix < new_len
        && equal(old_len - 1 - suffix, new_len - 1 - suffix)
    {
        suffix += 1;
    }

    let mut matches = Vec::with_capacity(prefix + suffix);
    for i in 0..prefix {
        matches.push((i, i));
    }

    let old_mid_end = old_len - suffix;
    let new_mid_end = new_len - suffix;
    let old_mid = &old_lines[prefix..old_mid_end];
    let new_mid = &new_lines[prefix..new_mid_end];

    if !old_mid.is_empty() && !new_mid.is_empty() {
        if old_mid.len().saturating_mul(new_mid.len()) <= MAX_LCS_CELLS {
            let n = old_mid.len();
            let m = new_mid.len();
            let mut dp = vec![vec![0usize; m + 1]; n + 1];
            for i in (0..n).rev() {
                for j in (0..m).rev() {
                    dp[i][j] = if equal(prefix + i, prefix + j) {
                        1 + dp[i + 1][j + 1]
                    } else {
                        dp[i + 1][j].max(dp[i][j + 1])
                    };
                }
            }

            let (mut i, mut j) = (0usize, 0usize);
            while i < n && j < m {
                if equal(prefix + i, prefix + j) {
                    matches.push((prefix + i, prefix + j));
                    i += 1;
                    j += 1;
                } else if dp[i + 1][j] >= dp[i][j + 1] {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        } else {
            // Greedy monotonic fallback for very large files.
            let mut old_cursor = 0usize;
            for j in 0..new_mid.len() {
                if let Some(i) =
                    (old_cursor..old_mid.len()).find(|&old_idx| equal(prefix + old_idx, prefix + j))
                {
                    matches.push((prefix + i, prefix + j));
                    old_cursor = i + 1;
                }
            }
        }
    }

    for k in 0..suffix {
        matches.push((old_mid_end + k, new_mid_end + k));
    }

    matches
}

fn strip_whitespace(line: &str) -> String {
    line.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn render_blame_incremental(lines: &[BlameLine], rel_path: &str) -> String {
    let mut out = String::new();
    let mut index = 0;
    while index < lines.len() {
        let start = index;
        let commit = &lines[index].commit;
        while index < lines.len() && lines[index].commit == *commit {
            index += 1;
        }
        let group = &lines[start..index];
        let first = &group[0];
        out.push_str(&format!(
            "{} {} {} {}\n",
            first.commit,
            first.line_number,
            first.line_number,
            group.len()
        ));
        out.push_str(&format!("author {}\n", first.author));
        out.push_str(&format!("author-time {}\n", first.timestamp.unwrap_or(0)));
        out.push_str("author-tz +0000\n");
        out.push_str(&format!("filename {}\n", rel_path));
        out.push_str(&format!(
            "summary {}\n",
            first.message.lines().next().unwrap_or("")
        ));
        for line in group {
            out.push_str(&format!("\t{}\n", line.content));
        }
    }
    out
}

fn render_blame_text(lines: &[BlameLine], options: &BlameOptions) -> String {
    let mut out = String::new();
    let max_line_num_width = lines
        .last()
        .map(|l| l.line_number.to_string().len())
        .unwrap_or(1);

    if options.short {
        for line in lines {
            out.push_str(&format!(
                "{} {:>width$}) {}\n",
                line.short_commit,
                line.line_number,
                line.content,
                width = max_line_num_width
            ));
        }
        return out;
    }

    let author_width = lines
        .iter()
        .map(|l| truncate_chars(&l.author, 18).chars().count())
        .max()
        .unwrap_or(7)
        .max(7);

    for line in lines {
        let author = truncate_chars(&line.author, 18);
        if options.show_message {
            let msg = truncate_chars(line.message.lines().next().unwrap_or(""), 20);
            out.push_str(&format!(
                "{} ({:<aw$}  {}  {:<20}  {:>lw$}) {}\n",
                line.short_commit,
                author,
                line.date,
                msg,
                line.line_number,
                line.content,
                aw = author_width,
                lw = max_line_num_width
            ));
        } else {
            out.push_str(&format!(
                "{} ({:<aw$}  {}  {:>lw$}) {}\n",
                line.short_commit,
                author,
                line.date,
                line.line_number,
                line.content,
                aw = author_width,
                lw = max_line_num_width
            ));
        }
    }

    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars <= 1 {
        return text.chars().take(max_chars).collect();
    }
    let mut s: String = text.chars().take(max_chars - 1).collect();
    s.push('…');
    s
}

fn parse_line_range(spec: Option<&str>, total_lines: usize) -> Result<(usize, usize)> {
    let Some(raw) = spec else {
        return if total_lines == 0 {
            Ok((1, 0))
        } else {
            Ok((1, total_lines))
        };
    };

    if total_lines == 0 {
        bail!("Cannot select line range '{}': file is empty", raw);
    }

    let (start_str, end_str) = raw.split_once(',').with_context(|| {
        format!(
            "Invalid line range '{}': expected <start>,<end> or <start>,+<count>",
            raw
        )
    })?;

    let start: usize = start_str
        .trim()
        .parse()
        .with_context(|| format!("Invalid start line in '{}'", raw))?;
    if start == 0 || start > total_lines {
        bail!(
            "Start line {} out of bounds (file has {} line(s))",
            start,
            total_lines
        );
    }

    let end_trimmed = end_str.trim();
    let end = if let Some(count_str) = end_trimmed.strip_prefix('+') {
        let count: usize = count_str
            .parse()
            .with_context(|| format!("Invalid line count in '{}'", raw))?;
        if count == 0 {
            start
        } else {
            start.saturating_add(count - 1).min(total_lines)
        }
    } else {
        let parsed_end: usize = end_trimmed
            .parse()
            .with_context(|| format!("Invalid end line in '{}'", raw))?;
        if parsed_end < start || parsed_end > total_lines {
            bail!(
                "End line {} out of bounds for start {} (file has {} line(s))",
                parsed_end,
                start,
                total_lines
            );
        }
        parsed_end
    };

    Ok((start, end))
}

fn resolve_repo_rel_path(repo_root: &Path, base_dir: &Path, raw: &str) -> Result<String> {
    if raw.trim().is_empty() {
        bail!("File path cannot be empty");
    }

    let input = Path::new(raw);
    let abs = if input.is_absolute() {
        input.to_path_buf()
    } else {
        base_dir.join(input)
    };

    let normalized = lexical_normalize(&abs);
    let resolved = canonicalize_deepest_existing(&normalized)?;

    let relative = resolved
        .strip_prefix(repo_root)
        .with_context(|| format!("Path '{}' is outside the repository", raw))?;

    let rel_str = relative
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");

    if rel_str.is_empty() {
        bail!("Path '{}' refers to the repository root, not a file", raw);
    }
    if rel_str
        .split('/')
        .any(|part| part == ".rusty" || part == ".git")
    {
        bail!("Cannot blame internal repository path '{}'", rel_str);
    }

    Ok(rel_str)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut stack: Vec<Component> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(stack.last(), Some(Component::Normal(_))) {
                    stack.pop();
                } else if !matches!(
                    stack.last(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    stack.push(component);
                }
            }
            _ => stack.push(component),
        }
    }
    stack.iter().collect()
}

fn canonicalize_deepest_existing(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        return Ok(path.canonicalize()?);
    }

    let mut tail = Vec::new();
    let mut current = path;
    loop {
        if let Some(name) = current.file_name() {
            tail.push(name.to_os_string());
        }
        match current.parent() {
            Some(parent) if parent.exists() => {
                let mut resolved = parent.canonicalize()?;
                for part in tail.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Some(parent) => current = parent,
            None => return Ok(path.to_path_buf()),
        }
    }
}

fn validate_rev_expression(rev: &str) -> Result<()> {
    let trimmed = rev.trim();
    if trimmed.is_empty() {
        bail!("Revision expression cannot be empty");
    }
    let base_end = trimmed.find(['^', '~']).unwrap_or(trimmed.len());
    let base = trimmed[..base_end].trim();
    validate_ref_path(base).with_context(|| format!("Unsafe revision '{}'", rev))?;
    Ok(())
}

fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn format_owner_date(repo_path: &Path, owner: &BlameOwner) -> String {
    if let Some(ts) = owner.timestamp {
        return format_utc_timestamp(ts);
    }
    if owner.is_uncommitted {
        return format_utc_timestamp(current_unix_secs());
    }

    let commit_path = repo_path
        .join("objects")
        .join("commits")
        .join(&owner.commit_hash);
    if let Ok(meta) = fs::metadata(commit_path)
        && let Ok(modified) = meta.modified()
        && let Ok(dur) = modified.duration_since(UNIX_EPOCH)
    {
        return format!("~{}", format_utc_timestamp(dur.as_secs()));
    }

    "unknown".to_string()
}

/// Format Unix epoch seconds (UTC) as `YYYY-MM-DD HH:MM:SS UTC`.
pub fn format_utc_timestamp(ts: u64) -> String {
    let secs_of_day = ts % 86_400;
    let days = (ts / 86_400) as i64;

    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        year, month, day, hour, minute, second
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Index;
    use crate::objects::hash_objects;
    use sha2::{Digest, Sha256};
    use tempfile::TempDir;

    fn setup_repo() -> (TempDir, PathBuf, PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let repo_path = root.join(".rusty");
        fs::create_dir_all(repo_path.join("objects/blobs")).unwrap();
        fs::create_dir_all(repo_path.join("objects/trees")).unwrap();
        fs::create_dir_all(repo_path.join("objects/commits")).unwrap();
        fs::create_dir_all(repo_path.join("refs/heads")).unwrap();
        fs::create_dir_all(repo_path.join("refs/remotes/origin")).unwrap();
        fs::write(repo_path.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(repo_path.join("index"), "").unwrap();
        fs::write(repo_path.join("config"), r#"{"remotes":{}}"#).unwrap();
        (dir, root, repo_path)
    }

    fn write_raw_commit(
        repo_path: &Path,
        root: &Path,
        files: &[(&str, &[u8])],
        parents: Vec<String>,
        message: &str,
        author: Option<&str>,
        timestamp: Option<u64>,
    ) -> String {
        let mut index = Index::new();
        for (rel, content) in files {
            let full = root.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&full, content).unwrap();
            let hash = hash_objects(&full, repo_path).unwrap();
            index.add((*rel).to_string(), hash);
        }
        index.save(repo_path).unwrap();
        let tree = crate::tree::write_tree(repo_path).unwrap();

        let mut obj = serde_json::Map::new();
        obj.insert("tree".to_string(), serde_json::json!(tree));
        obj.insert("message".to_string(), serde_json::json!(message));
        obj.insert("parents".to_string(), serde_json::json!(parents));
        if let Some(a) = author {
            obj.insert("author".to_string(), serde_json::json!(a));
        }
        if let Some(t) = timestamp {
            obj.insert("timestamp".to_string(), serde_json::json!(t));
        }
        let data = serde_json::to_vec(&obj).unwrap();
        let mut hasher = Sha256::new();
        hasher.update(&data);
        let hash = hex::encode(hasher.finalize());
        fs::write(repo_path.join("objects/commits").join(&hash), data).unwrap();
        fs::write(repo_path.join("refs/heads/main"), &hash).unwrap();
        hash
    }

    fn default_opts(file: &str) -> BlameOptions {
        BlameOptions {
            file: Some(file.to_string()),
            rev: "HEAD".to_string(),
            lines: None,
            first_parent: false,
            short: false,
            show_message: false,
            working_tree: false,
            ignore_whitespace: false,
            find_copies: false,
            incremental: false,
            json: false,
        }
    }

    #[test]
    fn collect_file_commit_changes_summarizes_added_and_deleted_lines() {
        let (_dir, root, repo_path) = setup_repo();
        let c1 = write_raw_commit(
            &repo_path,
            &root,
            &[("app.rs", b"line1\nold\n")],
            vec![],
            "init",
            Some("alice"),
            Some(1_700_000_000),
        );
        let c2 = write_raw_commit(
            &repo_path,
            &root,
            &[("app.rs", b"line1\nnew\nextra\n")],
            vec![c1.clone()],
            "update app",
            Some("bob"),
            Some(1_700_000_500),
        );

        let lines = compute_blame(&repo_path, &root, "app.rs", &default_opts("app.rs")).unwrap();
        let summaries = collect_file_commit_changes(&repo_path, "app.rs", "HEAD", &lines).unwrap();
        assert_eq!(summaries.len(), 2);

        let s1 = summaries.iter().find(|s| s.commit_hash == c1).unwrap();
        assert_eq!(s1.author, "alice");
        assert_eq!(s1.added, 2);
        assert_eq!(s1.deleted, 0);

        let s2 = summaries.iter().find(|s| s.commit_hash == c2).unwrap();
        assert_eq!(s2.author, "bob");
        assert_eq!(s2.added, 2);
        assert_eq!(s2.deleted, 1);
        assert!(s2.diff_lines.contains(&"- old".to_string()));
        assert!(s2.diff_lines.contains(&"+ new".to_string()));
    }

    #[test]
    fn formats_utc_timestamps_accurately() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            format_utc_timestamp(1_700_000_000),
            "2023-11-14 22:13:20 UTC"
        );
        // 2024 leap day
        assert_eq!(
            format_utc_timestamp(1_709_164_800),
            "2024-02-29 00:00:00 UTC"
        );
    }

    #[test]
    fn blame_single_commit_attributes_all_lines_with_author_and_time() {
        let (_dir, root, repo_path) = setup_repo();
        let c1 = write_raw_commit(
            &repo_path,
            &root,
            &[("src/app.rs", b"fn a() {}\nfn b() {}\n")],
            vec![],
            "init",
            Some("alice"),
            Some(1_700_000_000),
        );

        let lines =
            compute_blame(&repo_path, &root, "src/app.rs", &default_opts("src/app.rs")).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].commit, c1);
        assert_eq!(lines[0].author, "alice");
        assert_eq!(lines[0].date, "2023-11-14 22:13:20 UTC");
        assert_eq!(lines[1].line_number, 2);
        assert_eq!(lines[1].content, "fn b() {}");
    }

    #[test]
    fn blame_multi_commit_tracks_insertions_edits_and_untouched_lines() {
        let (_dir, root, repo_path) = setup_repo();
        let c1 = write_raw_commit(
            &repo_path,
            &root,
            &[("main.rs", b"line1\nline2\nline3\n")],
            vec![],
            "initial",
            Some("alice"),
            Some(1_700_000_000),
        );
        let c2 = write_raw_commit(
            &repo_path,
            &root,
            &[("main.rs", b"line1\nline2-edited\ninserted\nline3\n")],
            vec![c1.clone()],
            "edit line2 and insert",
            Some("bob"),
            Some(1_700_100_000),
        );

        let lines = compute_blame(&repo_path, &root, "main.rs", &default_opts("main.rs")).unwrap();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].commit, c1);
        assert_eq!(lines[0].author, "alice");
        assert_eq!(lines[1].commit, c2);
        assert_eq!(lines[1].author, "bob");
        assert_eq!(lines[2].commit, c2);
        assert_eq!(lines[2].author, "bob");
        assert_eq!(lines[3].commit, c1);
        assert_eq!(lines[3].author, "alice");
    }

    #[test]
    fn blame_file_deleted_and_readded_stops_at_readdition() {
        let (_dir, root, repo_path) = setup_repo();
        let c1 = write_raw_commit(
            &repo_path,
            &root,
            &[("note.txt", b"hello\n")],
            vec![],
            "add",
            Some("alice"),
            Some(1_700_000_000),
        );
        let c2 = write_raw_commit(
            &repo_path,
            &root,
            &[("other.txt", b"keep\n")],
            vec![c1],
            "delete note",
            Some("bob"),
            Some(1_700_000_100),
        );
        let c3 = write_raw_commit(
            &repo_path,
            &root,
            &[("note.txt", b"hello\n"), ("other.txt", b"keep\n")],
            vec![c2],
            "re-add note",
            Some("carol"),
            Some(1_700_000_200),
        );

        let lines =
            compute_blame(&repo_path, &root, "note.txt", &default_opts("note.txt")).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].commit, c3);
        assert_eq!(lines[0].author, "carol");
    }

    #[test]
    fn blame_merge_commit_attributes_second_parent_lines() {
        let (_dir, root, repo_path) = setup_repo();
        let base = write_raw_commit(
            &repo_path,
            &root,
            &[("f.txt", b"base\n")],
            vec![],
            "base",
            Some("alice"),
            Some(1_700_000_000),
        );
        let ours = write_raw_commit(
            &repo_path,
            &root,
            &[("f.txt", b"ours\nbase\n")],
            vec![base.clone()],
            "ours commit",
            Some("bob"),
            Some(1_700_000_100),
        );
        let theirs = write_raw_commit(
            &repo_path,
            &root,
            &[("f.txt", b"base\ntheirs\n")],
            vec![base],
            "theirs commit",
            Some("carol"),
            Some(1_700_000_200),
        );
        let _merge = write_raw_commit(
            &repo_path,
            &root,
            &[("f.txt", b"ours\nbase\ntheirs\n")],
            vec![ours.clone(), theirs.clone()],
            "merge theirs",
            Some("dave"),
            Some(1_700_000_300),
        );

        let lines = compute_blame(&repo_path, &root, "f.txt", &default_opts("f.txt")).unwrap();
        assert_eq!(lines[0].commit, ours);
        assert_eq!(lines[1].author, "alice");
        assert_eq!(lines[2].commit, theirs);
        assert_eq!(lines[2].author, "carol");

        let mut fp_opts = default_opts("f.txt");
        fp_opts.first_parent = true;
        let fp_lines = compute_blame(&repo_path, &root, "f.txt", &fp_opts).unwrap();
        assert_eq!(fp_lines[2].author, "dave");
    }

    #[test]
    fn blame_line_range_supports_end_and_count_syntax() {
        let (_dir, root, repo_path) = setup_repo();
        write_raw_commit(
            &repo_path,
            &root,
            &[("a.txt", b"l1\nl2\nl3\nl4\n")],
            vec![],
            "init",
            Some("alice"),
            Some(1_700_000_000),
        );

        let mut opts = default_opts("a.txt");
        opts.lines = Some("2,3".to_string());
        let lines = compute_blame(&repo_path, &root, "a.txt", &opts).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].line_number, 2);
        assert_eq!(lines[1].line_number, 3);

        opts.lines = Some("2,+2".to_string());
        let count_lines = compute_blame(&repo_path, &root, "a.txt", &opts).unwrap();
        assert_eq!(count_lines.len(), 2);
        assert_eq!(count_lines[0].content, "l2");
        assert_eq!(count_lines[1].content, "l3");
    }

    #[test]
    fn blame_working_tree_marks_uncommitted_lines() {
        let (_dir, root, repo_path) = setup_repo();
        let c1 = write_raw_commit(
            &repo_path,
            &root,
            &[("w.txt", b"committed\n")],
            vec![],
            "init",
            Some("alice"),
            Some(1_700_000_000),
        );
        fs::write(root.join("w.txt"), b"committed\nlocal edit\n").unwrap();

        let mut opts = default_opts("w.txt");
        opts.working_tree = true;
        let lines = compute_blame(&repo_path, &root, "w.txt", &opts).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].commit, c1);
        assert_eq!(lines[0].author, "alice");
        assert_eq!(lines[1].short_commit, "00000000");
        assert_eq!(lines[1].author, "Not Committed Yet");
    }

    #[test]
    fn blame_legacy_commit_without_author_falls_back_gracefully() {
        let (_dir, root, repo_path) = setup_repo();
        write_raw_commit(
            &repo_path,
            &root,
            &[("old.txt", b"legacy\n")],
            vec![],
            "old",
            None,
            None,
        );

        let lines = compute_blame(&repo_path, &root, "old.txt", &default_opts("old.txt")).unwrap();
        assert_eq!(lines[0].author, "unknown");
        assert!(lines[0].timestamp.is_none());
        assert!(lines[0].date.starts_with('~') || lines[0].date == "unknown");
    }

    #[test]
    fn blame_rejects_binary_file_unsafe_paths_and_bad_ranges() {
        let (_dir, root, repo_path) = setup_repo();
        write_raw_commit(
            &repo_path,
            &root,
            &[("bin.dat", &[0, 1, 2, 3]), ("txt.rs", b"one\n")],
            vec![],
            "init",
            Some("alice"),
            Some(1_700_000_000),
        );

        assert!(compute_blame(&repo_path, &root, "bin.dat", &default_opts("bin.dat")).is_err());

        let mut bad_range = default_opts("txt.rs");
        bad_range.lines = Some("2,5".to_string());
        assert!(compute_blame(&repo_path, &root, "txt.rs", &bad_range).is_err());

        assert!(resolve_repo_rel_path(&root, &root, "missing/../../outside.txt").is_err());
        assert!(resolve_repo_rel_path(&root, &root, ".rusty/HEAD").is_err());
    }

    #[test]
    fn blame_handles_utf8_authors_and_messages_without_panic() {
        let (_dir, root, repo_path) = setup_repo();
        write_raw_commit(
            &repo_path,
            &root,
            &[("u.txt", b"hello\n")],
            vec![],
            "🚀🎉🔥✨ very long utf8 message exceeding twenty chars",
            Some("José Álvarez-González-Extra-Long"),
            Some(1_700_000_000),
        );

        let mut opts = default_opts("u.txt");
        opts.show_message = true;
        let lines = compute_blame(&repo_path, &root, "u.txt", &opts).unwrap();
        let rendered = render_blame_text(&lines, &opts);
        assert!(rendered.contains("José"));
    }
}
