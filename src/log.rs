use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;

use crate::cli::LogArgs;
use crate::commit::{Commit, CommitMetadata, get_commit, get_commit_details};
use crate::repository::{get_head_commit, resolve};
use crate::tree::load_tree_entries;

const DEFAULT_MAX_LOG_COMMITS: usize = 5;
const MAX_DIFF_LINES_PER_FILE: usize = 40;
const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const RESET: &str = "\x1b[0m";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub hash: String,
    pub commit: Commit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub kind: FileChangeKind,
    pub old_hash: Option<String>,
    pub new_hash: Option<String>,
}

pub fn show_log(repo_path: &Path, args: LogArgs) -> Result<()> {
    if args != LogArgs::default() {
        return show_history(repo_path, &args);
    }
    let start_hash = match get_head_commit(repo_path)? {
        Some(hash) => hash,
        None => {
            println!("No commits yet");
            return Ok(());
        }
    };

    // ------------------------------------------------------------
    // 1. Show top 5 commits from HEAD
    // ------------------------------------------------------------
    let (top_entries, has_more) =
        collect_matching_commits(repo_path, &start_hash, None, Some(DEFAULT_MAX_LOG_COMMITS))?;

    if top_entries.is_empty() {
        println!("No commits yet");
        return Ok(());
    }

    print_entries(repo_path, &top_entries);

    if has_more {
        println!("... (showing top {} commits)", DEFAULT_MAX_LOG_COMMITS);
    }

    // Redirected logs must finish without waiting for a terminal search.
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(());
    }

    // ------------------------------------------------------------
    // 2. Interactive search by commit name ('e' to exit)
    // ------------------------------------------------------------
    let stdin = io::stdin();
    let mut reader = stdin.lock();

    'search_loop: loop {
        print!("\nSearch commit by name (or press 'e' to exit): ");
        io::stdout().flush()?;

        let mut input = String::new();
        let bytes_read = reader.read_line(&mut input)?;
        if bytes_read == 0 {
            break;
        }

        let query = input.trim();
        if query.eq_ignore_ascii_case("e") {
            break;
        }

        if query.is_empty() {
            println!("Please enter a commit name to search, or 'e' to exit.");
            continue;
        }

        let (matches, _) = collect_matching_commits(repo_path, &start_hash, Some(query), None)?;
        if matches.is_empty() {
            println!("No commits found matching \"{}\"", query);
        } else {
            println!();
            for entry in &matches {
                print_entry(repo_path, entry);

                print!("       See changes? (y = yes, n = skip, e = exit): ");
                io::stdout().flush()?;

                let mut choice = String::new();
                let choice_bytes = reader.read_line(&mut choice)?;
                if choice_bytes == 0 {
                    break 'search_loop;
                }

                let choice = choice.trim();
                if choice.eq_ignore_ascii_case("e") {
                    break 'search_loop;
                } else if choice.eq_ignore_ascii_case("y") || choice.eq_ignore_ascii_case("yes") {
                    print_commit_changes(repo_path, entry)?;
                }
                println!();
            }
        }
    }

    Ok(())
}

#[derive(Debug, Serialize)]
struct LogJsonEntry {
    hash: String,
    short_hash: String,
    tree: String,
    parents: Vec<String>,
    author: Option<String>,
    timestamp: Option<u64>,
    subject: String,
    message: String,
}

fn parse_date_filter(value: &str, now: u64) -> Result<u64> {
    let input = value.trim();
    if input.is_empty() {
        bail!("Date filter cannot be empty");
    }
    if input.eq_ignore_ascii_case("now") {
        return Ok(now);
    }
    if input.eq_ignore_ascii_case("yesterday") {
        return Ok(now.saturating_sub(86_400));
    }
    if let Ok(epoch) = input.parse::<u64>() {
        return Ok(epoch);
    }

    // Relative forms such as "2 days ago", "3.hours.ago" or "1 week ago".
    let lower = input.to_ascii_lowercase();
    if let Some(relative) = lower.strip_suffix("ago") {
        let relative = relative.trim().replace('.', " ");
        let mut parts = relative.split_whitespace();
        if let (Some(count), Some(unit), None) = (parts.next(), parts.next(), parts.next())
            && let Ok(count) = count.parse::<u64>()
        {
            let unit_seconds = match unit.trim_end_matches('s') {
                "second" | "sec" => 1,
                "minute" | "min" => 60,
                "hour" | "hr" => 3_600,
                "day" => 86_400,
                "week" => 604_800,
                "month" => 2_592_000,
                "year" => 31_536_000,
                _ => bail!("Unknown date unit '{unit}'"),
            };
            let seconds = count
                .checked_mul(unit_seconds)
                .context("Date filter overflow")?;
            return Ok(now.saturating_sub(seconds));
        }
        bail!("Invalid relative date '{value}'; expected e.g. '2 days ago'");
    }

    // Fixed date/time forms in UTC:
    //   YYYY-MM-DD
    //   YYYY-MM-DDTHH:MM:SSZ / YYYY-MM-DD HH:MM:SS
    //   optional fractional seconds and numeric timezone offset
    let (date, rest) = if input.len() == 10 {
        (input, "00:00:00")
    } else if let Some((date, time)) = input.split_once('T').or_else(|| input.split_once(' ')) {
        (date, time)
    } else {
        bail!("Invalid date '{value}'; expected YYYY-MM-DD, RFC3339, Unix seconds or 'N days ago'");
    };
    let date_parts: Vec<&str> = date.split('-').collect();
    if date_parts.len() != 3
        || date_parts[0].len() != 4
        || date_parts[1].len() != 2
        || date_parts[2].len() != 2
    {
        bail!("Invalid date '{value}'; expected YYYY-MM-DD");
    }
    let year: i64 = date_parts[0].parse().context("Invalid year")?;
    let month: u32 = date_parts[1].parse().context("Invalid month")?;
    let day: u32 = date_parts[2].parse().context("Invalid day")?;
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        bail!("Invalid calendar date '{value}'");
    }

    let (time_part, offset_seconds) = if let Some(time) =
        rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z'))
    {
        (time, 0i64)
    } else if let Some((time, sign_pos)) = rest.rfind(['+', '-']).map(|pos| (&rest[..pos], pos)) {
        let (sign, offset) = rest.split_at(sign_pos);
        let sign = if sign == "-" { -1i64 } else { 1i64 };
        let (oh, om) = offset[1..]
            .split_once(':')
            .context("Invalid timezone offset")?;
        if oh.len() != 2 || om.len() != 2 {
            bail!("Invalid timezone offset in '{value}'");
        }
        let offset = sign
            * (i64::from(oh.parse::<u32>().context("Invalid timezone offset")?) * 3_600
                + i64::from(om.parse::<u32>().context("Invalid timezone offset")?) * 60);
        (time, offset)
    } else {
        (rest, 0)
    };
    let time_part = time_part.split('.').next().unwrap_or(time_part);
    let time_parts: Vec<&str> = time_part.split(':').collect();
    if time_parts.len() != 3 || time_parts.iter().any(|part| part.len() != 2) {
        bail!("Invalid time in '{value}'; expected HH:MM:SS");
    }
    let hour: u32 = time_parts[0].parse().context("Invalid hour")?;
    let minute: u32 = time_parts[1].parse().context("Invalid minute")?;
    let second: u32 = time_parts[2].parse().context("Invalid second")?;
    if hour > 23 || minute > 59 || second > 59 {
        bail!("Invalid time in '{value}'");
    }
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)
        .and_then(|s| {
            s.checked_add(i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second))
        })
        .and_then(|s| s.checked_sub(offset_seconds))
        .context("Date filter out of range")?;
    u64::try_from(seconds).context("Date filter is before the Unix epoch")
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = i64::from(month);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn show_history(p: &Path, args: &LogArgs) -> Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let since = args
        .since
        .as_deref()
        .map(|value| parse_date_filter(value, now))
        .transpose()?;
    let until = args
        .until
        .as_deref()
        .map(|value| parse_date_filter(value, now))
        .transpose()?;
    if let (Some(since), Some(until)) = (since, until)
        && since > until
    {
        bail!("--since must not be later than --until");
    }
    let mut excluded = HashSet::new();
    let mut tips = VecDeque::new();
    if let Some(rev) = &args.revision {
        let tip = if let Some((left, right)) = rev.split_once("..") {
            anyhow::ensure!(
                rev != ".." && !rev.contains("...") && !right.contains(".."),
                "Expected a two-dot range A..B"
            );
            let base = resolve(p, if left.is_empty() { "HEAD" } else { left })?;
            let tip = resolve(p, if right.is_empty() { "HEAD" } else { right })?;
            excluded = crate::merge::collect_ancestors(p, &base)?;
            tip
        } else {
            resolve(p, rev)?
        };
        tips.push_back(tip);
    } else {
        tips.extend(get_head_commit(p)?);
        if args.all {
            tips.extend(crate::state::roots::history_tips(
                &crate::state::Repository::from_path(p)?,
            )?);
        }
    }
    let author = args.author.as_ref().map(|s| s.to_lowercase());
    let grep = args.grep.as_ref().map(|s| s.to_lowercase());
    let repo = crate::state::Repository::from_path(p)?;
    let paths = args
        .paths
        .iter()
        .map(|raw| {
            anyhow::ensure!(!raw.is_empty(), "Empty pathspec");
            crate::repository::relative_path(&repo, raw)
        })
        .collect::<Result<Vec<_>>>()?;
    let (entries, _) = walk(p, tips, excluded, args.max_count, |commit, meta| {
        if author.as_ref().is_some_and(|needle| {
            !meta
                .author
                .as_ref()
                .is_some_and(|s| s.to_lowercase().contains(needle))
        }) || grep
            .as_ref()
            .is_some_and(|needle| !commit.message.to_lowercase().contains(needle))
        {
            return Ok(false);
        }
        if since.is_some() || until.is_some() {
            let Some(timestamp) = meta.timestamp else {
                return Ok(false);
            };
            if since.is_some_and(|bound| timestamp < bound)
                || until.is_some_and(|bound| timestamp > bound)
            {
                return Ok(false);
            }
        }
        Ok(paths.is_empty()
            || get_commit_changes(p, commit)?.iter().any(|change| {
                paths
                    .iter()
                    .any(|path| Path::new(&change.path).starts_with(path))
            }))
    })?;
    if args.json {
        // Re-walk so JSON entries keep author metadata without changing the
        // public LogEntry shape used by the interactive preview.
        let json_entries = collect_json_entries(p, &entries)?;
        println!("{}", serde_json::to_string_pretty(&json_entries)?);
        return Ok(());
    }
    for entry in &entries {
        if args.graph {
            let id = if args.oneline {
                &entry.hash[..12]
            } else {
                &entry.hash
            };
            print!("* {id}");
            if !entry.commit.parents.is_empty() {
                let parents = entry
                    .commit
                    .parents
                    .iter()
                    .map(|id| &id[..12])
                    .collect::<Vec<_>>();
                print!(" -> {}", parents.join(", "));
            }
        } else if args.oneline {
            print!("{}", &entry.hash[..12]);
        } else {
            print_entry(p, entry);
            println!();
            continue;
        }
        if args.oneline {
            println!(
                "  {}",
                entry.commit.message.lines().next().unwrap_or_default()
            );
        } else {
            println!();
            print_details(p, entry);
            println!();
        }
    }
    Ok(())
}

fn collect_json_entries(p: &Path, entries: &[LogEntry]) -> Result<Vec<LogJsonEntry>> {
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let (_, meta) = get_commit_details(p, &entry.hash)?;
        out.push(LogJsonEntry {
            hash: entry.hash.clone(),
            short_hash: entry.hash[..entry.hash.len().min(12)].to_string(),
            tree: entry.commit.tree.clone(),
            parents: entry.commit.parents.clone(),
            author: meta.author,
            timestamp: meta.timestamp,
            subject: entry
                .commit
                .message
                .lines()
                .next()
                .unwrap_or_default()
                .to_string(),
            message: entry.commit.message.clone(),
        });
    }
    Ok(out)
}

fn print_entry(repo_path: &Path, entry: &LogEntry) {
    println!("commit {}", entry.hash);
    print_details(repo_path, entry);
}

fn print_details(repo_path: &Path, entry: &LogEntry) {
    println!("       {}", entry.commit.message);

    if entry.commit.parents.len() > 1 {
        println!("       merge parents: {}", entry.commit.parents.join(", "));
    }

    if let Ok((added, deleted)) = get_commit_line_stats(repo_path, &entry.commit) {
        println!(
            "       {}+{} lines changed/added{}, {}-{} lines deleted{}",
            GREEN, added, RESET, RED, deleted, RESET
        );
    }
}

fn print_entries(repo_path: &Path, entries: &[LogEntry]) {
    for entry in entries {
        print_entry(repo_path, entry);
        println!();
    }
}

/// Computes the file-level changes introduced by `commit` compared to its first parent
/// (or an empty tree if it is the initial commit).
pub fn get_commit_changes(repo_path: &Path, commit: &Commit) -> Result<Vec<FileChange>> {
    let current_files = load_tree_entries(repo_path, &commit.tree)?;

    let parent_files = match commit.parents.first() {
        Some(parent_hash) => {
            let parent_commit = get_commit(repo_path, parent_hash)?;
            load_tree_entries(repo_path, &parent_commit.tree)?
        }
        None => BTreeMap::new(),
    };

    let mut changes = Vec::new();

    for (path, new) in &current_files {
        match parent_files.get(path) {
            None => changes.push(FileChange {
                path: path.clone(),
                kind: FileChangeKind::Added,
                old_hash: None,
                new_hash: Some(new.blob_hash.clone()),
            }),
            Some(old) if old != new => changes.push(FileChange {
                path: path.clone(),
                kind: FileChangeKind::Modified,
                old_hash: Some(old.blob_hash.clone()),
                new_hash: Some(new.blob_hash.clone()),
            }),
            _ => {}
        }
    }

    for (path, old) in &parent_files {
        if !current_files.contains_key(path) {
            changes.push(FileChange {
                path: path.clone(),
                kind: FileChangeKind::Deleted,
                old_hash: Some(old.blob_hash.clone()),
                new_hash: None,
            });
        }
    }

    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(changes)
}

/// Counts total added/changed lines and deleted lines across all text files in `commit`.
pub fn get_commit_line_stats(repo_path: &Path, commit: &Commit) -> Result<(usize, usize)> {
    let changes = get_commit_changes(repo_path, commit)?;
    let mut total_added = 0usize;
    let mut total_deleted = 0usize;

    for change in &changes {
        let old_text = match &change.old_hash {
            Some(h) => match read_blob_text(repo_path, h) {
                Some(t) => t,
                None => continue,
            },
            None => String::new(),
        };

        let new_text = match &change.new_hash {
            Some(h) => match read_blob_text(repo_path, h) {
                Some(t) => t,
                None => continue,
            },
            None => String::new(),
        };

        for line in compute_line_diff(&old_text, &new_text) {
            if line.starts_with("+ ") {
                total_added += 1;
            } else if line.starts_with("- ") {
                total_deleted += 1;
            }
        }
    }

    Ok((total_added, total_deleted))
}

fn print_commit_changes(repo_path: &Path, entry: &LogEntry) -> Result<()> {
    let changes = match get_commit_changes(repo_path, &entry.commit) {
        Ok(c) => c,
        Err(err) => {
            println!("       (could not load commit changes: {})", err);
            return Ok(());
        }
    };

    if changes.is_empty() {
        println!("       (no file changes)");
        return Ok(());
    }

    println!("       Changes:");
    for change in &changes {
        let label = match change.kind {
            FileChangeKind::Added => "A",
            FileChangeKind::Modified => "M",
            FileChangeKind::Deleted => "D",
        };
        println!("         {}  {}", label, change.path);
        print_blob_diff(repo_path, change);
    }

    Ok(())
}

fn read_blob_text(repo_path: &Path, hash: &str) -> Option<String> {
    let bytes = crate::state::worktree::read_blob(repo_path, hash).ok()?;
    String::from_utf8(bytes).ok()
}

fn print_blob_diff(repo_path: &Path, change: &FileChange) {
    let old_text = match &change.old_hash {
        Some(h) => match read_blob_text(repo_path, h) {
            Some(t) => t,
            None => {
                println!("            (binary or missing previous blob)");
                return;
            }
        },
        None => String::new(),
    };

    let new_text = match &change.new_hash {
        Some(h) => match read_blob_text(repo_path, h) {
            Some(t) => t,
            None => {
                println!("            (binary or missing new blob)");
                return;
            }
        },
        None => String::new(),
    };

    let diff_lines = compute_line_diff(&old_text, &new_text);
    if diff_lines.is_empty() {
        return;
    }

    for line in diff_lines.iter().take(MAX_DIFF_LINES_PER_FILE) {
        if line.starts_with("+ ") {
            println!("            {}{}{}", GREEN, line, RESET);
        } else if line.starts_with("- ") {
            println!("            {}{}{}", RED, line, RESET);
        } else {
            println!("            {}", line);
        }
    }
    if diff_lines.len() > MAX_DIFF_LINES_PER_FILE {
        println!(
            "            ... ({} more diff lines)",
            diff_lines.len() - MAX_DIFF_LINES_PER_FILE
        );
    }
}

fn compute_line_diff(old_text: &str, new_text: &str) -> Vec<String> {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    // Guard against quadratic memory/time on very large files.
    if old_lines.len().saturating_mul(new_lines.len()) > 250_000 {
        return vec![format!(
            "(diff too large: {} old lines -> {} new lines)",
            old_lines.len(),
            new_lines.len()
        )];
    }

    let n = old_lines.len();
    let m = new_lines.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];

    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old_lines[i] == new_lines[j] {
                1 + dp[i + 1][j + 1]
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if old_lines[i] == new_lines[j] {
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(format!("- {}", old_lines[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", new_lines[j]));
            j += 1;
        }
    }
    while i < n {
        out.push(format!("- {}", old_lines[i]));
        i += 1;
    }
    while j < m {
        out.push(format!("+ {}", new_lines[j]));
        j += 1;
    }

    out
}

/// Traverses the commit DAG starting from `start_hash` (BFS) and returns
/// commits whose message matches `query` (case-insensitive substring),
/// up to `limit` results.
pub fn collect_matching_commits(
    repo_path: &Path,
    start_hash: &str,
    query: Option<&str>,
    limit: Option<usize>,
) -> Result<(Vec<LogEntry>, bool)> {
    let needle = query
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_lowercase);

    walk(
        repo_path,
        VecDeque::from([start_hash.to_string()]),
        HashSet::new(),
        limit,
        |commit, _| {
            Ok(needle
                .as_ref()
                .is_none_or(|q| commit.message.to_lowercase().contains(q)))
        },
    )
}

fn walk(
    repo_path: &Path,
    mut queue: VecDeque<String>,
    mut visited: HashSet<String>,
    limit: Option<usize>,
    matches: impl Fn(&Commit, &CommitMetadata) -> Result<bool>,
) -> Result<(Vec<LogEntry>, bool)> {
    let mut results = Vec::new();

    while let Some(current_hash) = queue.pop_front() {
        // Prevent visiting the same commit multiple times.
        if !visited.insert(current_hash.clone()) {
            continue;
        }
        if limit == Some(results.len()) {
            return Ok((results, true));
        }
        let (commit, meta) = get_commit_details(repo_path, &current_hash)?;
        queue.extend(
            commit
                .parents
                .iter()
                .filter(|id| !visited.contains(*id))
                .cloned(),
        );
        if matches(&commit, &meta)? {
            results.push(LogEntry {
                hash: current_hash,
                commit,
            });
        }
    }

    Ok((results, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn store(repo: &Path, kind: &str, value: &impl serde::Serialize) -> String {
        crate::objects::publish(repo, kind, &serde_json::to_vec(value).unwrap()).unwrap()
    }

    fn history(repo: &Path, messages: &[&str]) -> Vec<String> {
        let mut ids = Vec::new();
        for message in messages {
            let commit = Commit {
                tree: "a".repeat(64),
                message: message.to_string(),
                parents: ids.last().cloned().into_iter().collect(),
            };
            ids.push(store(repo, "commits", &commit));
        }
        ids
    }

    #[test]
    fn top_five_limit_returns_has_more() {
        let tmp = TempDir::new().unwrap();
        let repo_path = tmp.path();

        let ids = history(
            repo_path,
            &["first", "second", "third", "fourth", "fifth", "sixth"],
        );

        let (entries, has_more) =
            collect_matching_commits(repo_path, &ids[5], None, Some(DEFAULT_MAX_LOG_COMMITS))
                .unwrap();

        assert!(has_more);
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].hash, ids[5]);
        assert_eq!(entries[4].hash, ids[1]);
    }

    #[test]
    fn search_commits_by_name_case_insensitive() {
        let tmp = TempDir::new().unwrap();
        let repo_path = tmp.path();

        let ids = history(
            repo_path,
            &[
                "Initial commit",
                "Add Login Flow",
                "Fix typo in README",
                "Refactor login validation",
                "Bump version",
                "Update docs",
            ],
        );

        let (entries, has_more) =
            collect_matching_commits(repo_path, &ids[5], Some("login"), None).unwrap();

        assert!(!has_more);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].hash, ids[3]);
        assert_eq!(entries[1].hash, ids[1]);
    }

    #[test]
    fn search_commits_no_match_returns_empty() {
        let tmp = TempDir::new().unwrap();
        let repo_path = tmp.path();

        let ids = history(repo_path, &["Initial commit"]);

        let (entries, has_more) =
            collect_matching_commits(repo_path, &ids[0], Some("nonexistent"), None).unwrap();

        assert!(!has_more);
        assert!(entries.is_empty());
    }

    #[test]
    fn commit_changes_detects_added_modified_deleted() {
        use crate::tree::{Tree, TreeEntry};

        let tmp = TempDir::new().unwrap();
        let repo_path = tmp.path();
        fs::create_dir_all(repo_path.join("objects").join("trees")).unwrap();
        fs::create_dir_all(repo_path.join("objects").join("commits")).unwrap();

        let tree1 = Tree {
            entries: vec![
                TreeEntry {
                    executable: false,
                    name: "keep.txt".to_string(),
                    object_hash: "a".repeat(64),
                    object_type: "blob".to_string(),
                },
                TreeEntry {
                    executable: false,
                    name: "modify.txt".to_string(),
                    object_hash: "b".repeat(64),
                    object_type: "blob".to_string(),
                },
                TreeEntry {
                    executable: false,
                    name: "delete.txt".to_string(),
                    object_hash: "c".repeat(64),
                    object_type: "blob".to_string(),
                },
            ],
        };
        let tree2 = Tree {
            entries: vec![
                TreeEntry {
                    executable: false,
                    name: "keep.txt".to_string(),
                    object_hash: "a".repeat(64),
                    object_type: "blob".to_string(),
                },
                TreeEntry {
                    executable: false,
                    name: "modify.txt".to_string(),
                    object_hash: "d".repeat(64),
                    object_type: "blob".to_string(),
                },
                TreeEntry {
                    executable: false,
                    name: "add.txt".to_string(),
                    object_hash: "e".repeat(64),
                    object_type: "blob".to_string(),
                },
            ],
        };

        let c1 = Commit {
            tree: store(repo_path, "trees", &tree1),
            message: "first".to_string(),
            parents: vec![],
        };
        let c2 = Commit {
            tree: store(repo_path, "trees", &tree2),
            message: "second".to_string(),
            parents: vec![store(repo_path, "commits", &c1)],
        };

        let changes = get_commit_changes(repo_path, &c2).unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].path, "add.txt");
        assert_eq!(changes[0].kind, FileChangeKind::Added);
        assert_eq!(changes[1].path, "delete.txt");
        assert_eq!(changes[1].kind, FileChangeKind::Deleted);
        assert_eq!(changes[2].path, "modify.txt");
        assert_eq!(changes[2].kind, FileChangeKind::Modified);
    }

    #[test]
    fn line_diff_shows_removed_and_added_lines() {
        let diff = compute_line_diff("line1\nold\nline3\n", "line1\nnew\nline3\n");
        assert_eq!(diff, vec!["- old", "+ new"]);
    }

    #[test]
    fn commit_line_stats_counts_added_and_deleted_lines() {
        use crate::tree::{Tree, TreeEntry};

        let tmp = TempDir::new().unwrap();
        let repo_path = tmp.path();
        fs::create_dir_all(repo_path.join("objects").join("trees")).unwrap();
        fs::create_dir_all(repo_path.join("objects").join("commits")).unwrap();
        fs::create_dir_all(repo_path.join("objects").join("blobs")).unwrap();

        let b1 = crate::objects::publish(repo_path, "blobs", b"line1\nold1\nold2\n").unwrap();
        let b2 = crate::objects::publish(repo_path, "blobs", b"line1\nnew1\n").unwrap();

        let tree1 = Tree {
            entries: vec![TreeEntry {
                executable: false,
                name: "file.txt".to_string(),
                object_hash: b1,
                object_type: "blob".to_string(),
            }],
        };
        let tree2 = Tree {
            entries: vec![TreeEntry {
                executable: false,
                name: "file.txt".to_string(),
                object_hash: b2,
                object_type: "blob".to_string(),
            }],
        };

        let c1 = Commit {
            tree: store(repo_path, "trees", &tree1),
            message: "first".to_string(),
            parents: vec![],
        };
        let c2 = Commit {
            tree: store(repo_path, "trees", &tree2),
            message: "second".to_string(),
            parents: vec![store(repo_path, "commits", &c1)],
        };

        let (added, deleted) = get_commit_line_stats(repo_path, &c2).unwrap();
        assert_eq!(added, 1);
        assert_eq!(deleted, 2);
    }
}
