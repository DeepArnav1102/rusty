use crate::{
    commit,
    path_check::safe_join,
    repository::{current_branch_ref, resolve, snapshot},
    state::{self, lock, transaction::Transaction, worktree},
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct BisectState {
    pub branch: String,
    pub original: String,
    pub bad: String,
    pub good: String,
    pub testing: String,
}

pub fn bisect(
    p: &Path,
    action: &str,
    revision: Option<String>,
    good: Option<String>,
) -> Result<()> {
    let _lock = lock::begin(p, lock::Mutation::Bisect)?;
    ensure!(
        action == "start" || (revision.is_none() && good.is_none()),
        "Only bisect start accepts revisions"
    );
    let path = safe_join(p, "BISECT_STATE")?;
    let head = resolve(p, "HEAD")?;
    let mut state = if action == "start" {
        ensure!(!path.try_exists()?, "Bisect already in progress");
        BisectState {
            branch: current_branch_ref(p)?,
            original: head.clone(),
            bad: resolve(p, revision.as_deref().unwrap_or("HEAD"))?,
            good: resolve(p, good.as_deref().context("Usage: bisect start BAD GOOD")?)?,
            testing: head.clone(),
        }
    } else {
        let s: BisectState = serde_json::from_slice(&fs::read(path).context("No active bisect")?)?;
        state::refs::validate_branch_ref(&s.branch)?;
        ensure!(
            head == s.testing && resolve(p, &s.branch)? == s.original,
            "Branch or HEAD changed since bisect"
        );
        s
    };
    let mut tx = Transaction::new(p, "bisect");
    if action == "log" {
        println!("{}", serde_json::to_string_pretty(&state)?);
        return Ok(());
    }
    let mut first_bad = false;
    if action == "reset" {
        state.testing = state.original.clone();
        tx.metadata("HEAD", format!("ref: {}\n", state.branch));
        tx.remove("BISECT_STATE");
    } else {
        if action == "good" {
            state.good = head.clone();
        }
        if action == "bad" {
            state.bad = head.clone();
        }
        let mut range = vec![];
        let mut id = state.bad.clone();
        while id != state.good {
            let next = commit::get_commit(p, &id)?
                .parents
                .into_iter()
                .next()
                .context("Good commit must be a first-parent ancestor")?;
            range.push(id);
            id = next;
        }
        ensure!(!range.is_empty(), "Good and bad cannot be the same commit");
        state.testing = range[range.len() / 2].clone();
        first_bad = range.len() == 1;
        tx.metadata("HEAD", format!("{}\n", state.testing));
        tx.json("BISECT_STATE", &state)?;
    }
    let next = snapshot(p, &state.testing)?;
    worktree::ensure_clean_working_tree(p, &snapshot(p, &head)?, &next)?;
    tx.tree(&next)?;
    tx.commit()?;
    if first_bad {
        println!("First bad commit: {}", state.testing);
    } else if action != "reset" {
        println!("Testing {}", state.testing);
    }
    crate::codegraph::on_checkout(
        p,
        Some(&head),
        &state.testing,
        &crate::codegraph::requested_config(p),
    )
}
