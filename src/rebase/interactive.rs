use super::{CommitMetadata, RebaseState, get_commit, get_commit_details, write_rebased_commit};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::IsTerminal,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum Edit {
    Reword(String),
    Squash,
    Fixup,
}

pub(crate) fn edit(name: &str, text: &str, sequence: bool) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(name);
    fs::write(&path, text)?;
    let editor = [
        "RUSTY_SEQUENCE_EDITOR",
        "GIT_SEQUENCE_EDITOR",
        "RUSTY_EDITOR",
        "GIT_EDITOR",
        "VISUAL",
        "EDITOR",
    ]
    .into_iter()
    .skip(if sequence { 0 } else { 2 })
    .find_map(|key| env::var(key).ok().filter(|s| !s.trim().is_empty()))
    .or_else(|| {
        std::io::stdin()
            .is_terminal()
            .then(|| if cfg!(windows) { "notepad" } else { "vi" }.to_owned())
    })
    .context("Set RUSTY_EDITOR or run in a terminal")?;
    // Only the user's editor setting is a command. Todo text is always data.
    #[cfg(unix)]
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("rusty-editor")
        .arg(&path)
        .stdout(Stdio::from(std::io::stderr()))
        .status()?;
    #[cfg(not(unix))]
    let status = Command::new(editor)
        .arg(&path)
        .stdout(Stdio::from(std::io::stderr()))
        .status()?;
    ensure!(status.success(), "Editor exited unsuccessfully");
    Ok(fs::read_to_string(path)?)
}

pub(super) fn plan(p: &Path, commits: &mut Vec<String>) -> Result<BTreeMap<String, Edit>> {
    let mut todo = String::new();
    for id in commits.iter() {
        let commit = get_commit(p, id)?;
        todo.push_str(&format!(
            "pick {id} {}\n",
            commit.message.lines().next().unwrap_or_default()
        ));
    }
    todo.push_str("\n# Oldest first. Reorder lines or use pick, reword, squash, fixup, drop.\n# Include every commit exactly once. Use drop to remove a commit.\n");
    let text = edit("git-rebase-todo", &todo, true)?;
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    let mut edits = BTreeMap::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let mut fields = line.split_whitespace();
        let action = fields.next().context("Missing action")?;
        let prefix = fields.next().context("Missing commit ID")?;
        ensure!(prefix.len() >= 4, "Commit ID too short");
        let mut matching = commits.iter().filter(|id| id.starts_with(prefix));
        let id = matching.next().context("Commit outside replay range")?;
        ensure!(
            matching.next().is_none() && seen.insert(id),
            "Ambiguous or duplicate commit: {prefix}"
        );
        match action {
            "drop" | "d" => continue,
            "pick" | "p" => {}
            "reword" | "r" => {
                let message = edit("COMMIT_EDITMSG", &get_commit(p, id)?.message, false)?;
                ensure!(!message.trim().is_empty(), "Empty reword message");
                edits.insert(id.clone(), Edit::Reword(message.trim_end().to_owned()));
            }
            "squash" | "s" | "fixup" | "f" => {
                ensure!(!order.is_empty(), "Cannot fold without a preceding commit");
                edits.insert(
                    id.clone(),
                    if matches!(action, "squash" | "s") {
                        Edit::Squash
                    } else {
                        Edit::Fixup
                    },
                );
            }
            _ => bail!("Unknown rebase action: {action}"),
        }
        order.push(id.clone());
    }
    ensure!(
        seen.len() == commits.len(),
        "Incomplete plan; use drop explicitly"
    );
    *commits = order;
    Ok(edits)
}

impl RebaseState {
    pub(super) fn replay_commit(
        &self,
        p: &Path,
        tree: &str,
        id: &str,
        original: &str,
        meta: &CommitMetadata,
    ) -> Result<String> {
        match self.edits.get(id) {
            Some(action @ (Edit::Squash | Edit::Fixup)) => {
                ensure!(
                    self.current_head != self.onto && self.replayed_commits > 0,
                    "Cannot fold into upstream"
                );
                let (previous, author) = get_commit_details(p, &self.current_head)?;
                let parent = previous.parents.first().context("Missing replay parent")?;
                let mut message = previous.message;
                if matches!(action, Edit::Squash) {
                    message.push_str("\n\n");
                    message.push_str(original);
                }
                write_rebased_commit(p, tree, &message, vec![parent.clone()], &author)
            }
            Some(Edit::Reword(message)) => {
                write_rebased_commit(p, tree, message, vec![self.current_head.clone()], meta)
            }
            None => write_rebased_commit(
                p,
                tree,
                original,
                self.parents(&crate::commit::get_commit(p, id)?),
                meta,
            ),
        }
    }
}
