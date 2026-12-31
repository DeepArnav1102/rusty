use crate::commit::get_commit;
use crate::ignore::{IgnoreConfig, IgnoreEngine};
use crate::index::Index;
use crate::merge::MergeState;
use crate::repository::get_head_commit;
use crate::tree::load_tree_entries;
use anyhow::{Context, Result};
use crossterm::style::Stylize;
use std::collections::BTreeMap;
use std::fs;
use std::io::IsTerminal;
use std::path::Path;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct StatusReport {
    pub staged_new: Vec<String>,
    pub staged_modified: Vec<String>,
    pub staged_deleted: Vec<String>,
    pub unstaged_modified: Vec<String>,
    pub unstaged_deleted: Vec<String>,
    pub untracked: Vec<String>,
    pub tracked_ignored: Vec<String>,
    pub ignored: Vec<String>,
}

fn short_report(report: &StatusReport, merge: Option<&MergeState>) {
    let mut codes = BTreeMap::new();
    for (paths, column, code) in [
        (&report.staged_new, 0, 'A'),
        (&report.staged_modified, 0, 'M'),
        (&report.staged_deleted, 0, 'D'),
        (&report.unstaged_modified, 1, 'M'),
        (&report.unstaged_deleted, 1, 'D'),
    ] {
        for path in paths {
            codes.entry(path).or_insert([' '; 2])[column] = code;
        }
    }
    if let Some(state) = merge {
        for c in &state.conflicts {
            codes.insert(&c.path, ['U', 'U']);
        }
    }
    for (path, [a, b]) in codes {
        println!("{a}{b} {path}");
    }
    for path in &report.untracked {
        println!("?? {path}");
    }
    for path in &report.ignored {
        println!("!! {path}");
    }
    for path in &report.tracked_ignored {
        println!("I  {path}");
    }
}

pub fn check_status(
    repo_path: &Path,
    include_ignored: bool,
    short: bool,
    branch: bool,
    json: bool,
) -> Result<()> {
    let mut report = collect_status(repo_path, include_ignored)?;

    // ── Merge state banner ─────────────────────────────────────────────
    let merge = MergeState::load(repo_path)?;
    let rebase = crate::rebase::RebaseState::load(repo_path)?;
    let bisect = crate::path_check::safe_join(repo_path, "BISECT_STATE")?;
    let action = if let Some(pending) = crate::cherry_pick::Pending::load(repo_path)? {
        Some(pending.action())
    } else if rebase.is_some() {
        Some("rebase")
    } else if bisect.try_exists()? {
        Some("bisect")
    } else {
        None
    };
    let mut operation = action.or(merge.as_ref().map(|_| "merge")).map(|kind| {
        serde_json::json!({
            "kind":kind,
            "conflicts":merge.as_ref().map(|s|&s.conflicts),
            "target":merge.as_ref().map(|s|&s.merge_head)
        })
    });
    let mut progress = String::new();
    if let Some(op) = &mut operation {
        if let Some(s) = rebase {
            let done = s.replayed_commits.saturating_add(s.skipped_commits);
            let total = done
                .saturating_add(s.remaining.len())
                .saturating_add(usize::from(s.current_commit.is_some()));
            op["completed"] = done.into();
            op["total"] = total.into();
            progress = format!("rebase in progress: {done}/{total} completed");
            if let Some(state) = &merge {
                progress.push_str(&format!(" (replaying {})", short_hash(&state.merge_head)));
            }
        } else if action == Some("bisect") {
            let s: crate::bisect::BisectState = serde_json::from_slice(&fs::read(bisect)?)?;
            progress = match s.candidates.as_slice() {
                [] => format!(
                    "bisect in progress: testing {}\nRun `rusty bisect good`, `rusty bisect bad` or `rusty bisect skip` after testing.\nUse `rusty bisect reset` to stop.",
                    s.testing
                ),
                [id] => format!("bisect finished: first bad commit {id}; run `rusty bisect reset`"),
                ids => format!(
                    "bisect inconclusive: {} possible first bad commits; see `rusty bisect log` or run `rusty bisect reset`",
                    ids.len()
                ),
            };
            op["finished"] = (!s.candidates.is_empty()).into();
            op["candidates"] = s.candidates.into();
            op["testing"] = s.testing.into();
            op["bad"] = s.bad.into();
            op["good"] = s.good.into();
        }
    }
    if branch || json {
        let symbolic = crate::state::Repository::from_path(repo_path)?.current_symbolic_ref()?;
        let name = symbolic
            .as_deref()
            .and_then(|s| s.strip_prefix("refs/heads/"));
        let head = get_head_commit(repo_path)?;
        let mut upstream = None;
        let (mut ahead, mut behind) = (0, 0);
        if let (Some(branch), Some(head)) = (symbolic.as_deref(), &head)
            && let Some(target) =
                crate::branch::Navigation::load(repo_path)?.upstream(repo_path, branch)?
        {
            let path = crate::path_check::safe_join(repo_path, &target)?;
            upstream = Some(crate::branch::short_upstream(&target).to_string());
            if path.is_file() {
                let local = crate::merge::collect_ancestors(repo_path, head)?;
                let remote =
                    crate::merge::collect_ancestors(repo_path, fs::read_to_string(path)?.trim())?;
                ahead = local.difference(&remote).count();
                behind = remote.difference(&local).count();
            }
        }
        if json {
            let mut result = serde_json::to_value(&report)?;
            result["branch"] = name.into();
            result["head"] = head.into();
            result["upstream"] = upstream.into();
            result["ahead"] = ahead.into();
            result["behind"] = behind.into();
            result["operation"] = operation.into();
            println!("{result}");
            return Ok(());
        }
        let tracking = upstream
            .map(|u| format!("...{u} [ahead {ahead}, behind {behind}]"))
            .unwrap_or_default();
        println!(
            "{} {}{tracking}",
            if short { "##" } else { "On branch" },
            name.unwrap_or("HEAD (detached)")
        );
    }
    // Conflict paths have their own section (UU in short output). Keep the
    // underlying index/disk comparisons available in the JSON report above.
    if let Some(state) = &merge
        && state.has_unresolved_conflicts()
    {
        let unmerged: std::collections::HashSet<_> =
            state.conflicts.iter().map(|c| c.path.as_str()).collect();
        for paths in [
            &mut report.staged_new,
            &mut report.staged_modified,
            &mut report.staged_deleted,
            &mut report.unstaged_modified,
            &mut report.unstaged_deleted,
            &mut report.untracked,
            &mut report.ignored,
            &mut report.tracked_ignored,
        ] {
            paths.retain(|path| !unmerged.contains(path.as_str()));
        }
    }
    if short {
        short_report(&report, merge.as_ref());
        return Ok(());
    }
    if !progress.is_empty() {
        println!("{progress}");
    }
    if let Some(state) = &merge {
        if let Some(action) = action {
            if progress.is_empty() {
                println!("{action} in progress: {}", short_hash(&state.merge_head));
            }
        } else {
            println!("You are currently merging.");
            println!("  MERGE_HEAD: {}", short_hash(&state.merge_head));
        }
        println!();

        let kind = action.unwrap_or("merge");
        if state.conflicts.is_empty() {
            println!("All {kind} conflicts resolved.");
        } else {
            println!("Unmerged paths:");
            for conflict in &state.conflicts {
                println!("  {}: {}", conflict.kind, conflict.path);
            }
            println!(
                "Use 'rusty add <path>' for resolved files or 'rusty rm <path>' for deletions."
            );
        }
        match action {
            Some(name) => println!(
                "Run 'rusty {name} --continue' to resume or 'rusty {name} --abort' to cancel."
            ),
            None => println!(
                "Run 'rusty commit' to complete the merge or 'rusty merge --abort' to cancel."
            ),
        }
        println!();
    } else if action == Some("rebase") {
        // A blocked destination can stop replay between commits without
        // creating MERGE_STATE. There is no conflicted commit to skip.
        println!("Run 'rusty rebase --continue' to retry or 'rusty rebase --abort' to cancel.");
    }

    // Show detached HEAD notice if applicable.
    let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
    if head_path.exists() {
        let head_content = fs::read_to_string(&head_path)?;
        let head_content = head_content.trim();
        if !head_content.starts_with("ref: ") && !head_content.is_empty() {
            crate::path_check::validate_object_hash(head_content)?;
            println!(
                "HEAD detached at {}",
                &head_content[..8.min(head_content.len())]
            );
        }
    }

    let use_color = std::io::stdout().is_terminal();
    let mut has_changes = false;

    if !report.tracked_ignored.is_empty() {
        has_changes = true;
        println!("Tracked files matching ignore rules (still tracked):");
        for path in &report.tracked_ignored {
            println!("  {}", format_red(&format!("I  {}", path), use_color));
        }
        println!();
    }

    if !report.staged_new.is_empty()
        || !report.staged_modified.is_empty()
        || !report.staged_deleted.is_empty()
    {
        has_changes = true;
        println!("Changes to be committed:");
        for path in &report.staged_new {
            println!(
                "  {}",
                format_green(&format!("A  {} (staged new file)", path), use_color)
            );
        }
        for path in &report.staged_modified {
            println!(
                "  {}",
                format_green(&format!("M  {} (staged modification)", path), use_color)
            );
        }
        for path in &report.staged_deleted {
            println!(
                "  {}",
                format_green(&format!("D  {} (staged deletion)", path), use_color)
            );
        }
        println!();
    }

    if !report.unstaged_modified.is_empty() || !report.unstaged_deleted.is_empty() {
        has_changes = true;
        println!("Changes not staged for commit:");
        for path in &report.unstaged_modified {
            println!(
                "  {}",
                format_red(&format!("M  {} (unstaged modification)", path), use_color)
            );
        }
        for path in &report.unstaged_deleted {
            println!(
                "  {}",
                format_red(&format!("D  {} (unstaged deletion)", path), use_color)
            );
        }
        println!();
    }

    if !report.untracked.is_empty() {
        has_changes = true;
        println!("Untracked files:");
        for path in &report.untracked {
            println!("  {}", format_green(&format!("U  {}", path), use_color));
        }
        println!();
    }

    if include_ignored && !report.ignored.is_empty() {
        has_changes = true;
        println!("Ignored files:");
        for path in &report.ignored {
            println!("  {}", format_red(&format!("I  {}", path), use_color));
        }
        println!();
    }

    if !has_changes && merge.is_none() && !crate::merge::is_merge_in_progress(repo_path) {
        println!("Working tree is clean");
    }

    Ok(())
}

pub fn collect_status(repo_path: &Path, include_ignored: bool) -> Result<StatusReport> {
    let repo_root = repo_path
        .parent()
        .context("Invalid repo path")?
        .canonicalize()?;

    let config = IgnoreConfig::load(repo_path);
    let mut ignore = IgnoreEngine::load(&repo_root, &config);
    let index = Index::load(repo_path)?;

    // 1. Get HEAD files (if any)
    let head_commit = get_head_commit(repo_path)?;
    let head_files = match &head_commit {
        Some(commit_hash) => {
            let commit = get_commit(repo_path, commit_hash)?;
            load_tree_entries(repo_path, &commit.tree)?
        }
        None => BTreeMap::new(),
    };

    let mut report = StatusReport::default();

    // 2. Staged changes: HEAD vs Index
    for (path, entry) in &index.entries {
        match head_files.get(path) {
            Some(head_entry) => {
                if entry != head_entry {
                    report.staged_modified.push(path.clone());
                }
            }
            None => report.staged_new.push(path.clone()),
        }
    }

    for path in head_files.keys() {
        if !index.contains(path) {
            report.staged_deleted.push(path.clone());
        }
    }

    // 3. Unstaged changes: Index vs Working Tree. Tracked files are checked
    // directly from the index, so ignored tracked files are never skipped.
    for (path, entry) in &index.entries {
        let disk_path = crate::path_check::safe_join(&repo_root, path)?;
        if !disk_path.is_file() {
            report.unstaged_deleted.push(path.clone());
            continue;
        }

        if !entry.matches_disk(&disk_path)? {
            report.unstaged_modified.push(path.clone());
        }
        if include_ignored && ignore.explain(path, false).ignored {
            report.tracked_ignored.push(path.clone());
        }
    }

    // 4. Untracked files: ignore-aware discovery minus the index.
    for path in ignore.discover(&repo_root)? {
        if !index.contains(&path) {
            report.untracked.push(path);
        }
    }

    if include_ignored {
        for path in ignore.discover_all(&repo_root)? {
            if index.contains(&path) {
                continue;
            }
            if ignore.explain(&path, false).ignored {
                report.ignored.push(path);
            }
        }
    }

    Ok(report)
}

fn format_green(text: &str, use_color: bool) -> String {
    if use_color {
        text.green().to_string()
    } else {
        text.to_string()
    }
}

fn format_red(text: &str, use_color: bool) -> String {
    if use_color {
        text.red().to_string()
    } else {
        text.to_string()
    }
}

fn short_hash(hash: &str) -> &str {
    &hash[..8.min(hash.len())]
}
