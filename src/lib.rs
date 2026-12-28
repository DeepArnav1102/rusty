mod add;
mod auth;
mod blame;
mod branch;
mod checkout;
mod cherry_pick;
mod cli;
mod clone;
mod codegraph;
mod commit;
mod diff;
mod fetch;
mod fsck;
mod ignore;
mod index;
mod log;
mod merge;
mod objects;
mod path_check;
mod pull;
mod push;
mod rebase;
mod remote;
mod repository;
mod reset;
mod rm;
mod stash;
mod state;
mod status;
mod tag;
mod tree;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Commands};
use std::path::PathBuf;

fn find_repo_path() -> Result<PathBuf> {
    Ok(state::Repository::discover()?.rusty_dir)
}

/// Run the shared CLI for both `rusty` and `rty`.
pub fn run() -> Result<()> {
    let started = std::time::Instant::now();
    let cli = Cli::parse();

    let semantic_check = match &cli.command {
        Commands::Merge { semantic_check, .. } | Commands::Pull { semantic_check, .. } => {
            *semantic_check
        }
        _ => None,
    };
    codegraph::set_cli_overrides(codegraph::CliOverrides {
        no_graph: cli.no_graph,
        semantic_check,
    });

    match cli.command {
        Commands::Init => {
            repository::init()?;
        }

        Commands::HashObject { file } => {
            let repo_path = find_repo_path()?;
            let _guard = state::lock::begin(&repo_path, state::lock::Mutation::Normal)?;

            let hash = objects::hash_objects(&PathBuf::from(file), &repo_path)?;

            println!("Hash = {}", hash);
        }

        Commands::Add { file, force } => {
            let repo_path = find_repo_path()?;

            add::add_file(&PathBuf::from(file), &repo_path, force)?;
        }

        Commands::Status { ignored } => {
            let repo_path = find_repo_path()?;

            status::check_status(&repo_path, ignored)?;
        }

        Commands::CheckIgnore { verbose, paths } => {
            let repo_path = find_repo_path()?;

            if !ignore::check_ignore(&repo_path, &paths, verbose)? {
                std::process::exit(1);
            }
        }

        Commands::WriteTree => {
            let repo_path = find_repo_path()?;
            let _guard = state::lock::begin(&repo_path, state::lock::Mutation::Stage)?;

            let hash = tree::write_tree(&repo_path)?;

            println!("Root tree: {}", hash);
        }

        Commands::Commit {
            message,
            all,
            amend,
            allow_empty,
        } => {
            let repo_path = find_repo_path()?;

            let hash = commit::create_commit_with_options(
                &repo_path,
                message,
                commit::CommitOptions {
                    all,
                    amend,
                    allow_empty,
                },
            )?;

            println!("Created commit: {}", hash);
        }

        Commands::Log {
            rev,
            max_count,
            oneline,
            all,
        } => {
            let repo_path = find_repo_path()?;

            log::show_log_with_options(
                &repo_path,
                log::LogOptions {
                    max_count,
                    oneline,
                    all,
                    rev,
                },
            )?;
        }

        Commands::Push {
            remote,
            branch,
            all,
            set_upstream,
            dry_run,
        } => {
            let repo_path = find_repo_path()?;

            push::push_with_options(
                &repo_path,
                push::PushOptions {
                    remote,
                    branch,
                    all,
                    set_upstream,
                    dry_run,
                },
            )?;
        }

        Commands::Fetch {
            remote,
            branch,
            dry_run,
        } => {
            let repo_path = find_repo_path()?;

            fetch::fetch_with_options(&repo_path, remote.as_deref(), branch.as_deref(), dry_run)?;
        }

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
            color,
        } => {
            let repo_path = find_repo_path()?;

            let format = if json {
                diff::renderer::DiffFormat::Json
            } else if stat {
                diff::renderer::DiffFormat::Stat
            } else if numstat {
                diff::renderer::DiffFormat::Numstat
            } else {
                format.unwrap_or_default()
            };

            let args = diff::DiffArgs {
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
                color,
            };

            diff::run_diff(&repo_path, &args, &mut std::io::stdout())?;
        }

        Commands::Clone {
            url,
            directory,
            branch,
            no_checkout,
        } => {
            clone::clone_with_options(&url, directory, branch, no_checkout)?;
        }

        Commands::Login {
            server,
            email,
            token_stdin,
        } => {
            auth::login_with_options(server.as_deref(), email.as_deref(), token_stdin)?;
        }

        Commands::Logout { server, all } => {
            auth::logout_with_options(server.as_deref(), all)?;
        }

        Commands::Whoami { json } => match auth::load_all_credentials()? {
            list if !list.is_empty() => {
                if json {
                    let format_entry = |c: &auth::Credentials| {
                        serde_json::json!({
                            "email": c.email,
                            "username": c.username,
                            "server": c.server,
                        })
                    };
                    let payload = serde_json::json!({
                        "authenticated": true,
                        "active": format_entry(&list[0]),
                        "servers": list.iter().map(format_entry).collect::<Vec<_>>(),
                    });
                    println!("{}", serde_json::to_string_pretty(&payload)?);
                } else {
                    let primary = &list[0];
                    println!("Logged in as: {}", primary.email);

                    if let Some(ref username) = primary.username {
                        println!("Username:     {}", username);
                    }

                    println!("Server:       {}", primary.server);

                    if list.len() > 1 {
                        println!("Additional authenticated servers:");
                        for extra in &list[1..] {
                            println!("  - {} ({})", extra.server, extra.email);
                        }
                    }
                }
            }

            _ => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "authenticated": false,
                            "active": serde_json::Value::Null,
                            "servers": [],
                        }))?
                    );
                } else {
                    println!("Not logged in. Run `rusty login` to authenticate.");
                }
            }
        },

        Commands::Remote { command } => {
            let repo_path = find_repo_path()?;

            match command.unwrap_or(cli::RemoteCommands::List { verbose: false }) {
                cli::RemoteCommands::List { verbose } => {
                    remote::list_remotes(&repo_path, verbose)?;
                }
                cli::RemoteCommands::Add { name, url } => {
                    remote::add_remote(&repo_path, &name, &url)?;
                }
                cli::RemoteCommands::SetUrl { name, url } => {
                    remote::set_remote_url(&repo_path, &name, &url)?;
                }
                cli::RemoteCommands::Remove { name } => {
                    remote::remove_remote(&repo_path, &name)?;
                }
                cli::RemoteCommands::Rename { old, new } => {
                    remote::rename_remote(&repo_path, &old, &new)?;
                }
                cli::RemoteCommands::Show { name } => {
                    remote::show_remote(&repo_path, name.as_deref())?;
                }
            }
        }
        Commands::Checkout {
            target,
            create,
            detach,
            paths,
        } => {
            let repo_path = find_repo_path()?;

            if !paths.is_empty() {
                if create.is_some() || detach || target.is_some() {
                    anyhow::bail!(
                        "Cannot combine `checkout -- <paths...>` with branch or revision flags"
                    );
                }
                checkout::checkout_paths(&repo_path, &paths)?;
            } else if let Some(new_branch) = create {
                if detach {
                    anyhow::bail!("Cannot combine -b with --detach");
                }
                checkout::checkout_create(&repo_path, &new_branch, target.as_deref())?;
            } else if let Some(target_ref) = target {
                checkout::checkout_target(&repo_path, &target_ref, detach)?;
            } else {
                anyhow::bail!(
                    "Usage: rusty checkout <branch|rev> | -b <new-branch> [<start>] | -- <paths...>"
                );
            }
        }
        Commands::Rm {
            cached,
            recursive,
            force,
            path,
        } => {
            let repo_path = find_repo_path()?;

            if cached {
                if recursive {
                    rm::rm_cached_recursive(&path, &repo_path)?;
                } else {
                    rm::rm_cached(&path, &repo_path)?;
                }
            } else {
                rm::rm_worktree(&path, &repo_path, recursive, force)?;
            }
        }
        Commands::Merge {
            branch,
            abort,
            allow_missing_graph,
            semantic_check: _,
        } => {
            let repo_path = find_repo_path()?;
            if abort {
                merge::merge_abort(&repo_path)?;
            } else if let Some(branch_name) = branch {
                merge::merge(&repo_path, &branch_name, allow_missing_graph)?;
            } else {
                anyhow::bail!("Usage: rusty merge <branch> | rusty merge --abort");
            }
        }
        Commands::Branch {
            name,
            target,
            remote,
            all,
            delete,
            force_delete,
            rename,
            show_current,
        } => {
            let repo_path = find_repo_path()?;

            if show_current {
                if name.is_some()
                    || target.is_some()
                    || remote
                    || all
                    || delete
                    || force_delete
                    || rename
                {
                    anyhow::bail!("--show-current cannot be combined with other branch flags");
                }
                branch::show_current_branch(&repo_path)?;
            } else if delete || force_delete {
                if remote || all || rename || target.is_some() {
                    anyhow::bail!("Branch deletion cannot be combined with -r, -a, or -m");
                }
                let branch_name = name
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("Branch name required for deletion"))?;
                branch::delete_branch(&repo_path, branch_name, force_delete)?;
            } else if rename {
                if remote || all {
                    anyhow::bail!("Branch rename cannot be combined with --remote or --all");
                }
                match (name.as_deref(), target.as_deref()) {
                    (Some(old), Some(new)) => branch::rename_branch(&repo_path, Some(old), new)?,
                    (Some(new), None) => branch::rename_branch(&repo_path, None, new)?,
                    _ => anyhow::bail!("Usage: rusty branch -m [<old>] <new>"),
                }
            } else {
                if remote && all {
                    anyhow::bail!("Use either --remote or --all, not both");
                }
                if name.is_some() && (remote || all) {
                    anyhow::bail!("Branch creation cannot be combined with --remote or --all");
                }
                match name {
                    Some(name) => {
                        branch::create_branch_at(&repo_path, &name, target.as_deref())?;
                    }
                    None => {
                        branch::list_branches(&repo_path, remote, all)?;
                    }
                }
            }
        }
        Commands::Tag {
            name,
            target,
            delete,
            force,
        } => {
            let repo_path = find_repo_path()?;
            if delete {
                let tag_name = name
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("Tag name required for -d"))?;
                tag::delete_tag(&repo_path, tag_name)?;
            } else if let Some(tag_name) = name {
                tag::create_tag(&repo_path, &tag_name, target.as_deref(), force)?;
            } else {
                tag::list_tags(&repo_path)?;
            }
        }
        Commands::CherryPick {
            commit,
            abort,
            continue_pick,
        } => {
            let repo_path = find_repo_path()?;
            cherry_pick::cherry_pick(&repo_path, commit.as_deref(), abort, continue_pick)?;
        }
        Commands::Show { rev } => {
            let repo_path = find_repo_path()?;
            log::show_commit(&repo_path, rev.as_deref())?;
        }
        Commands::RevParse {
            rev,
            short,
            abbrev_ref,
        } => {
            let repo_path = find_repo_path()?;
            let resolved = state::revision::resolve_revision(&repo_path, &rev)?;
            if abbrev_ref {
                if let Some(ref_name) = resolved.ref_name {
                    let short_ref = ref_name
                        .strip_prefix("refs/heads/")
                        .or_else(|| ref_name.strip_prefix("refs/tags/"))
                        .unwrap_or(&ref_name);
                    println!("{}", short_ref);
                } else {
                    println!("HEAD");
                }
            } else if short {
                println!("{}", &resolved.commit_id[..8.min(resolved.commit_id.len())]);
            } else {
                println!("{}", resolved.commit_id);
            }
        }
        Commands::Pull {
            remote,
            branch,
            rebase,
            ff_only,
            allow_missing_graph,
            semantic_check: _,
        } => {
            let repo_path = find_repo_path()?;

            pull::pull_with_full_options(
                &repo_path,
                pull::PullOptions {
                    remote,
                    branch,
                    rebase,
                    ff_only,
                    allow_missing_graph,
                },
            )?;
        }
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
                cli::RecoverCommands::Reset { dry_run, json, yes } => {
                    reset::recover::run_recover_reset(
                        &repo,
                        &reset::recover::RecoverOptions { dry_run, json, yes },
                    )?;
                }
            }
        }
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
                | cli::GraphCommands::Recover
                | cli::GraphCommands::Rebuild
                | cli::GraphCommands::Index { .. }
                | cli::GraphCommands::Update { .. }
                | cli::GraphCommands::Remove { .. }
                | cli::GraphCommands::Hook { .. } => Some(state::lock::begin(
                    &repo_path,
                    state::lock::Mutation::Normal,
                )?),
                _ => None,
            };
            match command {
                cli::GraphCommands::Init => codegraph::run_graph_init(&repo_path)?,
                cli::GraphCommands::Verify
                | cli::GraphCommands::Backup
                | cli::GraphCommands::Recover
                | cli::GraphCommands::Rebuild => codegraph::maintenance(&repo_path, command)?,
                cli::GraphCommands::Status { stats, json } => {
                    codegraph::run_status(&repo_path, stats, json)?
                }
                cli::GraphCommands::Index { no_ignore } => {
                    codegraph::run_index(&repo_path, no_ignore)?
                }
                cli::GraphCommands::Update { force, files } => {
                    codegraph::run_update(&repo_path, &files, force)?
                }
                cli::GraphCommands::Remove { files } => codegraph::run_remove(&repo_path, &files)?,
                cli::GraphCommands::Hook {
                    commit,
                    files,
                    stdin,
                } => codegraph::run_hook(&repo_path, commit.as_deref(), &files, stdin)?,
                cli::GraphCommands::Query { command } => {
                    codegraph::run_query(&repo_path, command, started, discovery)?
                }
                cli::GraphCommands::Export {
                    format,
                    edges,
                    max_nodes,
                    max_edges,
                } => codegraph::run_export(&repo_path, format, &edges, max_nodes, max_edges)?,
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
                json,
            };
            blame::run_blame(&repo_path, &options)?;
        }
        Commands::Stash { message, command } => {
            let repo_path = find_repo_path()?;
            stash::run_stash(&repo_path, message, command)?;
        }
        Commands::Rebase {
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
