use crate::{
    path_check::{safe_join, validate_object_hash},
    repository::get_head_commit,
    state::operation::LedgerRecord,
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, fs, path::Path};

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    action: Option<Action>,
    /// Limit output to HEAD or one local branch
    #[arg(conflicts_with = "branch")]
    reference: Option<String>,
    #[arg(long, global = true)]
    branch: Option<String>,
    /// Include Unix timestamps in milliseconds
    #[arg(long, visible_alias = "timestamps", global = true)]
    date: bool,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, clap::Subcommand)]
enum Action {
    /// Show recorded ref movements, newest first
    Show { reference: Option<String> },
    /// Expire old entries and release their reflog-only GC roots
    Expire {
        #[arg(long, default_value = "90d")]
        expire: String,
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Create a new branch from a reflog selector without changing HEAD
    Recover {
        selector: String,
        branch_name: String,
    },
}

const EXPIRY: &str = "ledger/reflog-expiry";

struct Event {
    reset: bool,
    time: u128,
    text: String,
    head: Option<String>,
    branch: Option<String>,
    tip: Option<String>,
}

fn events(p: &Path) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    for name in ["ledger/refs.jsonl", "ledger/operations.jsonl"] {
        let path = safe_join(p, name)?;
        if !path.try_exists()? {
            continue;
        }
        for line in fs::read_to_string(path)?.lines().filter(|s| !s.is_empty()) {
            if name == "ledger/refs.jsonl" {
                let (time, text) = serde_json::from_str(line)?;
                events.push(Event {
                    reset: false,
                    time,
                    text,
                    head: None,
                    branch: None,
                    tip: None,
                });
            } else {
                let r: LedgerRecord = serde_json::from_str(line)?;
                if matches!(
                    r.status.as_str(),
                    "completed" | "rolled_forward" | "recovery_restored"
                ) {
                    let moved =
                        r.destinations.move_ref && r.from_commit.as_deref() != Some(&r.to_commit);
                    if !moved {
                        continue;
                    }
                    let action = if r.status == "recovery_restored" {
                        "recover reset"
                    } else {
                        "reset"
                    };
                    let target = (r.to_commit != "<unborn>").then(|| r.to_commit.clone());
                    events.push(Event {
                        reset: true,
                        time: u128::from(r.timestamp_unix_ms) * 1_000_000,
                        text: format!(
                            "{action}: {} -> {}",
                            r.from_commit.as_deref().unwrap_or("(unborn)"),
                            r.to_commit
                        ),
                        head: target.clone(),
                        tip: target,
                        branch: r.branch_ref,
                    });
                }
            }
        }
    }
    events.sort_by_key(|event| event.time);
    let mut refs = HashMap::new();
    for i in 0..events.len() {
        let (previous, rest) = events.split_at_mut(i);
        let event = &mut rest[0];
        let (action, value) = event
            .text
            .split_once(": ")
            .context("Invalid reflog event")?;
        if event.reset {
            if let Some(id) = &event.head {
                validate_object_hash(id)?;
            }
            if let Some(branch) = &event.branch {
                crate::state::refs::validate_branch_ref(branch)?;
                if let Some(id) = &event.head {
                    refs.insert(branch.clone(), id.clone());
                } else {
                    refs.remove(branch);
                }
            }
            continue;
        }
        if action.ends_with(" HEAD") {
            event.head = match value.strip_prefix("ref: ") {
                None => Some(value.to_string()),
                Some(target) => match target.rsplit_once(" [") {
                    Some((_, id)) => {
                        let id = id.strip_suffix(']').context("Invalid HEAD snapshot")?;
                        (id != "unborn").then(|| id.to_owned())
                    }
                    // Older symbolic events did not include a commit ID.
                    None => refs.get(target).cloned(),
                },
            };
        } else if let Some((command, branch)) = action.split_once(" refs/heads/") {
            let name = format!("refs/heads/{branch}");
            crate::state::refs::validate_branch_ref(&name)?;
            event.branch = Some(name.clone());
            if value == "(deleted)" {
                refs.remove(&name);
                continue;
            }
            validate_object_hash(value)?;
            event.tip = Some(value.to_owned());
            refs.insert(name.clone(), value.to_owned());
            match command {
                // Legacy create-and-switch logged HEAD before the new ref.
                "checkout" | "switch" | "branch rename" | "rebase finish" => {
                    if let Some(last) = previous.last_mut()
                        && last.text == format!("{command} HEAD: ref: {name}")
                    {
                        last.head = Some(value.to_owned());
                    }
                }
                "commit"
                | "merge fast-forward"
                | "rebase fast-forward"
                | "cherry-pick"
                | "revert" => {
                    event.head = Some(value.to_owned());
                }
                _ => {}
            }
        }
        if let Some(id) = &event.head {
            validate_object_hash(id)?;
        }
    }
    // Resolve legacy symbolic events first: they may depend on an older
    // ref update. Expiry affects selectors and GC, not the reset audit trail.
    let expiry = safe_join(p, EXPIRY)?;
    if expiry.try_exists()? {
        let cutoff = fs::read_to_string(expiry)?
            .parse::<u128>()
            .context("Invalid reflog expiry")?;
        events.retain(|e| !e.reset || e.time >= cutoff);
    }
    Ok(events)
}

pub(crate) fn retained_commits(p: &Path) -> Result<Vec<String>> {
    Ok(events(p)?
        .into_iter()
        .filter_map(|event| event.head.or(event.tip))
        .collect())
}

fn branch_ref(name: &str) -> Result<String> {
    let short = name.strip_prefix("refs/heads/").unwrap_or(name);
    crate::repository::check_ref_name(short)?;
    Ok(format!("refs/heads/{short}"))
}

pub(crate) fn selector(raw: &str) -> Result<(&str, usize)> {
    let (name, number) = raw
        .rsplit_once("@{")
        .context("Expected a reflog selector")?;
    if name != "HEAD" {
        branch_ref(name)?;
    }
    let index = number
        .strip_suffix('}')
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .context("Expected HEAD@{number} or branch@{number}")?
        .parse::<usize>()
        .context("Invalid reflog index")?;
    Ok((name, index))
}

pub fn at(p: &Path, name: &str, index: usize) -> Result<String> {
    if name != "HEAD" {
        let branch = branch_ref(name)?;
        // A deleted name may now be a directory or have a file ancestor.
        let current = if crate::state::worktree::file_type(&safe_join(p, &branch)?)?
            .is_some_and(|t| t.is_file())
        {
            crate::state::refs::read_ref_value(&crate::state::Repository::from_path(p)?, &branch)?
        } else {
            None
        };
        if index == 0
            && let Some(id) = &current
        {
            return Ok(id.clone());
        }
        let mut history = events(p)?
            .into_iter()
            .rev()
            .filter(|e| e.branch.as_ref() == Some(&branch))
            .filter_map(|e| e.tip)
            .peekable();
        if let Some(id) = &current {
            ensure!(
                history.peek() == Some(id),
                "Incomplete branch reflog for {name}"
            );
        }
        return history
            .nth(index)
            .with_context(|| format!("{name}@{{{index}}} is outside the recorded history"));
    }
    let current = get_head_commit(p)?.context("HEAD has no commit")?;
    if index == 0 {
        return Ok(current);
    }
    let mut history = events(p)?.into_iter().rev().filter_map(|event| event.head);
    ensure!(
        history.next().as_ref() == Some(&current),
        "Incomplete HEAD reflog"
    );
    history
        .nth(index - 1)
        .with_context(|| format!("HEAD@{{{index}}} is outside the recorded history"))
}

fn expire(p: &Path, age: &str, dry_run: bool) -> Result<()> {
    let _lock = crate::repository::write_lock(p)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let cutoff = now.saturating_sub(crate::fsck::retention(age)?.as_nanos());
    let history = events(p)?;
    let count = history.iter().filter(|e| e.time < cutoff).count();
    if !dry_run && count > 0 {
        let mut refs = Vec::new();
        for mut event in history.into_iter().filter(|e| !e.reset && e.time >= cutoff) {
            // Freeze legacy symbolic HEADs before deleting the events that
            // supplied their commit IDs.
            if event.text.contains(" HEAD: ref: ") && !event.text.ends_with(']') {
                event
                    .text
                    .push_str(&format!(" [{}]", event.head.as_deref().unwrap_or("unborn")));
            }
            serde_json::to_writer(&mut refs, &(event.time, event.text))?;
            refs.push(b'\n');
        }
        let mut tx = crate::state::transaction::Transaction::new(p, "reflog expire");
        tx.metadata("ledger/refs.jsonl", refs);
        tx.metadata(EXPIRY, cutoff.to_string());
        tx.commit()?;
    }
    println!(
        "{} {count} reflog entries",
        if dry_run { "Would expire" } else { "Expired" }
    );
    Ok(())
}

pub fn reflog(p: &Path, args: Args) -> Result<()> {
    ensure!(
        args.action.is_none() || args.reference.is_none(),
        "Choose one reflog reference"
    );
    let name = match args.action {
        Some(Action::Expire {
            expire: age,
            dry_run,
        }) => {
            ensure!(
                args.branch.is_none() && !args.json && !args.date,
                "Expiry applies to the entire reflog"
            );
            return expire(p, &age, dry_run);
        }
        Some(Action::Recover {
            selector: rev,
            branch_name,
        }) => {
            ensure!(
                args.branch.is_none() && !args.json && !args.date,
                "Unexpected recovery options"
            );
            selector(&rev)?;
            return crate::branch::create_at(p, &branch_name, &rev);
        }
        Some(Action::Show { reference }) => reference,
        None => args.reference,
    };
    ensure!(
        name.is_none() || args.branch.is_none(),
        "Choose one reflog reference"
    );
    let name = name.or(args.branch);
    let filter = name
        .as_deref()
        .filter(|n| *n != "HEAD")
        .map(branch_ref)
        .transpose()?;
    let label = filter
        .as_deref()
        .and_then(|r| r.strip_prefix("refs/heads/"))
        .unwrap_or("HEAD");
    let mut rows = Vec::new();
    let mut index = 0;
    for event in events(p)?.into_iter().rev() {
        let id = if let Some(branch) = &filter {
            if event.branch.as_ref() != Some(branch) {
                continue;
            }
            event.tip.as_ref()
        } else {
            if name.is_some() && event.head.is_none() {
                continue;
            }
            event.head.as_ref()
        };
        let selector = id.as_ref().map(|_| {
            let s = format!("{label}@{{{index}}}");
            index += 1;
            s
        });
        let ms = event.time / 1_000_000;
        if args.json {
            rows.push(serde_json::json!({"selector":selector,"commit":id.or(event.tip.as_ref()),"timestamp_unix_ms":ms,"branch":event.branch,"event":event.text}));
        } else {
            if let (Some(selector), Some(id)) = (selector, id) {
                print!("{selector} {} ", &id[..12]);
            }
            if args.date {
                print!("[{ms}] ");
            }
            println!("{}", event.text);
        }
    }
    if args.json {
        println!("{}", serde_json::to_string(&rows)?);
    }
    Ok(())
}
