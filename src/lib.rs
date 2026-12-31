mod add;
mod auth;
mod bisect;
mod blame;
mod branch;
mod checkout;
mod cherry_pick;
mod clean;
mod cli;
mod clone;
mod codegraph;
mod commit;
mod config;
mod diff;
mod dispatch;
mod fetch;
mod fsck;
mod grep;
mod ignore;
mod index;
mod log;
mod merge;
mod mv;
mod objects;
mod path_check;
mod prompt;
mod pull;
mod push;
mod rebase;
mod reflog;
mod remote;
mod repository;
mod reset;
mod restore;
mod revert;
mod rm;
mod show;
mod stash;
mod state;
mod status;
mod switch;
mod tag;
mod tree;
mod tui;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Commands};
use state::Repository;
use std::path::PathBuf;

pub(crate) fn find_repo_path() -> Result<PathBuf> {
    Ok(Repository::discover()?.rusty_dir)
}

/// Run the shared CLI for both `rusty` and `rty`.
pub fn run() -> Result<()> {
    let started = std::time::Instant::now();
    let cli = Cli::parse();

    let semantic_check = match &cli.command {
        Some(Commands::Merge { semantic_check, .. }) => *semantic_check,
        Some(Commands::Pull(options)) => options.semantic_check,
        _ => None,
    };
    codegraph::set_cli_overrides(codegraph::CliOverrides {
        no_graph: cli.no_graph,
        semantic_check,
    });

    let cmd = cli.command.unwrap_or(Commands::Tui);
    if dispatch::requires_worktree(&cmd)
        && let Ok(repo) = Repository::discover()
    {
        anyhow::ensure!(
            repo.root != repo.rusty_dir,
            "Command requires a working tree (bare repository)"
        );
    }

    dispatch::dispatch(cmd, started)
}
