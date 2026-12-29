use crate::{
    path_check::{safe_join, validate_object_hash},
    repository::get_head_commit,
    state::operation::LedgerRecord,
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, fs, path::Path};

struct Event {
    time: u128,
    text: String,
    head: Option<String>,
    reset_branch: Option<String>,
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
                    time,
                    text,
                    head: None,
                    reset_branch: None,
                });
            } else {
                let r: LedgerRecord = serde_json::from_str(line)?;
                if matches!(
                    r.status.as_str(),
                    "completed" | "rolled_forward" | "recovery_restored"
                ) {
                    let moved =
                        r.destinations.move_ref && r.from_commit.as_deref() != Some(&r.to_commit);
                    events.push(Event {
                        time: u128::from(r.timestamp_unix_ms) * 1_000_000,
                        text: format!(
                            "reset: {} -> {}",
                            r.from_commit.as_deref().unwrap_or("(unborn)"),
                            r.to_commit
                        ),
                        head: (moved && r.to_commit != "<unborn>").then_some(r.to_commit),
                        reset_branch: if moved { r.branch_ref } else { None },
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
        if action == "reset" {
            if let Some(id) = &event.head {
                validate_object_hash(id)?;
            }
            if let Some(branch) = &event.reset_branch {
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
            if value == "(deleted)" {
                refs.remove(&name);
                continue;
            }
            validate_object_hash(value)?;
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
    Ok(events)
}

pub(crate) fn retained_heads(p: &Path) -> Result<Vec<String>> {
    Ok(events(p)?
        .into_iter()
        .filter_map(|event| event.head)
        .collect())
}

pub fn head_at(p: &Path, index: usize) -> Result<String> {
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

pub fn reflog(p: &Path) -> Result<()> {
    let mut index = 0;
    for event in events(p)?.into_iter().rev() {
        if let Some(id) = event.head {
            print!("HEAD@{{{index}}} {} ", &id[..12]);
            index += 1;
        }
        println!("{}", event.text);
    }
    Ok(())
}
