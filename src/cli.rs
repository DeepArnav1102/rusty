use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::codegraph::SemanticCheck;
use crate::diff::differ::DiffAlgorithm;
use crate::diff::renderer::{ColorChoice, DiffFormat};

#[derive(Parser, Debug)]
#[command(name = "rusty")]
#[command(version)]
#[command(about = "A content-addressed, crash-safe VCS with a code knowledge graph")]
pub struct Cli {
    /// Disable knowledge-graph updates for this invocation
    #[arg(short = 'g', long, visible_alias = "g", global = true)]
    pub no_graph: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(clap::Args, Debug, Default)]
pub struct AddArgs {
    /// Select files interactively
    #[arg(short, long, conflicts_with = "patch")]
    pub interactive: bool,
    /// Select individual changes
    #[arg(short, long)]
    pub patch: bool,
    /// Stage new, modified and deleted files (entire repository without paths)
    #[arg(short = 'A', long, visible_alias = "A", conflicts_with = "update")]
    pub all: bool,

    /// Stage tracked changes and deletions only (entire repository without paths)
    #[arg(short, long, visible_alias = "u")]
    pub update: bool,

    /// Add ignored files anyway
    #[arg(short, long, visible_alias = "f")]
    pub force: bool,

    /// Preview changes without writing blobs or the index
    #[arg(short = 'n', long, visible_alias = "n")]
    pub dry_run: bool,

    /// Files or directories to stage
    #[arg(value_name = "PATH", required_unless_present_any = ["all", "update","interactive","patch"])]
    pub paths: Vec<String>,
}

#[derive(clap::Args, Debug, Default)]
pub struct RmArgs {
    /// Remove from the index only, keeping working files
    #[arg(short, long, visible_alias = "c")]
    pub cached: bool,

    /// Include tracked files under directories
    #[arg(short, long, visible_alias = "r")]
    pub recursive: bool,

    /// Allow discarding staged or local changes
    #[arg(short, long, visible_alias = "f")]
    pub force: bool,

    /// Preview removals without changing files or the index
    #[arg(short = 'n', long, visible_alias = "n")]
    pub dry_run: bool,

    /// Succeed even if some paths are not tracked
    #[arg(long)]
    pub ignore_unmatch: bool,

    #[arg(value_name = "PATH", required = true)]
    pub paths: Vec<String>,
}

#[derive(clap::Args, Debug)]
pub struct BranchArgs {
    /// Track an existing local branch or origin/name
    #[arg(
        short = 'u',
        long,
        group = "action",
        conflicts_with = "second",
        value_name = "UPSTREAM"
    )]
    pub set_upstream_to: Option<String>,
    /// Disable upstream tracking for a branch
    #[arg(long, group = "action", conflicts_with = "second")]
    pub unset_upstream: bool,
    /// Print the upstream branch, if configured
    #[arg(long, group = "action", conflicts_with = "second")]
    pub show_upstream: bool,
    /// Branch name, or the old name when moving a named branch
    pub name: Option<String>,
    /// Starting revision (default HEAD), or the new name with -m
    #[arg(requires = "name", value_name = "START_OR_NEW_NAME")]
    pub second: Option<String>,
    /// Print the current branch name, or nothing when detached
    #[arg(long, group = "action", conflicts_with = "name")]
    pub show_current: bool,
    /// List remote branches
    #[arg(
        short,
        long,
        visible_alias = "r",
        group = "action",
        conflicts_with = "name"
    )]
    pub remote: bool,
    /// List both local and remote branches
    #[arg(
        short,
        long,
        visible_alias = "a",
        group = "action",
        conflicts_with = "name"
    )]
    pub all: bool,
    /// Rename the current branch (-m NEW) or a named branch (-m OLD NEW)
    #[arg(short = 'm', long = "move", visible_aliases = ["m", "rename"], group = "action", requires = "name")]
    pub rename: bool,
    /// Delete a local branch fully merged into HEAD
    #[arg(
        short,
        long,
        visible_alias = "d",
        group = "action",
        requires = "name",
        conflicts_with = "second"
    )]
    pub delete: bool,
    /// Delete an unmerged local branch (never the current branch)
    #[arg(
        short = 'D',
        long,
        visible_alias = "D",
        group = "action",
        requires = "name",
        conflicts_with = "second"
    )]
    pub force_delete: bool,
}

#[derive(clap::Args, Debug, Default, PartialEq)]
pub struct LogArgs {
    /// Stop after this many matching commits
    #[arg(short = 'n', long, visible_alias = "n", value_name = "COUNT")]
    pub max_count: Option<usize>,
    /// Print a short commit ID and the first line of the message
    #[arg(long)]
    pub oneline: bool,
    /// Show each commit's edges to its parents
    #[arg(long)]
    pub graph: bool,
    /// Include HEAD, local branches, remote branches and tags
    #[arg(short, long, visible_alias = "a", conflicts_with = "revision")]
    pub all: bool,
    /// Match a case-insensitive substring of the recorded author
    #[arg(long)]
    pub author: Option<String>,
    /// Match a case-insensitive substring anywhere in the commit message
    #[arg(long)]
    pub grep: Option<String>,
    /// Only include commits at or after this date (YYYY-MM-DD, RFC3339, epoch or 'N days ago')
    #[arg(long, value_name = "DATE")]
    pub since: Option<String>,
    /// Only include commits at or before this date (YYYY-MM-DD, RFC3339, epoch or 'N days ago')
    #[arg(long, value_name = "DATE")]
    pub until: Option<String>,
    /// Emit commit metadata as a JSON array
    #[arg(long, conflicts_with_all = ["oneline", "graph"])]
    pub json: bool,
    /// Start at REV, or exclude ancestors of A from the history of B
    #[arg(value_name = "REV|A..B")]
    pub revision: Option<String>,
    /// Only commits changing these files or directories
    #[arg(last = true, value_name = "PATH")]
    pub paths: Vec<String>,
}

#[derive(clap::Args, Debug)]
pub struct MaintenanceArgs {
    /// Preview eligible objects without deleting them
    #[arg(short = 'n', long)]
    pub dry_run: bool,
    /// Retention period, e.g. 14d, 24h, 2.weeks.ago, or now
    #[arg(long, default_value = "14d", visible_alias = "prune")]
    pub expire: String,
}

#[derive(clap::Args, Debug)]
pub struct ReplayArgs {
    /// Commits or two-dot ranges
    #[arg(required_unless_present_any=["resume","abort","skip"],conflicts_with_all=["resume","abort","skip"])]
    pub revision: Vec<String>,
    /// Stage the result without creating commits
    #[arg(short = 'n', long, requires = "revision")]
    pub no_commit: bool,
    /// Commit the staged resolution
    #[arg(long = "continue",conflicts_with_all=["abort","skip"])]
    pub resume: bool,
    /// Cancel the pending operation
    #[arg(long, conflicts_with = "skip")]
    pub abort: bool,
    /// Skip the pending cherry-pick
    #[arg(long)]
    pub skip: bool,
}

#[derive(clap::Args, Debug, Default)]
pub struct CommitArgs {
    #[arg(short, long, visible_alias = "m", conflicts_with = "no_edit")]
    pub message: Option<String>,
    #[arg(short, long)]
    pub all: bool,
    #[arg(long)]
    pub amend: bool,
    #[arg(long, requires = "amend", conflicts_with = "edit")]
    pub no_edit: bool,
    #[arg(short, long)]
    pub edit: bool,
    #[arg(long)]
    pub allow_empty: bool,
    #[arg(long)]
    pub author: Option<String>,
    /// Sign the commit using GnuPG, optionally selecting a key
    #[arg(short='S',long="gpg-sign",visible_alias="sign",num_args=0..=1,default_missing_value="")]
    pub sign: Option<String>,
}

#[derive(clap::Args, Debug)]
pub struct CleanArgs {
    #[arg(short = 'n', long)]
    pub dry_run: bool,
    #[arg(short, long)]
    pub force: bool,
    #[arg(short = 'd', long)]
    pub directories: bool,
    #[arg(short, long)]
    pub interactive: bool,
    #[arg(short = 'x', long, conflicts_with = "only_ignored")]
    pub include_ignored: bool,
    #[arg(short = 'X', long)]
    pub only_ignored: bool,
    #[arg(short, long)]
    pub exclude: Vec<String>,
    pub paths: Vec<String>,
}

#[derive(clap::Args, Debug)]
pub struct ConfigArgs {
    #[arg(long, conflicts_with = "key")]
    pub list: bool,
    #[arg(long, requires="key", conflicts_with_all=["get","value"])]
    pub unset: bool,
    #[arg(long, requires = "key", conflicts_with = "value")]
    pub get: bool,
    #[arg(long, conflicts_with = "local")]
    pub global: bool,
    #[arg(long)]
    pub local: bool,
    #[arg(long,conflicts_with_all=["unset","value"])]
    pub show_origin: bool,
    #[arg(long="type",value_parser=["bool","int","string","path"],group="typed")]
    pub kind: Option<String>,
    #[arg(long, group = "typed")]
    pub bool: bool,
    #[arg(long, group = "typed")]
    pub int: bool,
    #[arg(long, group = "typed")]
    pub path: bool,
    pub key: Option<String>,
    #[arg(allow_negative_numbers = true)]
    pub value: Option<String>,
}

#[derive(clap::Args, Debug, Default)]
pub struct RestoreArgs {
    #[arg(short = 's', long)]
    pub source: Option<String>,
    #[arg(short = 'S', long)]
    pub staged: bool,
    #[arg(short = 'W', long)]
    pub worktree: bool,
    #[arg(short, long)]
    pub patch: bool,
    #[arg(long,conflicts_with_all=["source","theirs","staged"])]
    pub ours: bool,
    #[arg(long,conflicts_with_all=["source","staged"])]
    pub theirs: bool,
    #[arg(required = true)]
    pub paths: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Verify repository integrity and collect expired unreachable objects
    Gc(MaintenanceArgs),
    /// Remove unreachable loose objects older than the retention period
    Prune(MaintenanceArgs),
    /// Switch to a branch or create one at an optional starting revision
    Switch {
        /// Start an unborn branch with an empty index and no tracked files
        #[arg(long,conflicts_with_all=["create","detach","target"],value_name="NEW_BRANCH")]
        orphan: Option<String>,
        /// Create a new branch at the starting revision (default HEAD)
        #[arg(
            short,
            long,
            visible_alias = "c",
            value_name = "NEW_BRANCH",
            conflicts_with = "detach"
        )]
        create: Option<String>,
        /// Inspect a revision without attaching to a branch
        #[arg(short, long, visible_alias = "d")]
        detach: bool,
        /// Branch, or starting revision with -c or --detach
        #[arg(required_unless_present_any = ["create", "detach","orphan"])]
        target: Option<String>,
    },
    /// List, create or delete lightweight or annotated tags
    Tag(crate::tag::Args),
    /// Read, list, set or remove a repository setting
    Config(ConfigArgs),
    /// Show a commit or print a file at REV:path
    Show(crate::show::Args),
    /// Search tracked text files, the index, or a revision for a pattern
    Grep(crate::grep::Args),
    /// Restore selected files from the index or a revision
    Restore(RestoreArgs),
    /// Move files or directories and their index entries
    Mv {
        #[arg(short, long)]
        force: bool,
        #[arg(short = 'n', long)]
        dry_run: bool,
        #[arg(required=true,num_args=2..)]
        paths: Vec<String>,
    },
    /// Preview untracked files; -f removes them
    Clean(CleanArgs),
    /// Apply non-merge commits or ranges in sequence
    CherryPick(ReplayArgs),
    /// Apply the inverse of commits or ranges
    Revert {
        /// Select a merge parent, numbered from one
        #[arg(short = 'm', long, requires = "revision")]
        mainline: Option<usize>,
        /// Stage the result without creating commits
        #[arg(short = 'n', long, requires = "revision")]
        no_commit: bool,
        #[arg(required_unless_present_any = ["resume", "abort"])]
        revision: Vec<String>,
        /// Commit the staged resolution
        #[arg(long = "continue", conflicts_with_all = ["revision", "abort"])]
        resume: bool,
        /// Cancel the pending revert
        #[arg(long, conflicts_with = "revision")]
        abort: bool,
    },
    /// Inspect recorded branch and HEAD changes
    Reflog(crate::reflog::Args),
    /// Resolve revisions to commit IDs or print the repository root
    RevParse {
        /// Print a unique abbreviated commit ID
        #[arg(long)]
        short: bool,
        /// Print the absolute path of the working tree root
        #[arg(long, conflicts_with_all = ["short", "revisions"])]
        show_toplevel: bool,
        #[arg(required_unless_present = "show_toplevel", value_name = "REV")]
        revisions: Vec<String>,
    },
    /// Find a regression along first-parent history
    Bisect {
        #[command(subcommand)]
        action: crate::bisect::Action,
    },
    /// Launch interactive Terminal UI dashboard
    Tui,
    /// Create a repository in the current or specified directory
    Init {
        #[arg(short = 'b', long, default_value = "main")]
        initial_branch: String,
        #[arg(long)]
        bare: bool,
        #[arg(default_value = ".")]
        directory: std::path::PathBuf,
    },
    /// Compute an object ID and store the object unless --hash-only is set
    HashObject {
        #[arg(required_unless_present = "stdin")]
        file: Option<String>,
        #[arg(long, conflicts_with = "file")]
        stdin: bool,
        #[arg(long, visible_alias = "no-write", conflicts_with = "write")]
        hash_only: bool,
        #[arg(short, long)]
        write: bool,
        #[arg(short='t',long="type",default_value="blob",value_parser=["blob","tree","commit"])]
        kind: String,
    },
    /// Stage files and deletions for the next commit
    Add(AddArgs),
    /// Show staged, unstaged and untracked changes
    Status {
        #[arg(short, long, conflicts_with = "json")]
        short: bool,
        #[arg(short, long)]
        branch: bool,
        #[arg(long)]
        json: bool,
        /// Also list ignored paths and tracked files that match ignore rules
        #[arg(short, long, visible_alias = "i")]
        ignored: bool,
    },
    /// Show which ignore rule matches a path (exit 0 when any path is ignored)
    CheckIgnore {
        /// Show the source file and pattern
        #[arg(short, long, visible_alias = "v")]
        verbose: bool,

        #[arg(long, conflicts_with = "paths")]
        stdin: bool,
        #[arg(long)]
        json: bool,
        #[arg(short = 'n', long)]
        non_matching: bool,
        #[arg(required_unless_present = "stdin")]
        paths: Vec<String>,
    },
    /// Write the staged tree or a selected subtree and print its ID
    WriteTree {
        #[arg(long, visible_alias = "subtree")]
        prefix: Option<String>,
    },
    /// Record staged changes in a new commit or amend the latest commit
    Commit(CommitArgs),
    /// Show commit history (plain log previews five commits)
    Log(LogArgs),
    /// Send local objects and update references on a remote
    Push(crate::push::Options),
    /// Download remote objects and update tracking references
    Fetch(crate::fetch::Options),
    /// Show changes between commits, the index, or the working tree
    Diff {
        /// Old side: commit, branch, revision, `index`, or `worktree`
        /// (default: HEAD)
        from: Option<String>,
        /// New side: commit, branch, revision, `index`, or `worktree`
        /// (default: worktree)
        to: Option<String>,

        /// Compare the index against HEAD (staged changes only)
        #[arg(short, long, visible_alias = "c")]
        cached: bool,

        /// Limit to repo-relative files, directories, or globs (* within a directory, ** across directories)
        #[arg(last = true)]
        pathspec: Vec<String>,

        /// Diff algorithm: myers, patience, histogram, minimal, auto
        #[arg(
            short,
            long,
            visible_aliases = ["a", "diff-algorithm"],
            value_enum,
            default_value = "myers"
        )]
        algorithm: DiffAlgorithm,

        /// Number of context lines to show around each hunk
        #[arg(short = 'u', long, visible_alias = "u", default_value = "3")]
        context: usize,

        /// Detect renames between added and deleted files
        #[arg(short = 'M', long, visible_alias = "M")]
        find_renames: bool,

        /// Similarity threshold for rename detection (0 = exact matches only)
        #[arg(short, long, visible_alias = "r", default_value = "50", value_parser = clap::value_parser!(u8).range(0..=100))]
        rename_similarity: u8,

        /// Produce a minimal diff (slower)
        #[arg(short, long, visible_alias = "m")]
        minimal: bool,

        /// Ignore changes in whitespace when comparing lines
        #[arg(short = 'w', long, visible_alias = "w")]
        ignore_whitespace: bool,

        /// Annotate changed definitions and caller impact (knowledge graph)
        #[arg(short = 'S', long, visible_alias = "S")]
        semantic: bool,

        /// Output format: unified, side-by-side, json, stat, numstat
        /// (default: unified)
        #[arg(short, long, visible_alias = "f", value_enum, conflicts_with_all = ["stat", "numstat", "json"])]
        format: Option<DiffFormat>,

        /// Show a diffstat summary (shorthand for `--format stat`)
        #[arg(short, long, visible_alias = "s", conflicts_with_all = ["format", "numstat", "json"])]
        stat: bool,

        /// Show added/deleted counts per file (shorthand for `--format numstat`)
        #[arg(short, long, visible_alias = "n", conflicts_with_all = ["format", "stat", "json"])]
        numstat: bool,

        /// Emit the diff as JSON with a stable schema (shorthand for `--format json`)
        #[arg(short, long, visible_alias = "j", conflicts_with_all = ["format", "stat", "numstat"])]
        json: bool,

        /// Return exit code 1 when changes are present
        #[arg(long)]
        exit_code: bool,

        /// Suppress output and return exit code 1 when changes are present
        #[arg(short = 'q', long)]
        quiet: bool,

        /// Print only changed paths
        #[arg(long, conflicts_with_all = ["format", "stat", "numstat", "json", "name_status", "word_diff"])]
        name_only: bool,

        /// Print a status letter and changed paths
        #[arg(long, conflicts_with_all = ["format", "stat", "numstat", "json", "name_only", "word_diff"])]
        name_status: bool,

        /// Highlight only changed words inside modified lines
        #[arg(long, conflicts_with_all = ["format", "stat", "numstat", "json", "name_only", "name_status"])]
        word_diff: bool,

        /// Run an external diff command for each changed file
        #[arg(long, conflicts_with_all = ["format", "stat", "numstat", "json", "name_only", "name_status", "word_diff"])]
        ext_diff: bool,

        /// Colour output: auto, always, never
        #[arg(
            short = 'C',
            long,
            visible_alias = "C",
            value_enum,
            default_value = "auto"
        )]
        color: ColorChoice,
    },
    /// Copy a remote repository into a local directory
    Clone(crate::clone::Options),
    /// Switch branches, inspect a revision or restore paths after --
    Checkout {
        /// Restore our side of unresolved paths without staging them
        #[arg(long,conflicts_with_all=["theirs","branch","detach"])]
        ours: bool,
        /// Restore the incoming side of unresolved paths without staging them
        #[arg(long,conflicts_with_all=["branch","detach"])]
        theirs: bool,
        /// Create and switch to a new branch at the given revision (default HEAD)
        #[arg(short = 'b', long, visible_alias = "b", value_name = "NEW_BRANCH", conflicts_with_all = ["detach", "paths"])]
        branch: Option<String>,
        /// Detach HEAD even if the target is a branch (default HEAD)
        #[arg(short, long, visible_alias = "d", conflicts_with = "paths")]
        detach: bool,
        /// Branch or revision
        #[arg(required_unless_present_any = ["branch", "detach", "paths"])]
        target: Option<String>,
        /// Restore working files from the index or a revision without changing staging
        #[arg(last = true, value_name = "PATH")]
        paths: Vec<String>,
    },
    /// Remove tracked files from the index and working tree
    Rm(RmArgs),
    /// Authenticate with a server and save the account credentials
    Login {
        #[arg(short, long, visible_alias = "s", help = format!(
            "Server URL without /api/v1 (defaults to RUSTY_SERVER or {})",
            crate::auth::DEFAULT_SERVER
        ))]
        server: Option<String>,
        #[arg(long)]
        email: Option<String>,
        /// Read a single PAT from stdin; supply --email or RUSTY_EMAIL
        #[arg(long)]
        token_stdin: bool,
    },
    /// Remove the current saved account, a server's accounts, or all accounts
    Logout {
        #[arg(short, long)]
        server: Option<String>,
        #[arg(long, alias = "email")]
        account: Option<String>,
        #[arg(long,conflicts_with_all=["server","account"])]
        all: bool,
    },
    /// Verify the selected account with its server
    Whoami {
        #[arg(short, long)]
        server: Option<String>,
        #[arg(long, alias = "email")]
        account: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List and manage remote repositories
    Remote {
        #[arg(short, long, global = true)]
        verbose: bool,
        #[command(subcommand)]
        command: Option<RemoteCommands>,
    },
    /// Integrate another revision into the current branch or abort a merge
    Merge {
        #[command(flatten)]
        options: crate::merge::Options,
        #[arg(conflicts_with = "abort")]
        branch: Option<String>,

        #[arg(short, long, visible_alias = "a", conflicts_with_all=["no_ff","ff_only","squash","strategy","dry_run"])]
        abort: bool,

        /// Proceed with a strict semantic check even when the graph is unusable
        #[arg(short = 'm', long, visible_alias = "m")]
        allow_missing_graph: bool,

        /// Override the knowledge-graph merge pre-check policy
        #[arg(short, long, visible_alias = "s", value_enum)]
        semantic_check: Option<SemanticCheck>,
    },
    /// List, create, rename or delete local branches
    Branch(BranchArgs),
    /// Fetch and integrate an explicit source or the configured upstream
    Pull(crate::pull::Options),
    /// Check repository objects and references for corruption
    Fsck {
        /// Show objects that exist but are never directly referenced
        #[arg(short, long, visible_alias = "d")]
        dangling: bool,

        /// Print out objects that exist but are unreachable from any reference
        #[arg(short, long, visible_alias = "u")]
        unreachable: bool,

        /// Check connectivity of reachable objects without hashing blob payloads
        #[arg(short, long, visible_alias = "c")]
        connectivity_only: bool,

        /// Enable strict validation (check tree entry names, hash syntax, commit messages)
        #[arg(short, long, visible_alias = "s")]
        strict: bool,

        /// Write dangling objects into .rusty/lost-found/
        #[arg(short, long, visible_alias = "l")]
        lost_found: bool,

        /// Output diagnostic report in JSON format for automated tooling
        #[arg(short, long, visible_alias = "j")]
        json: bool,
    },
    /// Reset current HEAD, staging index, and/or working tree safely and explicitly
    Reset {
        /// Target commit, branch, or revision (e.g. HEAD, HEAD^, HEAD~2, main). Defaults to HEAD.
        target: Option<String>,

        /// Move the current branch reference (or HEAD if detached) to target commit
        #[arg(short = 'r', long, visible_alias = "r")]
        move_ref: bool,

        /// Update the staging index to match the target tree
        #[arg(short, long, visible_alias = "i")]
        index: bool,

        /// Update the working tree files to match the target blobs
        #[arg(short, long, visible_alias = "w")]
        worktree: bool,

        /// Compatibility alias: equivalent to --move-ref
        #[arg(short, long, visible_alias = "s")]
        soft: bool,

        /// Compatibility alias: equivalent to --move-ref --index
        #[arg(short, long, visible_alias = "m")]
        mixed: bool,

        /// Compatibility alias: equivalent to --move-ref --index --worktree
        #[arg(short = 'H', long, visible_alias = "H")]
        hard: bool,

        /// Preview planned changes and safety checks without mutating state
        #[arg(short = 'n', long, visible_alias = "n")]
        dry_run: bool,

        /// Emit the reset result as JSON; add --dry-run to preview
        #[arg(short, long, visible_alias = "j")]
        json: bool,

        /// Confirm execution without interactive prompt
        #[arg(short, long, visible_alias = "y")]
        yes: bool,

        /// Optional paths to limit index and/or worktree updates
        #[arg(last = true)]
        paths: Vec<String>,
    },
    /// Inspect or undo repository state changed by a previous operation
    Recover {
        #[command(subcommand)]
        command: RecoverCommands,
    },
    /// Inspect, query, or maintain the repository's knowledge graph
    Graph {
        #[command(subcommand)]
        command: GraphCommands,
    },
    /// Show which commit, author, and time last modified each line of a file
    Blame {
        /// File to annotate (required for JSON, incremental or redirected output)
        file: Option<String>,

        /// Revision to inspect (defaults to HEAD)
        #[arg(default_value = "HEAD")]
        rev: String,

        /// Restrict output to a 1-based line range: <start>,<end> or <start>,+<count>
        #[arg(short = 'L', long = "line-range", visible_alias = "L")]
        lines: Option<String>,

        /// Only follow the first parent on merge commits
        #[arg(short, long, visible_alias = "f")]
        first_parent: bool,

        /// Compact output (show short commit hash and line number only)
        #[arg(short, long, visible_alias = "s")]
        short: bool,

        /// Also show the commit message summary on each line
        #[arg(short = 'm', long, visible_alias = "m")]
        show_message: bool,

        /// Include uncommitted working-tree changes as '00000000 (Not Committed Yet)'
        #[arg(short, long, visible_alias = "w")]
        working_tree: bool,

        /// Ignore whitespace differences when tracing lines through history
        #[arg(long)]
        ignore_whitespace: bool,

        /// Also trace unchanged lines copied from other files in a parent commit
        #[arg(short = 'C', long)]
        find_copies: bool,

        /// Emit Git-style incremental blame blocks grouped by contiguous commit
        #[arg(long, conflicts_with_all = ["json", "short"])]
        incremental: bool,

        /// Output line annotations as JSON
        #[arg(short, long, visible_alias = "j")]
        json: bool,
    },
    /// Save and restore uncommitted changes
    Stash {
        /// Save only staged changes, keeping independent working edits
        #[arg(short='S',long,global=true,conflicts_with_all=["include_untracked","keep_index"])]
        staged: bool,
        /// Save non-ignored untracked files too
        #[arg(short = 'u', long, global = true)]
        include_untracked: bool,
        /// Leave staged changes in the index and working tree
        #[arg(short = 'k', long, global = true)]
        keep_index: bool,
        /// Optional message describing the stash
        #[arg(short, long, visible_alias = "m")]
        message: Option<String>,

        #[command(subcommand)]
        command: Option<StashCommands>,
    },
    /// Reapply commits on top of another base tip
    Rebase {
        /// Replay the branch graph, preserving merge parents
        #[arg(short='r',long,visible_alias="preserve-merges",conflicts_with_all=["interactive","abort","skip","continue_rebase"])]
        rebase_merges: bool,
        /// Save tracked changes and restore them after completion or abort
        #[arg(long,conflicts_with_all=["abort","skip","continue_rebase"])]
        autostash: bool,
        /// Edit a linear replay plan before changing the working tree
        #[arg(short, long, conflicts_with_all = ["abort", "skip", "continue_rebase"])]
        interactive: bool,
        /// Upstream branch or commit (prompts only in an interactive text terminal)
        upstream: Option<String>,

        /// Replay commits onto this base instead of <upstream>
        #[arg(short, long, visible_alias = "o")]
        onto: Option<String>,

        /// Continue an in-progress rebase after resolving conflicts
        #[arg(short = 'c', long = "continue", visible_alias = "c")]
        continue_rebase: bool,

        /// Skip the current conflicting commit and continue rebasing
        #[arg(short, long, visible_alias = "s")]
        skip: bool,

        /// Abort the in-progress rebase and restore the original branch and working tree
        #[arg(short, long, visible_alias = "a")]
        abort: bool,

        /// Preview the commits that would be replayed without modifying state
        #[arg(short = 'n', long, visible_alias = "n")]
        dry_run: bool,

        /// Emit the rebase result as JSON; add --dry-run to preview
        #[arg(short, long, visible_alias = "j")]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum GraphCommands {
    /// Create the graph store without touching VCS metadata
    Init,
    /// Verify graph records, indexes and committed coverage
    Verify {
        /// Emit JSON diagnostics, including on verification failure
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Save an independent verified graph backup
    Backup,
    /// Restore the verified backup or previous generation
    Recover {
        /// Verify the recovery source without replacing the active database
        #[arg(short = 'n', long, visible_alias = "preview")]
        dry_run: bool,
        /// Emit JSON diagnostics
        #[arg(short = 'j', long)]
        json: bool,
    },
    /// Replace the graph from committed HEAD, even if the old store cannot open
    Rebuild,
    /// Report whether the graph store exists and is usable
    Status {
        /// Print node, edge, and file counts by kind
        #[arg(short, long, visible_alias = "s")]
        stats: bool,
        /// Emit machine-readable JSON status
        #[arg(short, long, visible_alias = "j")]
        json: bool,
    },
    /// Index the working tree (default) or a committed revision
    Index {
        /// Index files on disk, including uncommitted changes
        #[arg(long, conflicts_with = "rev")]
        worktree: bool,
        /// Replace the active graph with this committed snapshot
        #[arg(long, visible_alias = "commit", conflicts_with = "no_ignore")]
        rev: Option<String>,
        /// Do not apply discovery ignore rules (like `kg index --no-ignore`)
        #[arg(short = 'i', long, visible_alias = "i")]
        no_ignore: bool,
    },
    /// Update files or recursively discover source files in directories
    Update {
        /// Bypass the content-hash gate
        #[arg(short, long, visible_alias = "f")]
        force: bool,
        #[command(flatten)]
        paths: GraphPaths,
    },
    /// Remove indexed files or directories from the graph, keeping files on disk
    Remove(GraphPaths),
    /// Apply an incremental hook update manually (default: sync the graph to HEAD)
    Hook {
        /// Synchronize from this commit's blobs (default: HEAD)
        #[arg(short, long, visible_alias = "c", conflicts_with_all = ["files", "stdin"])]
        commit: Option<String>,
        /// Explicit changed file, repository-relative (repeatable)
        #[arg(short, long = "file", visible_alias = "f")]
        files: Vec<String>,
        /// Read newline-separated changed paths from standard input
        #[arg(short, long, visible_alias = "s")]
        stdin: bool,
    },
    /// Query the knowledge graph
    Query {
        #[command(subcommand)]
        command: GraphQueryCommands,
    },
    /// Export the whole graph as JSON, DOT, Mermaid, Markdown, or compact text
    Export {
        /// Build an isolated graph from a revision instead of reading the active graph
        #[arg(long)]
        rev: Option<String>,
        /// Write atomically to a new file instead of stdout
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        /// Output format (default: json)
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphFormat>,
        /// Comma-separated edge kinds to include (for example calls,imports)
        #[arg(short, long, visible_alias = "e", value_delimiter = ',')]
        edges: Vec<String>,
        /// Maximum nodes to emit (default: no limit)
        #[arg(short = 'n', long, visible_alias = "n")]
        max_nodes: Option<usize>,
        /// Maximum edges to emit (default: no limit)
        #[arg(short = 'E', long, visible_alias = "E")]
        max_edges: Option<usize>,
    },
    /// Run a read-only Model Context Protocol server on stdio
    Mcp {
        /// Lower the per-response node cap
        #[arg(short = 'n', long, visible_alias = "n", default_value_t = 200)]
        max_nodes: usize,
        /// Default tool output format
        #[arg(short, long, visible_alias = "f", value_enum, default_value_t = GraphMcpFormat::Llm)]
        format: GraphMcpFormat,
    },
    /// Measure hook, query, export, rebuild, index, encoding, and parse-cache
    /// performance on an isolated synthetic fixture, or query latency and token
    /// usage across an existing repository with `--repo`
    Bench {
        /// Emit machine-readable JSON
        #[arg(short, long, visible_alias = "j")]
        json: bool,
        /// Benchmark this existing repository read-only instead of the synthetic fixture
        #[arg(long, value_name = "PATH")]
        repo: Option<PathBuf>,
        /// Measured samples per operation (default: 5)
        #[arg(long, default_value_t = 5)]
        iterations: usize,
        /// Number of synthetic source files in the fixture (default: 1000)
        #[arg(long, default_value_t = 1000)]
        files: usize,
        /// Functions per synthetic source file (default: 3)
        #[arg(long, default_value_t = 3)]
        functions: usize,
        /// Warmup samples per operation (default: 2)
        #[arg(long, default_value_t = 2)]
        warmup: usize,
        /// Files per atomic rebuild chunk for the chunked rebuild measurement
        #[arg(long, default_value_t = 64)]
        chunk_size: usize,
        /// Compare p95 latencies against a saved baseline report
        #[arg(long, value_name = "PATH")]
        baseline: Option<PathBuf>,
        /// Write the current report as a baseline JSON file
        #[arg(long, value_name = "PATH")]
        save_baseline: Option<PathBuf>,
        /// Maximum allowed p95 regression percentage before failing (default: 5)
        #[arg(long, default_value_t = 5.0)]
        max_regression_pct: f64,
        /// Document an allowed regression as `METRIC=REASON` (repeatable)
        #[arg(long, value_name = "METRIC=REASON")]
        waive: Vec<String>,
        /// Internal workload worker mode
        #[arg(long, hide = true)]
        worker: Option<String>,
        #[arg(long, hide = true)]
        worker_repo: Option<PathBuf>,
        #[arg(long, hide = true)]
        worker_store: Option<PathBuf>,
        #[arg(long, hide = true)]
        worker_base: Option<String>,
        #[arg(long, hide = true)]
        worker_ours: Option<String>,
        #[arg(long, hide = true)]
        worker_theirs: Option<String>,
        #[arg(long, hide = true)]
        worker_target: Option<String>,
    },
}

#[derive(Debug, clap::Args)]
pub struct GraphPaths {
    /// Preview selected paths and changes without writing the graph
    #[arg(short = 'n', long, visible_alias = "preview")]
    pub dry_run: bool,
    /// Emit a JSON change summary
    #[arg(short = 'j', long)]
    pub json: bool,
    /// Files or directories, relative to the current directory or absolute
    #[arg(required = true, value_name = "PATH")]
    pub files: Vec<String>,
}

/// Output formats shared by `rusty graph query` and `rusty graph export`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphFormat {
    Compact,
    Llm,
    Json,
    Mermaid,
    Dot,
    Markdown,
}

/// Formats accepted by short graph reports and MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphBriefFormat {
    Llm,
    Compact,
    Json,
}

pub type GraphMcpFormat = GraphBriefFormat;

/// Traversal direction for `rusty graph query neighborhood`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphDirection {
    Both,
    Callers,
    Callees,
}

/// Read-only query subcommands exposed by `rusty graph query`.
#[derive(Subcommand, Debug)]
pub enum GraphQueryCommands {
    /// Show one definition's location and signature
    Symbol {
        /// Symbol URI, qualified name, or unique name
        symbol: String,
        /// Select an exact URI from an ambiguous lookup
        #[arg(short, long, visible_alias = "p", conflicts_with_all=["language","module","file"])]
        pick: Option<String>,
        /// Match an indexed language, e.g. rust or python
        #[arg(long, visible_alias = "lang")]
        language: Option<String>,
        /// Match a repository-relative directory or module path without extension
        #[arg(long)]
        module: Option<String>,
        /// Match an exact repository-relative file path
        #[arg(long)]
        file: Option<String>,
        /// Return just one metadata field instead of the signature
        #[arg(long, value_parser = ["uri", "doc", "span"])]
        field: Option<String>,
        /// Compact or llm for one line; json for the complete symbol
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphBriefFormat>,
    },
    /// Show everything within k hops of a symbol
    Neighborhood {
        /// Show named paths or directed edges with declaration locations
        #[arg(long, value_parser = ["named"], conflicts_with = "format")]
        view: Option<String>,
        /// Symbol URI, qualified name, or unique name
        symbol: String,
        /// Maximum number of hops (hard cap 5)
        #[arg(short, long, visible_alias = "d", default_value_t = 2)]
        depth: usize,
        /// Traversal direction
        #[arg(short = 'D', long, visible_alias = "D", value_enum, default_value_t = GraphDirection::Both)]
        direction: GraphDirection,
        /// Comma-separated edge kinds (for example calls,imports,contains)
        #[arg(short, long, visible_alias = "e", value_delimiter = ',')]
        edges: Vec<String>,
        /// Maximum nodes to include
        #[arg(short = 'n', long, visible_alias = "n", default_value_t = 200)]
        max_nodes: usize,
        /// Output format (default: compact)
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphFormat>,
        /// Use this exact URI instead of resolving the positional symbol
        #[arg(short, long, visible_alias = "p")]
        pick: Option<String>,
        /// Expand every match of the symbol and union the results
        #[arg(short, long, visible_alias = "a")]
        all: bool,
    },
    /// List direct callers grouped by file (CALLS edges only)
    Callers {
        /// Symbol URI, qualified name, or unique name
        symbol: String,
        /// Show test names (default) or only their declaration locations
        #[arg(long, value_parser = ["named", "locations"], conflicts_with = "expand")]
        tests: Option<String>,
        /// Snapshot printed by --tests locations
        #[arg(long, requires = "expand")]
        snapshot: Option<String>,
        /// Expand a test declaration from that snapshot (repeatable)
        #[arg(long, value_name = "FILE:LINE", requires = "snapshot")]
        expand: Vec<String>,
        /// Select an exact URI from an ambiguous lookup
        #[arg(short, long, visible_alias = "p")]
        pick: Option<String>,
        /// Node limit including the root
        #[arg(short = 'n', long, visible_alias = "n")]
        max_nodes: Option<usize>,
        /// Grouped names and locations (compact) or structured JSON
        #[arg(short, long, value_parser = ["compact","json"], default_value="compact")]
        format: String,
    },
    /// Reverse dependencies of symbols or changes between repository snapshots
    Impact {
        /// Symbol URI, qualified name, or unique name
        #[arg(required_unless_present_any=["staged","commit","between"])]
        symbol: Option<String>,
        /// Compare HEAD with staged content, excluding working edits
        #[arg(long,conflicts_with_all=["symbol","additional","commit","between","pick","all"])]
        staged: bool,
        /// Compare a commit with its first parent (empty tree for a root)
        #[arg(long,value_name="REV",conflicts_with_all=["symbol","additional","between","pick","all"])]
        commit: Option<String>,
        /// Compare two revision trees directly
        #[arg(long,num_args=2,value_names=["BASE","TIP"],conflicts_with_all=["symbol","additional","pick","all"])]
        between: Vec<String>,
        /// Additional explicit roots for a merged impact report
        #[arg(conflicts_with_all = ["pick", "all"])]
        additional: Vec<String>,
        /// Group direct and indirect dependents by file
        #[arg(long, value_parser = ["named"], conflicts_with = "format")]
        view: Option<String>,
        /// Include risk and reasons in the named view
        #[arg(long, requires = "view")]
        risk: bool,
        /// Maximum reverse hops (defaults to `kg.max_impact_depth`)
        #[arg(short, long, visible_alias = "d")]
        depth: Option<usize>,
        /// Maximum dependents (defaults to `kg.max_impact_nodes`)
        #[arg(short = 'n', long, visible_alias = "n")]
        max_nodes: Option<usize>,
        /// Include Contains / MemberOf edges in reverse traversal
        #[arg(short = 's', long, visible_alias = "s")]
        include_structural: bool,
        /// Output format (default: compact; dot and mermaid require symbol roots)
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphFormat>,
        /// Use this exact URI instead of resolving the positional symbol
        #[arg(short, long, visible_alias = "p")]
        pick: Option<String>,
        /// Expand every match of the symbol and union the results
        #[arg(short, long, visible_alias = "a")]
        all: bool,
    },
    /// Summarize languages, modules, core types, and entrypoints
    Overview {
        /// Inventory lists only language counts and executable entrypoints
        #[arg(long, default_value = "full", value_parser = ["full", "inventory"])]
        view: String,
        /// Inventory entrypoints per page (1-200)
        #[arg(long, default_value_t = 50)]
        max_entries: usize,
        /// Skip this many inventory entrypoints
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// Maximum modules to list (hard cap 200)
        #[arg(short, long, visible_alias = "m", default_value_t = 20)]
        max_modules: usize,
        /// Full: markdown (default), compact, llm, json, mermaid, dot.
        /// Inventory: compact (default), llm, json.
        #[arg(
            short,
            long,
            visible_alias = "f",
            value_enum,
            hide_possible_values = true
        )]
        format: Option<GraphFormat>,
    },
    /// Find the shortest call path between two symbols
    Callchain {
        /// Include only these repository-relative directories or modules (repeatable)
        #[arg(long = "module", value_name = "MODULE")]
        modules: Vec<String>,
        /// Exclude file paths or directory subtrees during traversal (repeatable)
        #[arg(long = "exclude", visible_alias = "exclude-path", value_name = "PATH")]
        exclude: Vec<String>,
        /// Show ordered names and declaration lines
        #[arg(long, value_parser = ["named"], conflicts_with = "format")]
        view: Option<String>,
        /// Starting symbol
        #[arg(short = 'F', long, visible_alias = "F")]
        from: String,
        /// Target symbol
        #[arg(short, long, visible_alias = "t")]
        to: String,
        /// Maximum hops (hard cap 32)
        #[arg(short = 'd', long, visible_alias = "d", default_value_t = 8)]
        max_depth: usize,
        /// Maximum shortest paths to return (hard cap 5)
        #[arg(short = 'p', long, visible_alias = "p", default_value_t = 1)]
        max_paths: usize,
        /// Output format (default: compact)
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphFormat>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RecoverCommands {
    /// Recover an interrupted VCS operation without undoing a completed reset
    Operation,
    /// Inspect or restore the ref, index, and worktree changed by a completed reset
    Reset {
        /// List recorded resets and their recovery state
        #[arg(
            long,
            conflicts_with_all = ["yes", "dry_run", "operation", "index", "worktree", "hard"]
        )]
        list: bool,

        /// Select a specific reset operation by ID
        #[arg(long, conflicts_with = "list")]
        operation: Option<String>,

        /// Also restore the index to its pre-reset snapshot
        #[arg(short, long)]
        index: bool,

        /// Also restore the working tree to its pre-reset snapshot
        #[arg(short, long)]
        worktree: bool,

        /// Restore the ref, index, and working tree to their pre-reset state
        #[arg(long, conflicts_with_all = ["index", "worktree"])]
        hard: bool,

        /// Preview the recovery without changing state
        #[arg(short = 'n', long, visible_alias = "n")]
        dry_run: bool,

        /// Emit recovery results as JSON; add --dry-run to preview
        #[arg(short, long, visible_alias = "j")]
        json: bool,

        /// Confirm restoration without interactive prompt
        #[arg(short, long, visible_alias = "y")]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum StashCommands {
    /// Create a branch at the stash base and restore the saved changes
    Branch { name: String, stash: Option<String> },
    /// Save current changes (same as `rusty stash`)
    Push {
        /// Restrict the stash to files or directories
        paths: Vec<String>,
        /// Optional message describing the stash
        #[arg(short, long, visible_alias = "m")]
        message: Option<String>,
    },
    /// Show all saved stashes
    List,
    /// Restore and remove the latest stash
    Pop {
        /// Stash to restore (defaults to stash@{0})
        stash: Option<String>,
    },
    /// Restore a stash but keep it in the stash list
    Apply {
        /// Stash to apply (defaults to stash@{0})
        stash: Option<String>,
    },
    /// Delete the latest stash (or a specific stash entry)
    Drop {
        /// Stash to delete (defaults to stash@{0})
        stash: Option<String>,
    },
    /// Delete all stash entries
    Clear,
    /// Show a summary or patch of the latest stash
    Show {
        /// Show the actual code differences
        #[arg(short, long, visible_alias = "p")]
        patch: bool,
        /// Stash to show (defaults to stash@{0})
        stash: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RemoteCommands {
    /// List configured remotes
    List,
    /// Add a named remote URL
    Add { name: String, url: String },
    /// Remove a remote, its tracking refs and related upstreams
    #[command(alias = "rm")]
    Remove { name: String },
    /// Rename a remote and migrate its tracking refs and upstreams
    Rename { name: String, new: String },
    /// Update the URL of an existing remote
    SetUrl { name: String, url: String },
    /// Print the configured URL for a remote
    GetUrl { name: String },
    /// Show the URL and locally cached remote branches
    Show { name: String },
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::{Command, CommandFactory};

    fn assert_descriptions(cmd: &Command, path: &str) {
        for sub in cmd.get_subcommands() {
            if sub.get_name() == "help" {
                continue;
            }
            let full = if path.is_empty() {
                sub.get_name().to_string()
            } else {
                format!("{path} {}", sub.get_name())
            };
            assert!(
                sub.get_about()
                    .is_some_and(|text| !text.to_string().trim().is_empty()),
                "Missing description for {full}"
            );
            assert_descriptions(sub, &full);
        }
    }

    #[test]
    fn all_subcommands_have_consistent_flags() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_top_level_command_has_a_description() {
        assert_descriptions(&Cli::command(), "");
    }
}
