use clap::{Parser, Subcommand};

use crate::codegraph::SemanticCheck;
use crate::diff::differ::DiffAlgorithm;
use crate::diff::renderer::{ColorChoice, DiffFormat};

#[derive(Parser, Debug)]
#[command(name = "rusty")]
#[command(version)]
#[command(about = "A content-addressed, crash-safe VCS with a code knowledge graph")]
pub struct Cli {
    /// Disable knowledge-graph updates for this invocation
    #[arg(long, global = true)]
    pub no_graph: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Launch interactive Terminal UI dashboard
    Tui,
    Init,
    HashObject {
        file: String,
    },
    Add {
        file: String,

        /// Add ignored files anyway
        #[arg(short, long)]
        force: bool,
    },
    Status {
        /// Also list ignored paths and tracked files that match ignore rules
        #[arg(long)]
        ignored: bool,
    },
    /// Show which ignore rule matches a path (exit 0 when any path is ignored)
    CheckIgnore {
        /// Show the source file and pattern
        #[arg(short, long)]
        verbose: bool,

        #[arg(required = true)]
        paths: Vec<String>,
    },
    WriteTree,
    Commit {
        #[arg(short, long)]
        message: String,
    },
    Log,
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
        #[arg(long)]
        cached: bool,

        /// Only show changes for these paths (repeatable)
        #[arg(last = true)]
        pathspec: Vec<String>,

        /// Diff algorithm: myers, patience, histogram, minimal, auto
        #[arg(
            long,
            visible_alias = "diff-algorithm",
            value_enum,
            default_value = "myers"
        )]
        algorithm: DiffAlgorithm,

        /// Number of context lines to show around each hunk
        #[arg(long, short = 'u', default_value = "3")]
        context: usize,

        /// Detect renames between added and deleted files
        #[arg(long)]
        find_renames: bool,

        /// Similarity threshold for rename detection (0-100)
        #[arg(long, default_value = "50")]
        rename_similarity: u8,

        /// Produce a minimal diff (slower)
        #[arg(long)]
        minimal: bool,

        /// Ignore changes in whitespace when comparing lines
        #[arg(long)]
        ignore_whitespace: bool,

        /// Annotate changed definitions and caller impact (knowledge graph)
        #[arg(long)]
        semantic: bool,

        /// Output format: unified, side-by-side, json, stat, numstat
        /// (default: unified)
        #[arg(long, value_enum, conflicts_with_all = ["stat", "numstat", "json"])]
        format: Option<DiffFormat>,

        /// Show a diffstat summary (shorthand for `--format stat`)
        #[arg(long, conflicts_with_all = ["format", "numstat", "json"])]
        stat: bool,

        /// Show added/deleted counts per file (shorthand for `--format numstat`)
        #[arg(long, conflicts_with_all = ["format", "stat", "json"])]
        numstat: bool,

        /// Emit the diff as JSON with a stable schema (shorthand for `--format json`)
        #[arg(long, conflicts_with_all = ["format", "stat", "numstat"])]
        json: bool,

        /// Colour output: auto, always, never
        #[arg(long, value_enum, default_value = "auto")]
        color: ColorChoice,
    },
    Clone {
        url: String,
        directory: Option<String>,
    },
    Checkout {
        branch: String,
    },
    Rm {
        #[arg(long)]
        cached: bool,

        /// Remove matching paths recursively (index only)
        #[arg(short, long)]
        recursive: bool,

        path: String,
    },
    Login {
        #[arg(short, long)]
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

        #[arg(long)]
        abort: bool,

        /// Proceed with a strict semantic check even when the graph is unusable
        #[arg(long)]
        allow_missing_graph: bool,

        /// Override the knowledge-graph merge pre-check policy
        #[arg(long, value_enum)]
        semantic_check: Option<SemanticCheck>,
    },
    Branch {
        name: Option<String>,

        #[arg(short, long)]
        remote: bool,

        #[arg(short, long)]
        all: bool,
    },
    Pull,
    Fsck {
        /// Show objects that exist but are never directly referenced
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        dangling: bool,

        /// Print out objects that exist but are unreachable from any reference
        #[arg(long)]
        unreachable: bool,

        /// Check connectivity of reachable objects without hashing blob payloads
        #[arg(long)]
        connectivity_only: bool,

        /// Enable strict validation (check tree entry names, hash syntax, commit messages)
        #[arg(long)]
        strict: bool,

        /// Write dangling objects into .rusty/lost-found/
        #[arg(long)]
        lost_found: bool,

        /// Output diagnostic report in JSON format for automated tooling
        #[arg(long)]
        json: bool,
    },
    /// Reset current HEAD, staging index, and/or working tree safely and explicitly
    Reset {
        /// Target commit, branch, or revision (e.g. HEAD, HEAD^, HEAD~2, main). Defaults to HEAD.
        target: Option<String>,

        /// Move the current branch reference (or HEAD if detached) to target commit
        #[arg(long)]
        move_ref: bool,

        /// Update the staging index to match the target tree
        #[arg(long)]
        index: bool,

        /// Update the working tree files to match the target blobs
        #[arg(long)]
        worktree: bool,

        /// Compatibility alias: equivalent to --move-ref
        #[arg(long)]
        soft: bool,

        /// Compatibility alias: equivalent to --move-ref --index
        #[arg(long)]
        mixed: bool,

        /// Compatibility alias: equivalent to --move-ref --index --worktree
        #[arg(long)]
        hard: bool,

        /// Preview planned changes and safety checks without mutating state
        #[arg(long)]
        dry_run: bool,

        /// Output the plan in machine-readable JSON format
        #[arg(long)]
        json: bool,

        /// Confirm execution without interactive prompt
        #[arg(short, long)]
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
        #[arg(short = 'L', long = "line-range")]
        lines: Option<String>,

        /// Only follow the first parent on merge commits
        #[arg(long)]
        first_parent: bool,

        /// Compact output (show short commit hash and line number only)
        #[arg(short = 's', long)]
        short: bool,

        /// Also show the commit message summary on each line
        #[arg(long)]
        show_message: bool,

        /// Include uncommitted working-tree changes as '00000000 (Not Committed Yet)'
        #[arg(long)]
        working_tree: bool,

        /// Output line annotations as JSON
        #[arg(long)]
        json: bool,
    },
    /// Save and restore uncommitted changes
    Stash {
        /// Optional message describing the stash
        #[arg(short, long)]
        message: Option<String>,

        #[command(subcommand)]
        command: Option<StashCommands>,
    },
    /// Reapply commits on top of another base tip
    Rebase {
        /// Upstream branch or commit to rebase onto (prompts interactively if omitted)
        upstream: Option<String>,

        /// Replay commits onto this base instead of <upstream>
        #[arg(long)]
        onto: Option<String>,

        /// Continue an in-progress rebase after resolving conflicts
        #[arg(long = "continue")]
        continue_rebase: bool,

        /// Skip the current conflicting commit and continue rebasing
        #[arg(long)]
        skip: bool,

        /// Abort the in-progress rebase and restore the original branch and working tree
        #[arg(long)]
        abort: bool,

        /// Preview the commits that would be replayed without modifying state
        #[arg(long)]
        dry_run: bool,

        /// Output rebase plan or result as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum GraphCommands {
    /// Create the graph store without touching VCS metadata
    Init,
    /// Report whether the graph store exists and is usable
    Status {
        /// Print node, edge, and file counts by kind
        #[arg(long)]
        stats: bool,
        /// Emit machine-readable JSON status
        #[arg(long)]
        json: bool,
    },
    /// Rebuild the graph from the current working tree
    Index {
        /// Do not apply discovery ignore rules (like `kg index --no-ignore`)
        #[arg(long)]
        no_ignore: bool,
    },
    /// Incrementally update one or more files
    Update {
        /// Bypass the content-hash gate
        #[arg(long)]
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
        /// Commit hash to record as the last indexed commit (default: HEAD)
        #[arg(long)]
        commit: Option<String>,
        /// Explicit changed file, repository-relative (repeatable)
        #[arg(long = "file")]
        files: Vec<String>,
        /// Read newline-separated changed paths from standard input
        #[arg(long)]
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
        #[arg(long, value_enum)]
        format: Option<GraphFormat>,
        /// Comma-separated edge kinds to include (for example calls,imports)
        #[arg(long, value_delimiter = ',')]
        edges: Vec<String>,
        /// Maximum nodes to emit (default: no limit)
        #[arg(long)]
        max_nodes: Option<usize>,
        /// Maximum edges to emit (default: no limit)
        #[arg(long)]
        max_edges: Option<usize>,
    },
    /// Run a read-only Model Context Protocol server on stdio
    Mcp {
        /// Lower the per-response node cap
        #[arg(long, default_value_t = 200)]
        max_nodes: usize,
        /// Default tool output format
        #[arg(long, value_enum, default_value_t = GraphMcpFormat::Llm)]
        format: GraphMcpFormat,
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
    /// Show everything within k hops of a symbol
    Neighborhood {
        /// Symbol URI, qualified name, or unique name
        symbol: String,
        /// Maximum number of hops (hard cap 5)
        #[arg(long, default_value_t = 2)]
        depth: usize,
        /// Traversal direction
        #[arg(long, value_enum, default_value_t = GraphDirection::Both)]
        direction: GraphDirection,
        /// Comma-separated edge kinds (for example calls,imports,contains)
        #[arg(long, value_delimiter = ',')]
        edges: Vec<String>,
        /// Maximum nodes to include
        #[arg(long, default_value_t = 200)]
        max_nodes: usize,
        /// Output format (default: compact)
        #[arg(long, value_enum)]
        format: Option<GraphFormat>,
        /// Use this exact URI instead of resolving the positional symbol
        #[arg(long)]
        pick: Option<String>,
        /// Expand every match of the symbol and union the results
        #[arg(long)]
        all: bool,
    },
    /// Reverse dependency report with an explainable risk level
    Impact {
        /// Symbol URI, qualified name, or unique name
        symbol: String,
        /// Maximum reverse hops (defaults to `kg.max_impact_depth`)
        #[arg(long)]
        depth: Option<usize>,
        /// Maximum dependents (defaults to `kg.max_impact_nodes`)
        #[arg(long)]
        max_nodes: Option<usize>,
        /// Include Contains / MemberOf edges in reverse traversal
        #[arg(long)]
        include_structural: bool,
        /// Output format (default: compact)
        #[arg(long, value_enum)]
        format: Option<GraphFormat>,
        /// Use this exact URI instead of resolving the positional symbol
        #[arg(long)]
        pick: Option<String>,
        /// Expand every match of the symbol and union the results
        #[arg(long)]
        all: bool,
    },
    /// Summarize languages, modules, core types, and entrypoints
    Overview {
        /// Maximum modules to list (hard cap 200)
        #[arg(long, default_value_t = 20)]
        max_modules: usize,
        /// Output format (default: markdown)
        #[arg(long, value_enum)]
        format: Option<GraphFormat>,
    },
    /// Find the shortest call path between two symbols
    Callchain {
        /// Starting symbol
        #[arg(long)]
        from: String,
        /// Target symbol
        #[arg(long)]
        to: String,
        /// Maximum hops (hard cap 32)
        #[arg(long, default_value_t = 8)]
        max_depth: usize,
        /// Maximum shortest paths to return (hard cap 5)
        #[arg(long, default_value_t = 1)]
        max_paths: usize,
        /// Output format (default: compact)
        #[arg(long, value_enum)]
        format: Option<GraphFormat>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RecoverCommands {
    /// Inspect or restore the ref moved by the most recent completed reset
    Reset {
        /// Preview the recovery without changing the ref
        #[arg(long)]
        dry_run: bool,

        /// Output the recovery preview in machine-readable JSON format
        #[arg(long)]
        json: bool,

        /// Confirm restoration without interactive prompt
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum StashCommands {
    /// Save current changes (same as `rusty stash`)
    Push {
        /// Optional message describing the stash
        #[arg(short, long)]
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
        #[arg(short = 'p', long = "patch")]
        patch: bool,
        /// Stash to show (defaults to stash@{0})
        stash: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RemoteCommands {
    Add { name: String, url: String },
}
