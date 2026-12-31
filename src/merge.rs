use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

use crate::codegraph;
use crate::commit::get_commit;
use crate::index::Index;
use crate::path_check::safe_join;
use crate::repository::{Files, get_head_commit, snapshot};
use crate::state::transaction::Transaction;
use crate::state::worktree::check_destinations;
use crate::tree::{load_tree_entries, load_tree_files};
pub(crate) mod text;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, clap::ValueEnum, PartialEq, Eq)]
pub enum Strategy {
    #[default]
    ThreeWay,
    /// Record the incoming parent while retaining our entire tree
    Ours,
}

#[derive(Default, Debug, clap::Args)]
pub struct Options {
    /// Prepare a two-parent merge even when fast-forwarding is possible
    #[arg(long,conflicts_with_all=["ff_only","squash"])]
    pub(crate) no_ff: bool,
    /// Refuse divergent histories
    #[arg(long,conflicts_with_all=["squash","strategy"])]
    pub(crate) ff_only: bool,
    /// Stage the combined result for a single-parent commit
    #[arg(long, conflicts_with = "strategy")]
    pub(crate) squash: bool,
    /// Show changes and conflicts without writing objects, refs or files
    #[arg(short = 'n', long, visible_alias = "preview")]
    pub(crate) dry_run: bool,
    #[arg(long, value_enum)]
    pub(crate) strategy: Option<Strategy>,
}

// ============================================================================
// MERGE STATE TYPES
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MergeConflictKind {
    BothModified,
    ModifyDelete,
    DeleteModify,
    AddAdd,
}

impl std::fmt::Display for MergeConflictKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MergeConflictKind::BothModified => write!(f, "both_modified"),
            MergeConflictKind::ModifyDelete => write!(f, "modify_delete"),
            MergeConflictKind::DeleteModify => write!(f, "delete_modify"),
            MergeConflictKind::AddAdd => write!(f, "add_add"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeConflict {
    pub path: String,
    pub kind: MergeConflictKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostash: Option<String>,
    #[serde(default)]
    pub squash: bool,
    #[serde(default)]
    pub strategy: Option<Strategy>,
    pub merge_head: String,
    pub conflicts: Vec<MergeConflict>,
    /// Retain the original text conflicts across `add`, including re-staging.
    /// Older pauses only recorded conflicts that were still unresolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_conflicts: Option<Vec<MergeConflict>>,
}

impl MergeState {
    pub fn load(repo_path: &Path) -> Result<Option<Self>> {
        let state_path = safe_join(repo_path, "MERGE_STATE")?;

        if !state_path.try_exists()? {
            return Ok(None);
        }

        let data = fs::read_to_string(&state_path)?;
        let state: MergeState = serde_json::from_str(&data).context("Invalid MERGE_STATE file")?;
        crate::path_check::validate_object_hash(&state.merge_head)?;
        for conflict in state
            .conflicts
            .iter()
            .chain(state.text_conflicts.iter().flatten())
        {
            crate::path_check::validate_worktree_path(&conflict.path)?;
        }

        Ok(Some(state))
    }

    #[cfg(test)]
    pub fn save(&self, repo_path: &Path) -> Result<()> {
        let state_path = repo_path.join("MERGE_STATE");
        let data = serde_json::to_string_pretty(self)?;

        crate::state::index::write_bytes_atomic(&state_path, data.as_bytes())?;

        Ok(())
    }

    #[cfg(test)]
    pub fn remove(repo_path: &Path) -> Result<()> {
        let state_path = repo_path.join("MERGE_STATE");

        if state_path.exists() {
            fs::remove_file(&state_path)?;
        }

        Ok(())
    }

    pub fn has_unresolved_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }

    pub fn resolve_path(&mut self, path: &str) {
        self.conflicts.retain(|c| c.path != path);
    }

    pub fn stage_path(&mut self, repo: &Path, path: &str, index: &Index) -> Result<()> {
        let original = self.text_conflicts.as_ref().unwrap_or(&self.conflicts);
        if let Some(conflict) = original.iter().find(|c| c.path == path)
            && staged_markers(repo, index, path)?
        {
            if !self.conflicts.iter().any(|c| c.path == path) {
                self.conflicts.push(conflict.clone());
            }
            eprintln!("Conflict markers still staged in '{path}'; leaving it unresolved.");
        } else {
            self.resolve_path(path);
        }
        Ok(())
    }

    /// Check the exact snapshot the caller will pass to write_index_tree.
    pub fn validate_resolution(&self, repo: &Path, index: &Index) -> Result<()> {
        let legacy;
        let paths = if let Some(original) = &self.text_conflicts {
            original
        } else if let Some(rebase) = crate::rebase::RebaseState::load(repo)? {
            legacy = rebase.conflicts;
            &legacy
        } else {
            let head = get_head_commit(repo)?.context("Missing merge HEAD")?;
            let plan = pending_merge(repo, &head, &snapshot(repo, &head)?, self)?;
            legacy = plan.text_conflicts();
            &legacy
        };
        for conflict in paths {
            anyhow::ensure!(
                !staged_markers(repo, index, &conflict.path)?,
                "Conflict markers still staged in '{}'. Resolve them and run 'rusty add' again.",
                conflict.path
            );
        }
        Ok(())
    }
}

fn staged_markers(repo: &Path, index: &Index, path: &str) -> Result<bool> {
    let Some(entry) = index.entries.get(path) else {
        return Ok(false); // A staged deletion is a valid resolution.
    };
    let bytes = crate::state::worktree::read_blob(repo, &entry.blob_hash)?;
    if crate::diff::binary::is_binary(&bytes) {
        return Ok(false);
    }
    Ok(std::str::from_utf8(&bytes)?.lines().any(|line| {
        matches!(line, "<<<<<<<" | ">>>>>>>")
            || line.starts_with("<<<<<<< ")
            || line.starts_with(">>>>>>> ")
    }))
}

// ============================================================================
// MERGE PLAN
// ============================================================================

pub(crate) struct MergePlan {
    pub files: Files,
    pub conflicts: Vec<MergeConflict>,
    pub markers: BTreeMap<String, Vec<u8>>,
}

impl MergePlan {
    fn preview(&self, ours: &Files) {
        for path in crate::codegraph::changed_paths(ours, &self.files, &[]) {
            if self.conflicts.iter().any(|c| c.path == path) {
                println!("CONFLICT: {path}");
            } else if ours.get(&path) != self.files.get(&path) {
                println!("Would update {path}");
            }
        }
        println!("{} conflict(s) predicted", self.conflicts.len());
    }

    fn resolve_text(
        &mut self,
        p: &Path,
        base: &Files,
        ours: &Files,
        theirs: &Files,
        preview: bool,
    ) -> Result<()> {
        for conflict in std::mem::take(&mut self.conflicts) {
            let path = &conflict.path;
            if let (Some(b), Some(o), Some(t)) = (base.get(path), ours.get(path), theirs.get(path))
            {
                let read = |e: &crate::index::IndexEntry| {
                    crate::state::worktree::read_blob(p, &e.blob_hash)
                };
                if let Some((merged, has_conflict)) =
                    text::merge(&read(b)?, &read(o)?, &read(t)?, "ours", "theirs")
                {
                    if has_conflict {
                        self.markers.insert(path.clone(), merged.into_bytes());
                        self.conflicts.push(conflict);
                        continue;
                    }
                    let bytes = merged.as_bytes();
                    let blob_hash = if preview {
                        crate::objects::hash_bytes(bytes)
                    } else {
                        crate::objects::publish(p, "blobs", bytes)?
                    };
                    self.files.insert(
                        path.clone(),
                        crate::index::IndexEntry {
                            blob_hash,
                            executable: o.merge_mode(b, t),
                        },
                    );
                    continue;
                }
            }
            self.conflicts.push(conflict);
        }
        Ok(())
    }
    fn text_conflicts(&self) -> Vec<MergeConflict> {
        self.conflicts
            .iter()
            .filter(|c| self.markers.contains_key(&c.path))
            .cloned()
            .collect()
    }

    /// Reconstruct the provisional index and generated text from immutable
    /// inputs, even after `add` has cleared the list of unresolved paths.
    fn prepare_conflicts(&mut self, repo: &Path, ours: &Files, theirs: &Files) -> Result<()> {
        for conflict in &self.conflicts {
            let path = &conflict.path;
            let hash = ours
                .get(path)
                .or_else(|| theirs.get(path))
                .context("Missing conflict blob")?;
            self.files.insert(path.clone(), hash.clone());
            if self.markers.contains_key(path) {
                continue;
            }
            if let (Some(a), Some(b)) = (ours.get(path), theirs.get(path)) {
                let a = crate::state::worktree::read_blob(repo, &a.blob_hash)?;
                let b = crate::state::worktree::read_blob(repo, &b.blob_hash)?;
                if !is_binary(&a) && !is_binary(&b) {
                    let content = format!(
                        "<<<<<<< ours\n{}\n=======\n{}\n>>>>>>> theirs\n",
                        String::from_utf8_lossy(&a),
                        String::from_utf8_lossy(&b)
                    );
                    self.markers.insert(path.clone(), content.into_bytes());
                }
            }
        }
        Ok(())
    }

    pub fn apply(
        self,
        repo: &Path,
        tx: &mut Transaction<'_>,
        merge_head: String,
    ) -> Result<(Index, MergeState)> {
        check_destinations(repo, self.files.keys())?;
        let index = tx.tree(&self.files)?;
        Ok((index, self.finish(tx, merge_head)))
    }

    fn finish(self, tx: &mut Transaction<'_>, merge_head: String) -> MergeState {
        let state = MergeState {
            autostash: None,
            squash: false,
            strategy: None,
            merge_head,
            text_conflicts: Some(self.text_conflicts()),
            conflicts: self.conflicts,
        };
        for (path, bytes) in self.markers {
            tx.bytes(&path, bytes);
        }
        state
    }
}

// ============================================================================
// PUBLIC API: is_merge_in_progress
// ============================================================================

pub fn is_merge_in_progress(repo_path: &Path) -> bool {
    repo_path.join("MERGE_HEAD").exists()
}

pub fn read_merge_head(repo_path: &Path) -> Result<Option<String>> {
    let merge_head_path = safe_join(repo_path, "MERGE_HEAD")?;

    if !merge_head_path.try_exists()? {
        return Ok(None);
    }

    let hash = fs::read_to_string(&merge_head_path)?.trim().to_string();

    crate::path_check::validate_object_hash(&hash)?;
    Ok(Some(hash))
}

// ============================================================================
// PUBLIC API: merge
// ============================================================================

pub fn merge(repo_path: &Path, target: &str, allow_missing_graph: bool) -> Result<()> {
    run(repo_path, target, allow_missing_graph, Options::default())
}

pub fn run(
    repo_path: &Path,
    target: &str,
    allow_missing_graph: bool,
    options: Options,
) -> Result<()> {
    let lock = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Normal)?;
    merge_locked(
        repo_path,
        target,
        allow_missing_graph,
        &lock,
        options,
        false,
    )
}

pub(crate) fn merge_locked(
    repo_path: &Path,
    target: &str,
    allow_missing_graph: bool,
    _lock: &crate::state::lock::RepoLock,
    options: Options,
    autostash: bool,
) -> Result<()> {
    // ------------------------------------------------------------
    // 0. Block if another merge is in progress
    // ------------------------------------------------------------

    if is_merge_in_progress(repo_path) {
        anyhow::bail!(
            "Merge in progress. Commit the merge or abort it first \
             (rusty merge --abort)."
        );
    }

    // ------------------------------------------------------------
    // 1. Make sure HEAD is attached
    // ------------------------------------------------------------

    let head_path = safe_join(repo_path, "HEAD")?;
    let head_content = fs::read_to_string(&head_path)?;
    let head_content = head_content.trim();

    let branch_ref = head_content
        .strip_prefix("ref: ")
        .context("Cannot merge while HEAD is detached")?
        .trim();

    crate::state::refs::validate_branch_ref(branch_ref)?;
    let current_branch_path = safe_join(repo_path, branch_ref)?;

    if !current_branch_path.exists() {
        anyhow::bail!("Current branch has no commits");
    }

    let current_hash = fs::read_to_string(&current_branch_path)?.trim().to_string();

    if current_hash.is_empty() {
        anyhow::bail!("Current branch has no commits");
    }

    // ------------------------------------------------------------
    // 2. Resolve merge target
    // ------------------------------------------------------------

    let target_hash = resolve_target(repo_path, target)?;

    // ------------------------------------------------------------
    // 3. Same commit
    // ------------------------------------------------------------

    if target_hash == current_hash {
        println!("Already up to date.");
        return Ok(());
    }

    println!(
        "Merging {} into {}...",
        target,
        branch_name_from_ref(branch_ref)
    );

    // ------------------------------------------------------------
    // 4. Working tree must be clean
    // ------------------------------------------------------------

    if !autostash {
        ensure_clean_working_tree(repo_path, &current_hash)?;
    }

    let config = codegraph::requested_config(repo_path);

    // ------------------------------------------------------------
    // 5. Load commits
    // ------------------------------------------------------------

    let current_commit = get_commit(repo_path, &current_hash)?;
    let target_commit = get_commit(repo_path, &target_hash)?;

    // ------------------------------------------------------------
    // 6. Fast-forward checks
    // ------------------------------------------------------------

    if is_ancestor(repo_path, &target_hash, &current_hash)? {
        println!("Already up to date.");
        return Ok(());
    }

    let ff = is_ancestor(repo_path, &current_hash, &target_hash)?;
    anyhow::ensure!(
        ff || !options.ff_only,
        "Cannot fast-forward divergent histories"
    );
    let strategy = options.strategy.unwrap_or_default();
    if ff && !options.no_ff && !options.squash && strategy == Strategy::ThreeWay {
        let target_files = load_tree_entries(repo_path, &target_commit.tree)?;

        if options.dry_run {
            check_destinations(repo_path, target_files.keys())?;
            let ours = load_tree_entries(repo_path, &current_commit.tree)?;
            MergePlan {
                files: target_files,
                conflicts: vec![],
                markers: BTreeMap::new(),
            }
            .preview(&ours);
            return Ok(());
        }

        println!("Fast-forwarding...");

        let mut tx = Transaction::new(repo_path, "merge fast-forward");
        let saved = crate::stash::checkout_with_autostash(
            repo_path,
            &current_hash,
            &target_files,
            autostash,
            &mut tx,
        )?;
        tx.metadata(branch_ref, &target_hash);
        tx.commit()?;
        crate::stash::restore_auto(repo_path, saved.as_deref())?;

        // A fast-forward has no two-sided semantic conflict, so only the
        // post-apply sync runs. The branch ref already names the target, so
        // the hook may record it as `last_commit`.
        let changed = tree_changed_paths(repo_path, &current_commit.tree, &target_commit.tree)?;
        codegraph::on_merge_applied(repo_path, Some(&target_hash), &changed, &config)?;

        println!("Fast-forwarded to {}", short_hash(&target_hash));

        return Ok(());
    }

    // ------------------------------------------------------------
    // 7. Find common ancestor
    // ------------------------------------------------------------

    let base_hash = find_common_ancestor(repo_path, &current_hash, &target_hash)?
        .context("No common ancestor found")?;

    let base_commit = get_commit(repo_path, &base_hash)?;

    // ------------------------------------------------------------
    // 8. Load all three trees
    // ------------------------------------------------------------

    let base_files = load_tree_entries(repo_path, &base_commit.tree)?;
    let ours_files = load_tree_entries(repo_path, &current_commit.tree)?;
    let theirs_files = load_tree_entries(repo_path, &target_commit.tree)?;

    // ------------------------------------------------------------
    // 8.5. Semantic pre-check
    // ------------------------------------------------------------
    //
    // Read-only for repository content: a strict failure returns here, before
    // `MERGE_HEAD` or any working-tree file is written.

    codegraph::merge_precheck(
        repo_path,
        &base_hash,
        &current_hash,
        &target_hash,
        &config,
        allow_missing_graph,
    )?;

    // ------------------------------------------------------------
    // 9. Build merge plan
    // ------------------------------------------------------------

    let mut plan = if strategy == Strategy::Ours {
        MergePlan {
            files: ours_files.clone(),
            conflicts: vec![],
            markers: BTreeMap::new(),
        }
    } else {
        let mut plan = build_merge_plan(repo_path, &base_files, &ours_files, &theirs_files)?;
        plan.resolve_text(
            repo_path,
            &base_files,
            &ours_files,
            &theirs_files,
            options.dry_run,
        )?;
        plan
    };

    // ------------------------------------------------------------
    // 10. Prevent untracked files from being overwritten
    // ------------------------------------------------------------

    plan.prepare_conflicts(repo_path, &ours_files, &theirs_files)?;
    if options.dry_run {
        check_destinations(repo_path, plan.files.keys())?;
        plan.preview(&ours_files);
        return Ok(());
    }
    let conflict_paths: Vec<_> = plan.conflicts.iter().map(|c| c.path.clone()).collect();
    let changed = codegraph::changed_paths(&ours_files, &plan.files, &conflict_paths);
    let mut tx = Transaction::new(repo_path, "merge");
    let saved = crate::stash::checkout_with_autostash(
        repo_path,
        &current_hash,
        &plan.files,
        autostash,
        &mut tx,
    )?;
    let mut state = plan.finish(&mut tx, target_hash);
    state.autostash = saved;
    if !options.squash || !state.conflicts.is_empty() {
        state.squash = options.squash;
        state.strategy = Some(strategy);
        tx.metadata("MERGE_HEAD", &state.merge_head);
        tx.json("MERGE_STATE", &state)?;
    }
    tx.commit()?;

    // ------------------------------------------------------------
    // 11. Sync the graph to the merged working tree
    // ------------------------------------------------------------
    //
    // There is no merge commit yet, so pass `None`; the later commit's
    // post-commit hook records the final tree.

    if state.autostash.is_some() {
        println!("Local edits saved. They will be restored after commit or merge --abort.");
    }
    codegraph::on_merge_applied(repo_path, None, &changed, &config)?;

    // ------------------------------------------------------------
    // 12. Report
    // ------------------------------------------------------------

    println!();

    if state.conflicts.is_empty() && options.squash {
        println!("Squashed changes staged. Run 'rusty commit' to create a single-parent commit.");
    } else if state.conflicts.is_empty() {
        println!("Merge successful (no conflicts).");
        println!("Run 'rusty commit' to create the merge commit.");
    } else {
        state.conflicts.sort_by(|a, b| a.path.cmp(&b.path));
        let text: HashSet<_> = state
            .text_conflicts
            .iter()
            .flatten()
            .map(|c| &c.path)
            .collect();
        for conflict in &state.conflicts {
            let kind = match conflict.kind {
                MergeConflictKind::ModifyDelete => "modify/delete",
                MergeConflictKind::DeleteModify => "delete/modify",
                _ if text.contains(&conflict.path) => "content",
                _ => "binary",
            };
            println!("CONFLICT ({kind}): {}", conflict.path);
        }

        println!("Automatic merge failed; fix conflicts and then commit.");

        println!(
            "{} conflict(s) detected. Resolve them, then run \
             'rusty add' followed by 'rusty commit'.",
            state.conflicts.len()
        );
        anyhow::bail!("Merge paused with conflicts");
    }

    Ok(())
}

// ============================================================================
// PUBLIC API: merge_abort
// ============================================================================

pub fn merge_abort(repo_path: &Path) -> Result<()> {
    let _lock = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::MergeAbort)?;
    anyhow::ensure!(is_merge_in_progress(repo_path), "No merge in progress.");

    let current_hash = get_head_commit(repo_path)?.context("Cannot abort: HEAD has no commits")?;

    let config = codegraph::requested_config(repo_path);

    let state = MergeState::load(repo_path)?.context("Missing MERGE_STATE")?;
    anyhow::ensure!(
        read_merge_head(repo_path)?.as_ref() == Some(&state.merge_head),
        "Inconsistent merge state"
    );
    let head_files = snapshot(repo_path, &current_hash)?;
    let plan = pending_merge(repo_path, &current_hash, &head_files, &state)?;
    let mut tx = Transaction::new(repo_path, "merge abort");
    tx.restore_operation(&plan.files, &plan.markers, &head_files)?;
    tx.remove("MERGE_HEAD");
    tx.remove("MERGE_STATE");
    tx.commit()?;
    crate::stash::restore_auto(repo_path, state.autostash.as_deref())?;

    // The cursor cannot describe the aborted working tree reliably, so rebuild
    // from the restored tree. A graph failure must never fail the abort.
    codegraph::on_merge_abort(repo_path, &current_hash, &config)?;

    println!("Merge aborted. Unrelated local changes preserved.");

    Ok(())
}

// ============================================================================
// BUILD MERGE PLAN
// ============================================================================

fn pending_merge(repo: &Path, head: &str, ours: &Files, state: &MergeState) -> Result<MergePlan> {
    if state.strategy == Some(Strategy::Ours) {
        return Ok(MergePlan {
            files: ours.clone(),
            conflicts: vec![],
            markers: BTreeMap::new(),
        });
    }
    let incoming = &state.merge_head;
    let base = find_common_ancestor(repo, head, incoming)?.context("No common merge ancestor")?;
    let theirs = snapshot(repo, incoming)?;
    let base = snapshot(repo, &base)?;
    let mut plan = build_merge_plan(repo, &base, ours, &theirs)?;
    // Old pauses used whole-file conflicts. Reconstruct the same inputs on abort.
    if state.strategy.is_some() {
        plan.resolve_text(repo, &base, ours, &theirs, true)?;
    }
    plan.prepare_conflicts(repo, ours, &theirs)?;
    Ok(plan)
}

fn build_merge_plan(
    repo_path: &Path,
    base: &Files,
    ours: &Files,
    theirs: &Files,
) -> Result<MergePlan> {
    let mut all_paths = HashSet::new();

    all_paths.extend(base.keys().cloned());
    all_paths.extend(ours.keys().cloned());
    all_paths.extend(theirs.keys().cloned());

    let mut files = Files::new();
    let mut conflicts: Vec<MergeConflict> = Vec::new();

    for path in &all_paths {
        let base_hash = base.get(path);
        let ours_hash = ours.get(path);
        let theirs_hash = theirs.get(path);

        match (base_hash, ours_hash, theirs_hash) {
            (_, o, t) if o == t => {
                if let Some(h) = ours_hash {
                    files.insert(path.clone(), h.clone());
                }
            }

            (b, o, t) if o == b => {
                if let Some(h) = t {
                    files.insert(path.clone(), h.clone());
                }
            }

            (b, o, t) if t == b => {
                if let Some(h) = o {
                    files.insert(path.clone(), h.clone());
                }
            }

            (b, o, t) => {
                if let (Some(base), Some(ours), Some(theirs)) = (b, o, t)
                    && let Some(entry) = ours.merge_independent(base, theirs)
                {
                    files.insert(path.clone(), entry);
                    continue;
                }
                let kind = classify_conflict(b, o, t, repo_path, path)?;

                conflicts.push(MergeConflict {
                    path: path.clone(),
                    kind,
                });
            }
        }
    }

    Ok(MergePlan {
        files,
        conflicts,
        markers: BTreeMap::new(),
    })
}

fn classify_conflict<T>(
    base: Option<&T>,
    ours: Option<&T>,
    theirs: Option<&T>,
    _repo_path: &Path,
    _path: &str,
) -> Result<MergeConflictKind> {
    match (base.is_some(), ours.is_some(), theirs.is_some()) {
        (_, true, true) if base.is_some() => Ok(MergeConflictKind::BothModified),

        (false, true, true) => Ok(MergeConflictKind::AddAdd),

        (true, true, false) => Ok(MergeConflictKind::ModifyDelete),

        (true, false, true) => Ok(MergeConflictKind::DeleteModify),

        _ => Ok(MergeConflictKind::BothModified),
    }
}

// ============================================================================
// TARGET RESOLUTION
// ============================================================================

fn resolve_target(repo_path: &Path, target: &str) -> Result<String> {
    Ok(crate::state::revision::resolve_revision(repo_path, target)?.commit_id)
}

// ============================================================================
// COMMON ANCESTOR
// ============================================================================

pub(crate) fn find_common_ancestor(
    repo_path: &Path,
    ours: &str,
    theirs: &str,
) -> Result<Option<String>> {
    let left = collect_ancestors(repo_path, ours)?;
    let common: HashSet<_> = collect_ancestors(repo_path, theirs)?
        .into_iter()
        .filter(|id| left.contains(id))
        .collect();
    // Common ancestors are closed under parent edges. Each non-maximal
    // ancestor is a direct parent of at least one other common ancestor.
    let mut best = common.clone();
    for hash in &common {
        for parent in get_commit(repo_path, hash)?.parents {
            best.remove(&parent);
        }
    }
    if best.len() > 1 {
        let mut bases: Vec<_> = best.into_iter().collect();
        bases.sort();
        anyhow::bail!(
            "Multiple best merge bases (criss-cross history): {}. Refusing to choose an arbitrary base.",
            bases.join(", ")
        );
    }
    Ok(best.into_iter().next())
}

pub(crate) fn collect_ancestors(repo_path: &Path, start: &str) -> Result<HashSet<String>> {
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();

    queue.push_back(start.to_string());

    while let Some(hash) = queue.pop_front() {
        if !visited.insert(hash.clone()) {
            continue;
        }

        let commit = get_commit(repo_path, &hash)?;

        for parent in commit.parents {
            queue.push_back(parent);
        }
    }

    Ok(visited)
}

// ============================================================================
// ANCESTOR CHECK
// ============================================================================

pub(crate) fn is_ancestor(repo_path: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    if ancestor == descendant {
        return Ok(true);
    }

    let ancestors = collect_ancestors(repo_path, descendant)?;

    Ok(ancestors.contains(ancestor))
}

// ============================================================================
// CLEAN WORKING TREE CHECK
// ============================================================================

fn ensure_clean_working_tree(repo_path: &Path, current_hash: &str) -> Result<()> {
    let index = Index::load(repo_path)?;

    let current_commit = get_commit(repo_path, current_hash)?;

    let head_files = load_tree_entries(repo_path, &current_commit.tree)?;

    // Check staged changes.
    if index.entries != head_files {
        anyhow::bail!("Cannot merge: you have staged changes. Commit them first.");
    }

    // Check working tree changes.
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;

    for (path, entry) in &head_files {
        let full_path = safe_join(&repo_root, path)?;

        if !full_path.exists() {
            anyhow::bail!(
                "Cannot merge: '{}' was deleted locally. \
                 Commit or restore it first.",
                path
            );
        }

        if !full_path.is_file() {
            anyhow::bail!("Cannot merge: '{}' is not a regular file.", path);
        }

        if !entry.matches_disk(&full_path)? {
            anyhow::bail!(
                "Cannot merge: '{}' has uncommitted changes. \
                 Commit or restore it first.",
                path
            );
        }
    }

    Ok(())
}

// ============================================================================
// BINARY DETECTION
// ============================================================================

fn is_binary(data: &[u8]) -> bool {
    let sample = &data[..data.len().min(8000)];

    sample.contains(&0u8) || std::str::from_utf8(data).is_err()
}

// ============================================================================
// HELPERS
// ============================================================================

fn branch_name_from_ref(branch_ref: &str) -> &str {
    branch_ref.strip_prefix("refs/heads/").unwrap_or(branch_ref)
}

fn short_hash(hash: &str) -> &str {
    &hash[..8.min(hash.len())]
}

/// Paths whose blob hash differs between two trees.
fn tree_changed_paths(repo_path: &Path, old_tree: &str, new_tree: &str) -> Result<Vec<String>> {
    let old_files = load_tree_files(repo_path, old_tree)?;
    let new_files = load_tree_files(repo_path, new_tree)?;

    let mut paths: Vec<String> = old_files.keys().chain(new_files.keys()).cloned().collect();
    paths.sort();
    paths.dedup();
    paths.retain(|path| old_files.get(path) != new_files.get(path));

    Ok(paths)
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::{Commit, create_commit};
    use crate::index::Index;
    use crate::objects::hash_objects;
    use sha2::{Digest, Sha256};
    use std::fs;
    use tempfile::TempDir;

    // ------------------------------------------------------------------
    // Helper: set up a fresh repo in a temp dir.
    // ------------------------------------------------------------------

    fn setup_repo() -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();

        let repo_path = dir.path().join(".rusty");

        fs::create_dir(&repo_path).unwrap();

        fs::create_dir(repo_path.join("objects")).unwrap();

        fs::create_dir(repo_path.join("objects").join("blobs")).unwrap();

        fs::create_dir(repo_path.join("objects").join("trees")).unwrap();

        fs::create_dir(repo_path.join("objects").join("commits")).unwrap();

        fs::create_dir(repo_path.join("refs")).unwrap();

        fs::create_dir(repo_path.join("refs").join("heads")).unwrap();

        fs::create_dir(repo_path.join("refs").join("remotes")).unwrap();

        fs::write(repo_path.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        fs::write(repo_path.join("index"), "").unwrap();

        (dir, repo_path)
    }

    // ------------------------------------------------------------------
    // Helper: write a file + stage + commit.
    // ------------------------------------------------------------------

    #[allow(dead_code)]
    fn write_and_commit(
        dir: &TempDir,
        repo_path: &std::path::Path,
        files: &[(&str, &[u8])],
        msg: &str,
    ) -> String {
        for (rel, content) in files {
            let full = dir.path().join(rel);

            if let Some(p) = full.parent() {
                fs::create_dir_all(p).unwrap();
            }

            fs::write(&full, content).unwrap();

            hash_objects(&full, repo_path).unwrap();
        }

        let mut index = Index::load(repo_path).unwrap();

        for (rel, _) in files {
            let full = dir.path().join(rel);

            let hash = hash_objects(&full, repo_path).unwrap();

            index.add(rel.replace('\\', "/"), hash);
        }

        index.save(repo_path).unwrap();

        create_commit(repo_path, msg.to_string()).unwrap()
    }

    // ------------------------------------------------------------------
    // Helper: write a raw commit object.
    // ------------------------------------------------------------------

    #[allow(dead_code)]
    fn raw_commit(
        repo_path: &std::path::Path,
        tree: &str,
        parents: Vec<String>,
        message: &str,
    ) -> String {
        let c = Commit {
            tree: tree.to_string(),
            parents,
            message: message.to_string(),
        };

        let data = serde_json::to_vec(&c).unwrap();

        let mut h = Sha256::new();

        h.update(&data);

        let hash = hex::encode(h.finalize());

        let path = repo_path.join("objects").join("commits").join(&hash);

        fs::write(&path, &data).unwrap();

        hash
    }

    #[test]
    fn merge_base_ignores_shortcut_to_older_common_ancestor() {
        let (_dir, repo) = setup_repo();
        let tree = "a".repeat(64);
        let old = raw_commit(&repo, &tree, vec![], "old");
        let best = raw_commit(&repo, &tree, vec![old.clone()], "best");
        let side = raw_commit(&repo, &tree, vec![best.clone()], "side");
        let ours = raw_commit(&repo, &tree, vec![old, side], "shortcut");
        let theirs = raw_commit(&repo, &tree, vec![best.clone()], "theirs");
        for (a, b) in [(&ours, &theirs), (&theirs, &ours)] {
            assert_eq!(
                find_common_ancestor(&repo, a, b).unwrap().as_ref(),
                Some(&best)
            );
        }
    }

    #[test]
    fn criss_cross_reports_both_bases_in_stable_order() {
        let (_dir, repo) = setup_repo();
        let tree = "a".repeat(64);
        let root = raw_commit(&repo, &tree, vec![], "root");
        let a = raw_commit(&repo, &tree, vec![root.clone()], "a");
        let b = raw_commit(&repo, &tree, vec![root], "b");
        let left = raw_commit(&repo, &tree, vec![a.clone(), b.clone()], "left");
        let right = raw_commit(&repo, &tree, vec![b.clone(), a.clone()], "right");
        let error = |x, y| find_common_ancestor(&repo, x, y).unwrap_err().to_string();
        let message = error(&left, &right);
        assert_eq!(message, error(&right, &left));
        assert!(message.contains(&a) && message.contains(&b));
    }

    // ------------------------------------------------------------------
    // Basic helper tests
    // ------------------------------------------------------------------

    #[test]
    fn test_merge_state_round_trip() {
        let (_dir, repo_path) = setup_repo();

        let state = MergeState {
            autostash: None,
            squash: false,
            strategy: None,
            text_conflicts: None,
            merge_head: "a".repeat(64),
            conflicts: vec![MergeConflict {
                path: "file.txt".to_string(),
                kind: MergeConflictKind::BothModified,
            }],
        };

        state.save(&repo_path).unwrap();

        let loaded = MergeState::load(&repo_path).unwrap().unwrap();

        assert_eq!(loaded.merge_head, state.merge_head);
        assert_eq!(loaded.conflicts.len(), 1);
        assert_eq!(loaded.conflicts[0].path, "file.txt");
    }

    #[test]
    fn test_merge_state_resolve_path() {
        let mut state = MergeState {
            autostash: None,
            squash: false,
            strategy: None,
            text_conflicts: None,
            merge_head: "abc123".to_string(),
            conflicts: vec![
                MergeConflict {
                    path: "a.txt".to_string(),
                    kind: MergeConflictKind::BothModified,
                },
                MergeConflict {
                    path: "b.txt".to_string(),
                    kind: MergeConflictKind::AddAdd,
                },
            ],
        };

        state.resolve_path("a.txt");

        assert_eq!(state.conflicts.len(), 1);
        assert_eq!(state.conflicts[0].path, "b.txt");
    }

    #[test]
    fn test_merge_in_progress() {
        let (_dir, repo_path) = setup_repo();

        assert!(!is_merge_in_progress(&repo_path));

        fs::write(repo_path.join("MERGE_HEAD"), "abcdef").unwrap();

        assert!(is_merge_in_progress(&repo_path));
    }

    #[test]
    fn test_short_hash() {
        assert_eq!(short_hash("1234567890abcdef"), "12345678");

        assert_eq!(short_hash("1234"), "1234");
    }

    #[test]
    fn test_branch_name_from_ref() {
        assert_eq!(branch_name_from_ref("refs/heads/main"), "main");

        assert_eq!(branch_name_from_ref("main"), "main");
    }

    // ------------------------------------------------------------------
    // Conflict classification tests
    // ------------------------------------------------------------------

    #[test]
    fn test_classify_both_modified() {
        let base = Some("base".to_string());
        let ours = Some("ours".to_string());
        let theirs = Some("theirs".to_string());

        let result = classify_conflict(
            base.as_ref(),
            ours.as_ref(),
            theirs.as_ref(),
            Path::new(".rusty"),
            "file.txt",
        )
        .unwrap();

        assert_eq!(result, MergeConflictKind::BothModified);
    }

    #[test]
    fn test_classify_modify_delete() {
        let base = Some("base".to_string());
        let ours = Some("ours".to_string());
        let theirs: Option<String> = None;

        let result = classify_conflict(
            base.as_ref(),
            ours.as_ref(),
            theirs.as_ref(),
            Path::new(".rusty"),
            "file.txt",
        )
        .unwrap();

        assert_eq!(result, MergeConflictKind::ModifyDelete);
    }

    #[test]
    fn test_classify_delete_modify() {
        let base = Some("base".to_string());
        let ours: Option<String> = None;
        let theirs = Some("theirs".to_string());

        let result = classify_conflict(
            base.as_ref(),
            ours.as_ref(),
            theirs.as_ref(),
            Path::new(".rusty"),
            "file.txt",
        )
        .unwrap();

        assert_eq!(result, MergeConflictKind::DeleteModify);
    }

    #[test]
    fn test_classify_add_add() {
        let base: Option<String> = None;
        let ours = Some("ours".to_string());
        let theirs = Some("theirs".to_string());

        let result = classify_conflict(
            base.as_ref(),
            ours.as_ref(),
            theirs.as_ref(),
            Path::new(".rusty"),
            "file.txt",
        )
        .unwrap();

        assert_eq!(result, MergeConflictKind::AddAdd);
    }

    // ------------------------------------------------------------------
    // Merge plan tests
    // ------------------------------------------------------------------

    fn plain(hash: &str) -> crate::index::IndexEntry {
        crate::index::IndexEntry {
            blob_hash: hash.into(),
            executable: false,
        }
    }

    #[test]
    fn test_merge_plan_clean_theirs_change() {
        let mut base = BTreeMap::new();
        let mut ours = BTreeMap::new();
        let mut theirs = BTreeMap::new();

        base.insert("file.txt".to_string(), plain("base"));

        ours.insert("file.txt".to_string(), plain("base"));

        theirs.insert("file.txt".to_string(), plain("theirs"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert_eq!(plan.files.get("file.txt"), Some(&plain("theirs")));

        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn test_merge_plan_clean_ours_change() {
        let mut base = BTreeMap::new();
        let mut ours = BTreeMap::new();
        let mut theirs = BTreeMap::new();

        base.insert("file.txt".to_string(), plain("base"));

        ours.insert("file.txt".to_string(), plain("ours"));

        theirs.insert("file.txt".to_string(), plain("base"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert_eq!(plan.files.get("file.txt"), Some(&plain("ours")));

        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn test_merge_plan_both_modified() {
        let mut base = BTreeMap::new();
        let mut ours = BTreeMap::new();
        let mut theirs = BTreeMap::new();

        base.insert("file.txt".to_string(), plain("base"));

        ours.insert("file.txt".to_string(), plain("ours"));

        theirs.insert("file.txt".to_string(), plain("theirs"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert!(plan.files.is_empty());
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, MergeConflictKind::BothModified);
    }

    #[test]
    fn test_merge_plan_same_change_is_clean() {
        let mut base = BTreeMap::new();
        let mut ours = BTreeMap::new();
        let mut theirs = BTreeMap::new();

        base.insert("file.txt".to_string(), plain("base"));

        ours.insert("file.txt".to_string(), plain("same"));

        theirs.insert("file.txt".to_string(), plain("same"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert_eq!(plan.files.get("file.txt"), Some(&plain("same")));

        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn test_merge_plan_modify_delete() {
        let mut base = BTreeMap::new();
        let mut ours = BTreeMap::new();
        let theirs = BTreeMap::new();

        base.insert("file.txt".to_string(), plain("base"));

        ours.insert("file.txt".to_string(), plain("ours"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, MergeConflictKind::ModifyDelete);
    }

    #[test]
    fn test_merge_plan_delete_modify() {
        let mut base = BTreeMap::new();
        let ours = BTreeMap::new();
        let mut theirs = BTreeMap::new();

        base.insert("file.txt".to_string(), plain("base"));

        theirs.insert("file.txt".to_string(), plain("theirs"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, MergeConflictKind::DeleteModify);
    }

    #[test]
    fn test_merge_plan_add_add() {
        let base = BTreeMap::new();
        let mut ours = BTreeMap::new();
        let mut theirs = BTreeMap::new();

        ours.insert("new.txt".to_string(), plain("ours"));

        theirs.insert("new.txt".to_string(), plain("theirs"));

        let plan = build_merge_plan(Path::new(".rusty"), &base, &ours, &theirs).unwrap();

        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].kind, MergeConflictKind::AddAdd);
    }

    // ------------------------------------------------------------------
    // Binary detection tests
    // ------------------------------------------------------------------

    #[test]
    fn test_binary_detection() {
        assert!(!is_binary(b"hello world"));

        assert!(is_binary(&[0x01, 0x02, 0x00, 0x04]));
    }

    // ------------------------------------------------------------------
    // Ancestor tests
    // ------------------------------------------------------------------

    #[test]
    fn test_collect_ancestors_empty_repo_fails() {
        let (_dir, repo_path) = setup_repo();

        let result = collect_ancestors(&repo_path, "does-not-exist");

        assert!(result.is_err());
    }

    // ------------------------------------------------------------------
    // MERGE_HEAD tests
    // ------------------------------------------------------------------

    #[test]
    fn test_read_merge_head() {
        let (_dir, repo_path) = setup_repo();

        assert_eq!(read_merge_head(&repo_path).unwrap(), None);

        fs::write(repo_path.join("MERGE_HEAD"), "abcdef123456\n").unwrap();
        assert!(read_merge_head(&repo_path).is_err());

        let hash = "ab".repeat(32);
        fs::write(repo_path.join("MERGE_HEAD"), format!("{hash}\n")).unwrap();
        assert_eq!(read_merge_head(&repo_path).unwrap(), Some(hash));
    }

    // ------------------------------------------------------------------
    // State removal test
    // ------------------------------------------------------------------

    #[test]
    fn test_merge_state_remove() {
        let (_dir, repo_path) = setup_repo();

        let state = MergeState {
            autostash: None,
            squash: false,
            strategy: None,
            text_conflicts: None,
            merge_head: "abc".to_string(),
            conflicts: Vec::new(),
        };

        state.save(&repo_path).unwrap();

        assert!(repo_path.join("MERGE_STATE").exists());

        MergeState::remove(&repo_path).unwrap();

        assert!(!repo_path.join("MERGE_STATE").exists());
    }
}
