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

fn find_repo_path() -> Result<PathBuf> {
    Ok(state::Repository::discover()?.rusty_dir)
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

    let cmd = match cli.command {
        Some(cmd) => cmd,
        None => Commands::Tui,
    };
    if !matches!(
        &cmd,
        Commands::Init { .. }
            | Commands::Login { .. }
            | Commands::Logout { .. }
            | Commands::Whoami { .. }
            | Commands::Fsck { .. }
            | Commands::HashObject { .. }
            | Commands::Gc(_)
            | Commands::Prune(_)
            | Commands::Log(_)
            | Commands::Tag(_)
            | Commands::Config(_)
            | Commands::Show { .. }
            | Commands::RevParse { .. }
            | Commands::Branch(_)
            | Commands::WriteTree { .. }
            | Commands::Graph {
                command: cli::GraphCommands::Verify { .. } | cli::GraphCommands::Recover { .. }
            }
    ) && let Ok(repo) = Repository::discover()
    {
        anyhow::ensure!(
            repo.root != repo.rusty_dir,
            "Command requires a working tree (bare repository)"
        );
    }

    match cmd {
        Commands::Gc(args) | Commands::Prune(args) => fsck::collect(&find_repo_path()?, args)?,
        Commands::Switch {
            orphan,
            create,
            detach,
            target,
        } => {
            switch::switch(
                &find_repo_path()?,
                orphan.as_deref(),
                create.as_deref(),
                detach,
                target.as_deref(),
            )?;
        }
        Commands::Tag(args) => tag::tag(&find_repo_path()?, args)?,
        Commands::Config(args) => config::config(args)?,
        Commands::Show(args) => show::show(&find_repo_path()?, args)?,
        Commands::Grep(args) => {
            let repo = Repository::discover()?;
            grep::grep(&repo, args)?
        }
        Commands::Restore(args) => restore::restore(&Repository::discover()?, args)?,
        Commands::Mv {
            paths,
            force,
            dry_run,
        } => mv::move_files(&Repository::discover()?, paths, force, dry_run)?,
        Commands::Clean(args) => clean::clean(&Repository::discover()?, args)?,
        Commands::CherryPick(args) => cherry_pick::run(&find_repo_path()?, args, false, None)?,
        Commands::Revert {
            mainline,
            no_commit,
            revision,
            resume,
            abort,
        } => cherry_pick::run(
            &find_repo_path()?,
            cli::ReplayArgs {
                no_commit,
                revision,
                resume,
                abort,
                skip: false,
            },
            true,
            mainline,
        )?,
        Commands::Reflog(args) => reflog::reflog(&find_repo_path()?, args)?,
        Commands::RevParse {
            short,
            show_toplevel,
            revisions,
        } => {
            let repo = Repository::discover()?;
            if show_toplevel {
                println!("{}", repo.root.display());
            } else {
                let ids = revisions
                    .iter()
                    .map(|rev| {
                        let id = repository::resolve(&repo.rusty_dir, rev)?;
                        if short {
                            state::revision::abbreviate(&repo.rusty_dir, &id)
                        } else {
                            Ok(id)
                        }
                    })
                    .collect::<Result<Vec<_>>>()?;
                println!("{}", ids.join("\n"));
            }
        }
        Commands::Bisect { action } => bisect::bisect(&find_repo_path()?, action)?,
        Commands::Tui => {
            tui::run_tui()?;
        }

        Commands::Init {
            directory,
            initial_branch,
            bare,
        } => repository::initialize(&directory, &initial_branch, bare)?,
        Commands::HashObject {
            file,
            hash_only,
            kind,
            ..
        } => {
            let hash = objects::hash_input(file, &kind, hash_only)?;

            println!("Hash = {}", hash);
        }

        Commands::Add(args) => add::add(&Repository::discover()?, args)?,

        Commands::Status {
            ignored,
            short,
            branch,
            json,
        } => {
            let repo_path = find_repo_path()?;

            status::check_status(&repo_path, ignored, short, branch, json)?;
        }

        Commands::CheckIgnore {
            verbose,
            mut paths,
            stdin,
            json,
            non_matching,
        } => {
            let repo_path = find_repo_path()?;
            if stdin {
                paths = std::io::stdin().lines().collect::<std::io::Result<_>>()?;
            }
            if !ignore::check_ignore(&repo_path, &paths, verbose, json, non_matching)? {
                std::process::exit(1);
            }
        }

        Commands::WriteTree { prefix } => {
            let repo_path = find_repo_path()?;
            let _guard = state::lock::begin(&repo_path, state::lock::Mutation::Stage)?;

            let hash = if let Some(prefix) = prefix {
                tree::write_subtree(&repo_path, &prefix)?
            } else {
                tree::write_tree(&repo_path)?
            };

            println!("Root tree: {}", hash);
        }

        Commands::Commit(args) => {
            let repo_path = find_repo_path()?;

            let hash = commit::run(&repo_path, args)?;

            println!("Created commit: {}", hash);
        }

        Commands::Log(args) => {
            anyhow::ensure!(
                !args.paths.is_empty() || !std::env::args_os().any(|arg| arg == "--"),
                "Expected at least one path after --"
            );
            log::show_log(&find_repo_path()?, args)?;
        }

        Commands::Push(options) => push::run(&find_repo_path()?, options)?,

        Commands::Fetch(options) => fetch::run(&find_repo_path()?, &options)?,

        Commands::Diff {
            from,
            to,
            cached,
            pathspec,
            algorithm,
            context,
            find_renames,
            rename_similarity,
            minimal,
            ignore_whitespace,
            semantic,
            format,
            stat,
            numstat,
            json,
            exit_code,
            quiet,
            name_only,
            name_status,
            word_diff,
            ext_diff,
            color,
        } => {
            let repo_path = find_repo_path()?;

            let format = if json {
                diff::renderer::DiffFormat::Json
            } else if stat {
                diff::renderer::DiffFormat::Stat
            } else if numstat {
                diff::renderer::DiffFormat::Numstat
            } else if name_only {
                diff::renderer::DiffFormat::NameOnly
            } else if name_status {
                diff::renderer::DiffFormat::NameStatus
            } else if word_diff {
                diff::renderer::DiffFormat::WordDiff
            } else {
                format.unwrap_or_default()
            };

            let args = diff::DiffArgs {
                from,
                to,
                cached,
                quiet,
                ext_diff,
                pathspec,
                algorithm,
                context,
                find_renames,
                rename_similarity,
                minimal,
                ignore_whitespace,
                semantic,
                format,
                color,
            };

            let changed = diff::run_diff(&repo_path, &args, &mut std::io::stdout())?;
            if changed && (quiet || exit_code) {
                use std::io::Write;
                std::io::stdout().flush()?;
                std::process::exit(1);
            }
        }

        Commands::Clone(options) => clone::run(options)?,

        Commands::Login {
            server,
            email,
            token_stdin,
        } => auth::login(server, email, token_stdin)?,
        Commands::Logout {
            server,
            account,
            all,
        } => auth::logout(server.as_deref(), account.as_deref(), all)?,
        Commands::Whoami {
            server,
            account,
            json,
        } => auth::whoami(server.as_deref(), account.as_deref(), json)?,

        Commands::Remote { command, verbose } => remote::run(&find_repo_path()?, command, verbose)?,
        Commands::Checkout {
            ours,
            theirs,
            branch,
            detach,
            target,
            paths,
        } => {
            let repo = Repository::discover()?;
            if ours || theirs {
                let paths = match target {
                    Some(path) if paths.is_empty() && !std::env::args_os().any(|a| a == "--") => {
                        vec![path]
                    }
                    Some(_) => anyhow::bail!("Cannot combine a revision and a conflict side"),
                    None => paths,
                };
                anyhow::ensure!(!paths.is_empty(), "Expected conflict paths");
                restore::restore(
                    &repo,
                    cli::RestoreArgs {
                        ours,
                        theirs,
                        paths,
                        ..Default::default()
                    },
                )?;
            } else if paths.is_empty() {
                // Clap discards the separator when no path follows it.
                anyhow::ensure!(
                    !std::env::args_os().any(|arg| arg == "--"),
                    "Expected at least one path after --"
                );
                checkout::run(
                    &repo.rusty_dir,
                    branch.as_deref(),
                    detach,
                    target.as_deref(),
                )?;
            } else {
                restore::checkout_paths(&repo, target, paths)?;
            }
        }
        Commands::Rm(args) => rm::remove(&Repository::discover()?, args)?,
        Commands::Merge {
            options,
            branch,
            abort,
            allow_missing_graph,
            semantic_check: _,
        } => {
            let repo_path = find_repo_path()?;
            if abort {
                merge::merge_abort(&repo_path)?;
            } else if let Some(branch_name) = branch {
                merge::run(&repo_path, &branch_name, allow_missing_graph, options)?;
            } else {
                anyhow::bail!("Usage: rusty merge <branch> | rusty merge --abort");
            }
        }
        Commands::Branch(args) => branch::run(&Repository::discover()?, args)?,
        Commands::Pull(options) => pull::run(&find_repo_path()?, options)?,
        Commands::Fsck {
            dangling,
            unreachable,
            connectivity_only,
            strict,
            lost_found,
            json,
        } => {
            let repo_path = find_repo_path()?;
            let options = fsck::FsckOptions {
                dangling,
                unreachable,
                connectivity_only,
                strict,
                lost_found,
                json,
            };
            let report = fsck::run_fsck(&repo_path, &options)?;
            fsck::print_fsck_report(&report, &options);
            if !report.is_clean {
                std::process::exit(1);
            }
        }
        Commands::Reset {
            target,
            move_ref,
            index,
            worktree,
            soft,
            mixed,
            hard,
            dry_run,
            json,
            yes,
            paths,
        } => {
            let (destinations, alias) =
                reset::resolve_destinations(move_ref, index, worktree, soft, mixed, hard)?;

            if let Some(alias) = alias {
                eprintln!(
                    "Note: {} is a compatibility alias for {}.",
                    alias.flag(),
                    alias.git_equivalent()
                );
            }

            let repo = state::Repository::discover()?;
            let request = reset::ResetRequest {
                target,
                destinations,
                paths,
                dry_run,
                json,
                yes,
            };

            reset::run_reset(&repo, &request)?;
        }
        Commands::Recover { command } => {
            let repo = state::Repository::discover()?;

            match command {
                cli::RecoverCommands::Operation => {
                    if let Some(outcome) = state::operation::recover_if_needed(&repo)? {
                        println!("Recovery: {outcome}.");
                    } else {
                        state::transaction::recover(&repo)?;
                    }
                }
                cli::RecoverCommands::Reset {
                    dry_run,
                    json,
                    yes,
                    list,
                    operation,
                    index,
                    worktree,
                    hard,
                } => {
                    reset::recover::run_recover_reset(
                        &repo,
                        &reset::recover::RecoverOptions {
                            dry_run,
                            json,
                            yes,
                            list,
                            operation,
                            restore_index: hard || index,
                            restore_worktree: hard || worktree,
                        },
                    )?;
                }
            }
        }
        // Include discovery and lock errors in machine-readable diagnostics.
        Commands::Graph {
            command: cli::GraphCommands::Verify { json },
        } => codegraph::Diagnostic::Verify.run(json)?,
        Commands::Graph {
            command: cli::GraphCommands::Recover { json, dry_run },
        } => codegraph::Diagnostic::Recover { dry_run }.run(json)?,
        Commands::Graph { command } => {
            // The benchmark builds its own isolated fixture and must also work
            // outside a Rusty repository (including its hidden worker mode).
            if let cli::GraphCommands::Bench {
                json,
                repo,
                iterations,
                files,
                functions,
                warmup,
                chunk_size,
                baseline,
                save_baseline,
                max_regression_pct,
                waive,
                worker,
                worker_repo,
                worker_store,
                worker_base,
                worker_ours,
                worker_theirs,
                worker_target,
            } = command
            {
                codegraph::run_bench(codegraph::BenchOptions {
                    json,
                    repo,
                    iterations,
                    files,
                    functions,
                    warmup,
                    chunk_size,
                    baseline,
                    save_baseline,
                    max_regression_pct,
                    waive,
                    worker,
                    worker_repo,
                    worker_store,
                    worker_base,
                    worker_ours,
                    worker_theirs,
                    worker_target,
                    isolate_memory: true,
                })?;
                return Ok(());
            }

            let discovery = std::time::Instant::now();
            let repo_path = find_repo_path()?;

            let _guard = match &command {
                cli::GraphCommands::Init
                | cli::GraphCommands::Backup
                | cli::GraphCommands::Rebuild
                | cli::GraphCommands::Index { .. }
                | cli::GraphCommands::Hook { .. } => Some(state::lock::begin(
                    &repo_path,
                    state::lock::Mutation::Normal,
                )?),
                _ => None,
            };
            match command {
                cli::GraphCommands::Init => codegraph::run_graph_init(&repo_path)?,
                cli::GraphCommands::Verify { .. } | cli::GraphCommands::Recover { .. } => {
                    unreachable!("handled before discovery")
                }
                cli::GraphCommands::Backup | cli::GraphCommands::Rebuild => {
                    codegraph::maintenance(&repo_path, command)?
                }
                cli::GraphCommands::Status { stats, json } => {
                    codegraph::run_status(&repo_path, stats, json)?
                }
                cli::GraphCommands::Index { no_ignore, rev, .. } => {
                    codegraph::run_index(&repo_path, no_ignore, rev.as_deref())?
                }
                cli::GraphCommands::Update { force, paths } => {
                    codegraph::edit_paths(&repo_path, paths, codegraph::Edit::Update { force })?
                }
                cli::GraphCommands::Remove(paths) => {
                    codegraph::edit_paths(&repo_path, paths, codegraph::Edit::Remove)?
                }
                cli::GraphCommands::Hook {
                    commit,
                    files,
                    stdin,
                } => codegraph::run_hook(&repo_path, commit.as_deref(), &files, stdin)?,
                cli::GraphCommands::Query { command } => {
                    codegraph::run_query(&repo_path, command, started, discovery)?
                }
                cli::GraphCommands::Export {
                    rev,
                    output,
                    format,
                    edges,
                    max_nodes,
                    max_edges,
                } => codegraph::run_export(
                    &repo_path,
                    format,
                    &edges,
                    max_nodes,
                    max_edges,
                    rev.as_deref(),
                    output.as_deref(),
                )?,
                cli::GraphCommands::Mcp { max_nodes, format } => {
                    codegraph::run_mcp(&repo_path, max_nodes, format)?
                }
                cli::GraphCommands::Bench { .. } => unreachable!("handled above"),
            }
        }
        Commands::Blame {
            file,
            rev,
            lines,
            first_parent,
            short,
            show_message,
            working_tree,
            ignore_whitespace,
            find_copies,
            incremental,
            json,
        } => {
            let repo_path = find_repo_path()?;
            let options = blame::BlameOptions {
                file,
                rev,
                lines,
                first_parent,
                short,
                show_message,
                working_tree,
                ignore_whitespace,
                find_copies,
                incremental,
                json,
            };
            blame::run_blame(&repo_path, &options)?;
        }
        Commands::Stash {
            staged,
            message,
            command,
            include_untracked,
            keep_index,
        } => {
            let repo_path = find_repo_path()?;
            stash::run_stash(
                &repo_path,
                message,
                command,
                include_untracked,
                keep_index,
                staged,
            )?;
        }
        Commands::Rebase {
            rebase_merges,
            autostash,
            interactive,
            upstream,
            onto,
            continue_rebase,
            skip,
            abort,
            dry_run,
            json,
        } => {
            let repo_path = find_repo_path()?;
            let options = rebase::RebaseOptions {
                rebase_merges,
                autostash,
                interactive,
                upstream,
                onto,
                continue_rebase,
                skip,
                abort,
                dry_run,
                json,
            };
            rebase::run_rebase(&repo_path, &options)?;
        }
    }

    Ok(())
}
