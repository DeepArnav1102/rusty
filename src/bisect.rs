use crate::{
    commit,
    path_check::safe_join,
    repository::{current_branch_ref, resolve, snapshot},
    state::{lock, refs, transaction::Transaction, worktree},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, clap::Subcommand)]
pub enum Action {
    /// Search first-parent history from BAD back to GOOD
    Start { bad: String, good: String },
    /// Mark the current commit as working
    Good,
    /// Mark the current commit as broken
    Bad,
    /// Leave this commit unclassified
    Skip,
    /// Test revisions: exit 0 good, 1..124 bad, 125 skip
    Run {
        #[arg(required=true,num_args=1..,trailing_var_arg=true,allow_hyphen_values=true)]
        command: Vec<OsString>,
    },
    /// Print replayable JSON
    Log,
    /// Replay a saved JSON log without executing commands
    Replay { file: PathBuf },
    /// Return to the original branch
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Verdict {
    Good,
    Bad,
    Skip,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Decision {
    commit: String,
    verdict: Verdict,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BisectState {
    pub branch: String,
    pub original: String,
    pub bad: String,
    pub good: String,
    pub testing: String,
    #[serde(default)]
    pub initial_bad: Option<String>,
    #[serde(default)]
    pub initial_good: Option<String>,
    #[serde(default)]
    decisions: Vec<Decision>,
    /// Empty during search, one for a proven result, several if skipped.
    #[serde(default)]
    pub candidates: Vec<String>,
}

impl BisectState {
    fn start(p: &Path, original: String, bad: String, good: String) -> Result<Self> {
        let mut s = Self {
            branch: current_branch_ref(p)?,
            original,
            testing: bad.clone(),
            initial_bad: Some(bad.clone()),
            initial_good: Some(good.clone()),
            bad,
            good,
            decisions: vec![],
            candidates: vec![],
        };
        s.choose(p)?;
        Ok(s)
    }

    fn load(p: &Path) -> Result<Self> {
        let mut s: Self = serde_json::from_slice(
            &fs::read(safe_join(p, "BISECT_STATE")?).context("No active bisect")?,
        )?;
        refs::validate_branch_ref(&s.branch)?;
        ensure!(
            fs::read_to_string(safe_join(p, "HEAD")?)?.trim() == s.testing
                && resolve(p, &s.branch)? == s.original,
            "Branch or HEAD changed since bisect"
        );
        crate::path_check::validate_object_hash(&s.testing)?;
        // Older sessions only recorded the narrowed bounds.
        if s.initial_bad.is_none() && s.initial_good.is_none() && s.decisions.is_empty() {
            s.initial_bad = Some(s.bad.clone());
            s.initial_good = Some(s.good.clone());
            let testing = s.testing.clone();
            s.choose(p)?;
            ensure!(testing == s.testing, "Invalid legacy bisect state");
        }
        Ok(s)
    }

    fn choose(&mut self, p: &Path) -> Result<()> {
        commit::get_commit(p, &self.good)?;
        let mut range = vec![];
        let mut id = self.bad.clone();
        while id != self.good {
            let parent = commit::get_commit(p, &id)?
                .parents
                .into_iter()
                .next()
                .context("Good commit must be a first-parent ancestor")?;
            range.push(id);
            id = parent;
        }
        ensure!(!range.is_empty(), "Good and bad cannot be the same commit");
        let skipped: HashSet<_> = self
            .decisions
            .iter()
            .filter(|d| d.verdict == Verdict::Skip)
            .map(|d| &d.commit)
            .collect();
        // Never retest the known bad endpoint or a skipped revision.
        if let Some((_, next)) = range
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, id)| !skipped.contains(id))
            .min_by_key(|(i, _)| i.abs_diff(range.len() / 2))
        {
            self.testing = next.clone();
        } else {
            self.testing = self.bad.clone();
            self.candidates = range;
        }
        Ok(())
    }

    fn decide(&mut self, p: &Path, verdict: Verdict) -> Result<()> {
        ensure!(
            self.candidates.is_empty(),
            "Bisect already finished; run `rusty bisect reset`"
        );
        self.decisions.push(Decision {
            commit: self.testing.clone(),
            verdict,
        });
        match verdict {
            Verdict::Good => self.good = self.testing.clone(),
            Verdict::Bad => self.bad = self.testing.clone(),
            Verdict::Skip => {}
        }
        self.choose(p)
    }

    fn replay(p: &Path, head: String, file: &Path) -> Result<Self> {
        let saved: Self = serde_json::from_slice(&fs::read(file)?).context("Invalid bisect log")?;
        let mut s = Self::start(
            p,
            head,
            saved.initial_bad.context("Missing initial bad commit")?,
            saved.initial_good.context("Missing initial good commit")?,
        )?;
        for d in saved.decisions {
            ensure!(
                d.commit == s.testing && s.candidates.is_empty(),
                "Invalid bisect decision at {}",
                d.commit
            );
            s.decide(p, d.verdict)?;
        }
        ensure!(
            s.good == saved.good
                && s.bad == saved.bad
                && s.testing == saved.testing
                && s.candidates == saved.candidates,
            "Bisect decisions do not match saved result"
        );
        Ok(s)
    }

    fn checkout(&self, p: &Path, head: &str, reset: bool) -> Result<()> {
        let target = if reset { &self.original } else { &self.testing };
        let current = snapshot(p, head)?;
        let next = snapshot(p, target)?;
        let mut tx = Transaction::new(p, "bisect");
        if !reset {
            worktree::ensure_clean_working_tree(p, &current, &current, "bisect")?;
        }
        crate::checkout::transition(p, &current, &next, &mut tx, "bisect")?;
        if reset {
            tx.metadata("HEAD", format!("ref: {}\n", self.branch));
            tx.remove("BISECT_STATE");
        } else {
            tx.metadata("HEAD", format!("{target}\n"));
            tx.json("BISECT_STATE", self)?;
        }
        tx.commit()?;
        if !reset {
            match self.candidates.as_slice() {
                [] => println!("Testing {target}"),
                [id] => println!("First bad commit: {id}"),
                ids => println!(
                    "Skipped commits prevent a unique result. Possible first bad commits:\n{}",
                    ids.join("\n")
                ),
            }
        }
        crate::codegraph::on_checkout(
            p,
            Some(head),
            target,
            &crate::codegraph::requested_config(p),
        )
    }
}

fn run(p: &Path, command: &[OsString]) -> Result<()> {
    loop {
        let before = {
            let _lock = lock::begin(p, lock::Mutation::Bisect)?;
            let s = BisectState::load(p)?;
            ensure!(s.candidates.is_empty(), "Bisect already finished");
            let files = snapshot(p, &s.testing)?;
            worktree::ensure_clean_working_tree(p, &files, &files, "bisect")?;
            s
        };
        // Don't hold the write lock while the user's test program runs.
        let status = Command::new(&command[0])
            .args(&command[1..])
            .status()
            .context("Cannot run bisect command")?;
        let verdict = match status.code() {
            Some(0) => Verdict::Good,
            Some(1..=124) => Verdict::Bad,
            Some(125) => Verdict::Skip,
            _ => bail!("Bisect command failed ({status}); revision not classified"),
        };
        let _lock = lock::begin(p, lock::Mutation::Bisect)?;
        let mut s = BisectState::load(p)?;
        ensure!(s == before, "Bisect changed while running command");
        s.decide(p, verdict)?;
        s.checkout(p, &before.testing, false)?;
        ensure!(
            s.candidates.len() <= 1,
            "Bisect inconclusive due to skipped commits"
        );
        if !s.candidates.is_empty() {
            return Ok(());
        }
    }
}

pub fn bisect(p: &Path, action: Action) -> Result<()> {
    if let Action::Run { command } = action {
        return run(p, &command);
    }
    let _lock = lock::begin(p, lock::Mutation::Bisect)?;
    let head = resolve(p, "HEAD")?;
    if matches!(action, Action::Start { .. } | Action::Replay { .. }) {
        ensure!(
            !safe_join(p, "BISECT_STATE")?.try_exists()?,
            "Bisect already in progress"
        );
    }
    let s = match action {
        Action::Start { bad, good } => {
            BisectState::start(p, head.clone(), resolve(p, &bad)?, resolve(p, &good)?)?
        }
        Action::Replay { file } => BisectState::replay(p, head.clone(), &file)?,
        Action::Reset => return BisectState::load(p)?.checkout(p, &head, true),
        Action::Log => {
            println!("{}", serde_json::to_string_pretty(&BisectState::load(p)?)?);
            return Ok(());
        }
        other => {
            let mut s = BisectState::load(p)?;
            let verdict = match other {
                Action::Good => Verdict::Good,
                Action::Bad => Verdict::Bad,
                Action::Skip => Verdict::Skip,
                _ => unreachable!(),
            };
            s.decide(p, verdict)?;
            s
        }
    };
    s.checkout(p, &head, false)
}
