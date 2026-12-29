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
#[group(required = true, multiple = false)]
pub struct ReplayArgs {
    pub revision: Option<String>,
    /// Commit the staged resolution
    #[arg(long = "continue")]
    pub resume: bool,
    /// Cancel the pending operation
    #[arg(long)]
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
        #[arg(required_unless_present_any = ["create", "detach"])]
        target: Option<String>,
    },
    /// List, create or delete lightweight or annotated tags
    Tag {
        #[arg(short, long, requires = "name", conflicts_with = "revision")]
        delete: bool,
        /// Create an annotated tag with a message
        #[arg(short, long, requires = "message")]
        annotate: bool,
        /// Tag message (implies --annotate)
        #[arg(short, long, requires = "name", conflicts_with = "delete")]
        message: Option<String>,
        /// List tags with the first line of each annotation
        #[arg(short = 'n', long, conflicts_with = "name")]
        notes: bool,
        name: Option<String>,
        revision: Option<String>,
    },
    /// Read, list, set or remove a repository setting
    Config(ConfigArgs),
    /// Show a commit or print a file at REV:path
    Show {
        #[arg(default_value = "HEAD")]
        object: String,
    },
    /// Search tracked text files for a literal string
    Grep {
        #[arg(short = 'n', long)]
        line_number: bool,
        #[arg(short = 'i', long)]
        ignore_case: bool,
        #[arg(long)]
        cached: bool,
        pattern: String,
    },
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
    /// Apply the changes of one non-merge commit
    CherryPick(ReplayArgs),
    /// Commit the inverse of a non-merge commit
    Revert {
        #[arg(required_unless_present_any = ["resume", "abort"])]
        revision: Option<String>,
        /// Commit the staged resolution
        #[arg(long = "continue", conflicts_with_all = ["revision", "abort"])]
        resume: bool,
        /// Cancel the pending revert
        #[arg(long, conflicts_with = "revision")]
        abort: bool,
    },
    /// Inspect recorded branch and HEAD changes
    Reflog,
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
        #[arg(value_parser=["start","good","bad","reset","log"])]
        action: String,
        revision: Option<String>,
        good: Option<String>,
    },
    /// Launch interactive Terminal UI dashboard
    Tui,
    Init {
        #[arg(short = 'b', long, default_value = "main")]
        initial_branch: String,
        #[arg(long)]
        bare: bool,
        #[arg(default_value = ".")]
        directory: std::path::PathBuf,
    },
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
    WriteTree {
        #[arg(long, visible_alias = "subtree")]
        prefix: Option<String>,
    },
    Commit(CommitArgs),
    /// Show commit history (plain log previews five commits)
    Log(LogArgs),
    Push,
    Fetch,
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
    Clone {
        url: String,
        directory: Option<String>,
    },
    /// Switch branches, inspect a revision or restore paths after --
    Checkout {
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
    Login {
        #[arg(short, long, visible_alias = "s")]
        server: Option<String>,
    },
    Logout,
    Whoami,
    Remote {
        #[command(subcommand)]
        command: RemoteCommands,
    },
    Merge {
        branch: Option<String>,

        #[arg(short, long, visible_alias = "a")]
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
    Pull,
    Fsck {
        /// Show objects that exist but are never directly referenced
        #[arg(short, long, visible_alias = "d", default_value_t = true, action = clap::ArgAction::Set)]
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

        /// Output the plan in machine-readable JSON format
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
        /// Path to the file to annotate (prompts interactively if omitted)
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

        /// Output line annotations as JSON
        #[arg(short, long, visible_alias = "j")]
        json: bool,
    },
    /// Save and restore uncommitted changes
    Stash {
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
        /// Edit a linear replay plan before changing the working tree
        #[arg(short, long, conflicts_with_all = ["abort", "skip", "continue_rebase"])]
        interactive: bool,
        /// Upstream branch or commit to rebase onto (prompts interactively if omitted)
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

        /// Output rebase plan or result as JSON
        #[arg(short, long, visible_alias = "j")]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum GraphCommands {
    /// Create the graph store without touching VCS metadata
    Init,
    /// Verify graph records, indexes and committed coverage
    Verify,
    /// Save an independent verified graph backup
    Backup,
    /// Restore the verified backup or previous generation
    Recover,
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
    /// Rebuild the graph from the current working tree
    Index {
        /// Do not apply discovery ignore rules (like `kg index --no-ignore`)
        #[arg(short = 'i', long, visible_alias = "i")]
        no_ignore: bool,
    },
    /// Incrementally update one or more files
    Update {
        /// Bypass the content-hash gate
        #[arg(short, long, visible_alias = "f")]
        force: bool,
        /// Files to update, relative to the current directory or absolute
        #[arg(required = true)]
        files: Vec<String>,
    },
    /// Remove one or more files from the graph
    Remove {
        /// Files to remove, relative to the current directory or absolute
        #[arg(required = true)]
        files: Vec<String>,
    },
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

/// Formats accepted by `rusty graph mcp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphMcpFormat {
    Llm,
    Compact,
    Json,
}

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
        #[arg(short, long, visible_alias = "p")]
        pick: Option<String>,
        /// Return just one metadata field instead of the signature
        #[arg(long, value_parser = ["uri", "doc", "span"])]
        field: Option<String>,
        /// Compact or llm for one line; json for the complete symbol
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphFormat>,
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
    },
    /// Reverse dependency report for one or more symbols
    Impact {
        /// Symbol URI, qualified name, or unique name
        symbol: String,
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
        /// Output format (default: markdown for full, compact for inventory)
        #[arg(short, long, visible_alias = "f", value_enum)]
        format: Option<GraphFormat>,
    },
    /// Find the shortest call path between two symbols
    Callchain {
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
    /// Inspect or restore the ref moved by the most recent completed reset
    Reset {
        /// Preview the recovery without changing the ref
        #[arg(short = 'n', long, visible_alias = "n")]
        dry_run: bool,

        /// Output the recovery preview in machine-readable JSON format
        #[arg(short, long, visible_alias = "j")]
        json: bool,

        /// Confirm restoration without interactive prompt
        #[arg(short, long, visible_alias = "y")]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum StashCommands {
    /// Save current changes (same as `rusty stash`)
    Push {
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
    Add { name: String, url: String },
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::CommandFactory;

    #[test]
    fn all_subcommands_have_consistent_flags() {
        Cli::command().debug_assert();
    }
}
