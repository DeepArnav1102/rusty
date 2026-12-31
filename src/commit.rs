use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::merge::MergeState;
use crate::tree::write_index_tree;

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub tree: String,
    pub message: String,

    // New format: supports 0, 1, or multiple parents.
    #[serde(default)]
    pub parents: Vec<String>,
}

/// Optional provenance metadata stored alongside new commit objects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<u64>,
}

#[derive(Serialize)]
struct StoredCommit {
    tree: String,
    message: String,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
}

// Used for reading commit objects, including legacy commits that contain
// `"parent": "abc123..."` and newer commits with optional `author`/`timestamp`.
#[derive(Deserialize)]
struct LegacyCommit {
    tree: String,
    message: String,

    #[serde(default)]
    parents: Vec<String>,

    #[serde(default)]
    parent: Option<String>,

    #[serde(default)]
    author: Option<String>,

    #[serde(default)]
    timestamp: Option<u64>,
}

/// Only these edges are intentionally absent. Stored commit bytes and IDs
/// always retain the original parents for transfer and hash verification.
pub(crate) type Shallow = std::collections::BTreeMap<String, Vec<String>>;

pub(crate) fn shallow(p: &Path) -> Result<Shallow> {
    let path = crate::path_check::safe_join(p, "shallow")?;
    if !path.try_exists()? {
        return Ok(Shallow::new());
    }
    let map: Shallow =
        serde_json::from_slice(&fs::read(path)?).context("Invalid shallow history")?;
    for (id, parents) in &map {
        crate::path_check::validate_object_hash(id)?;
        anyhow::ensure!(!parents.is_empty(), "Empty shallow boundary");
        for parent in parents {
            crate::path_check::validate_object_hash(parent)?;
        }
    }
    Ok(map)
}

pub(crate) fn apply_boundary(map: &Shallow, id: &str, commit: &mut Commit) -> Result<()> {
    if let Some(omitted) = map.get(id) {
        anyhow::ensure!(
            omitted.iter().all(|p| commit.parents.contains(p)),
            "Invalid shallow parents at {id}"
        );
        commit.parents.retain(|p| !omitted.contains(p));
    }
    Ok(())
}

pub fn get_commit(repo_path: &Path, commit_hash: &str) -> Result<Commit> {
    let (commit, _) = get_commit_details(repo_path, commit_hash)?;
    Ok(commit)
}

pub fn get_commit_details(repo_path: &Path, commit_hash: &str) -> Result<(Commit, CommitMetadata)> {
    crate::path_check::validate_object_hash(commit_hash)?;
    let commit_path =
        crate::path_check::safe_join(repo_path, &format!("objects/commits/{commit_hash}"))?;

    if !commit_path.exists() {
        anyhow::bail!("Commit not found: {}", commit_hash);
    }

    let data = fs::read(&commit_path)?;
    anyhow::ensure!(
        crate::objects::hash_bytes(&data) == commit_hash,
        "Corrupt commit object {commit_hash}"
    );
    let (mut commit, meta) = parse_commit(&data, commit_hash)?;
    apply_boundary(&shallow(repo_path)?, commit_hash, &mut commit)?;
    Ok((commit, meta))
}

pub(crate) fn parse_commit(data: &[u8], commit_hash: &str) -> Result<(Commit, CommitMetadata)> {
    let legacy: LegacyCommit = serde_json::from_slice(data)
        .with_context(|| format!("Invalid commit object {}", commit_hash))?;

    let mut parents = legacy.parents;

    // Convert old:
    // "parent": "abc..."
    //
    // into:
    // parents: ["abc..."]
    if parents.is_empty()
        && let Some(parent) = legacy.parent
    {
        parents.push(parent);
    }

    crate::path_check::validate_object_hash(&legacy.tree)?;
    for parent in &parents {
        crate::path_check::validate_object_hash(parent)?;
    }
    let commit = Commit {
        tree: legacy.tree,
        message: legacy.message,
        parents,
    };
    let metadata = CommitMetadata {
        author: legacy.author.filter(|a| !a.trim().is_empty()),
        timestamp: legacy.timestamp,
    };

    Ok((commit, metadata))
}

pub(crate) fn resolve_commit_author(repo_path: &Path) -> Option<String> {
    if let Ok(author) = std::env::var("RUSTY_AUTHOR") {
        let trimmed = author.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    if let Some(config_author) = read_config_author(repo_path) {
        return Some(config_author);
    }

    if let Ok(Some(creds)) = crate::auth::load_credentials() {
        if let Some(username) = creds.username {
            let trimmed = username.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let email = creds.email.trim();
        if !email.is_empty() {
            return Some(email.to_string());
        }
    }

    for var in ["USER", "USERNAME"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    None
}

fn read_config_author(repo_path: &Path) -> Option<String> {
    let val = crate::config::effective(repo_path).ok()?;
    let user = val.get("user")?;

    if let Some(s) = user.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }

    let name = user
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let email = user
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match (name, email) {
        (Some(n), Some(e)) => Some(format!("{} <{}>", n, e)),
        (Some(n), None) => Some(n.to_string()),
        (None, Some(e)) => Some(e.to_string()),
        (None, None) => None,
    }
}

pub(crate) fn current_unix_timestamp() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Publish the immutable object before a caller's transaction advances the branch.
pub(crate) fn store_commit(
    repo_path: &Path,
    tree: String,
    message: String,
    parents: Vec<String>,
    author: Option<String>,
) -> Result<String> {
    let commit = StoredCommit {
        tree,
        message,
        parents,
        author: author.or_else(|| resolve_commit_author(repo_path)),
        timestamp: current_unix_timestamp(),
        signature: None,
    };
    crate::objects::publish(repo_path, "commits", &serde_json::to_vec(&commit)?)
}

pub fn create_commit(repo_path: &Path, message: String) -> Result<String> {
    run(
        repo_path,
        crate::cli::CommitArgs {
            message: Some(message),
            ..Default::default()
        },
    )
}

pub(crate) fn sign(payload_bytes: &[u8], key: &str, kind: &str) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let payload = dir.path().join("payload");
    fs::write(&payload, payload_bytes)?;
    let mut cmd = std::process::Command::new("gpg");
    cmd.args(["--armor", "--detach-sign", "--output", "-"]);
    if !key.is_empty() {
        cmd.arg("--local-user").arg(key);
    }
    let out = cmd
        .arg(payload)
        .stderr(std::process::Stdio::inherit())
        .output()
        .with_context(|| format!("Cannot run gpg to sign {kind}"))?;
    anyhow::ensure!(
        out.status.success() && !out.stdout.is_empty(),
        "Failed to sign {kind}"
    );
    Ok(String::from_utf8(out.stdout)?)
}

pub fn run(repo_path: &Path, args: crate::cli::CommitArgs) -> Result<String> {
    let _guard = crate::state::lock::begin(repo_path, crate::state::lock::Mutation::Commit)?;

    let head_path = crate::path_check::safe_join(repo_path, "HEAD")?;
    let head_content = fs::read_to_string(&head_path)?;

    let branch = match head_content.strip_prefix("ref: ") {
        Some(b) => b.trim(),
        None => {
            anyhow::bail!("Cannot commit: HEAD is detached. Switch to a branch to commit.");
        }
    };

    crate::state::refs::validate_branch_ref(branch)?;
    crate::path_check::safe_join(repo_path, branch)?;

    // Check for an active merge.
    let merge_head = crate::merge::read_merge_head(repo_path)?;

    // If MERGE_STATE exists, enforce all conflicts resolved.
    let state = MergeState::load(repo_path)?;
    anyhow::ensure!(
        state.as_ref().map(|s| &s.merge_head) == merge_head.as_ref(),
        "Inconsistent merge state"
    );
    let mut index = crate::index::Index::load(repo_path)?;
    anyhow::ensure!(
        !args.amend || merge_head.is_none(),
        "Cannot amend during merge"
    );
    if args.all {
        let root = repo_path.parent().context("Missing working tree")?;
        for path in index.entries.keys().cloned().collect::<Vec<_>>() {
            let file = crate::path_check::safe_join(root, &path)?;
            if crate::state::worktree::file_type(&file)?.is_some_and(|t| t.is_file()) {
                index.stage_file(&path, &file, repo_path, false)?;
            } else {
                index.remove(&path);
            }
        }
    }
    if let Some(state) = &state {
        state.validate_resolution(repo_path, &index)?;
    }
    let squash = state.as_ref().is_some_and(|s| s.squash);
    if state.as_ref().is_some_and(|s| s.has_unresolved_conflicts()) {
        anyhow::bail!(
            "Cannot commit: unresolved merge conflicts remain. \
             Resolve them with 'rusty add' first."
        );
    }

    // Build parent list.
    let head = crate::repository::get_head_commit(repo_path)?;
    let mut parents: Vec<_> = head
        .clone()
        .into_iter()
        .chain(merge_head.clone().filter(|_| !squash))
        .collect();
    for hash in &parents {
        crate::objects::verify(repo_path, "commits", hash)?;
    }
    let mut message = args.message;
    let edit = args.edit || (message.is_none() && !args.no_edit);
    let mut author = args.author;
    if args.amend {
        if let Some(id) = &head {
            anyhow::ensure!(
                !shallow(repo_path)?.contains_key(id),
                "Fetch full history before amending a shallow boundary"
            );
        }
        let (old, meta) =
            get_commit_details(repo_path, head.as_deref().context("No commit to amend")?)?;
        parents = old.parents;
        message = message.or(Some(old.message));
        author = author.or(meta.author);
    }
    let mut message = message.unwrap_or_default();
    if edit {
        message = crate::rebase::interactive::edit("COMMIT_EDITMSG", &message, false)?
            .trim_end()
            .into();
    }
    anyhow::ensure!(!message.trim().is_empty(), "Cannot commit an empty message");
    anyhow::ensure!(
        author
            .as_ref()
            .is_none_or(|a| !a.trim().is_empty() && !a.contains(['\n', '\r'])),
        "Invalid author"
    );
    let tree_hash = write_index_tree(repo_path, &index)?;

    // Check if there is anything to commit (only for non-merge commits).
    if !args.allow_empty && parents.len() < 2 {
        let empty = if let Some(parent) = parents.first() {
            get_commit(repo_path, parent)?.tree == tree_hash
        } else {
            index.entries.is_empty()
        };
        anyhow::ensure!(
            !empty
                || (args.amend
                    && head.as_deref().is_some_and(
                        |id| get_commit(repo_path, id).is_ok_and(|c| c.tree == tree_hash)
                    )),
            "Nothing to commit"
        );
    }

    let mut commit = StoredCommit {
        tree: tree_hash,
        message,
        parents,
        author: author.or_else(|| resolve_commit_author(repo_path)),
        timestamp: current_unix_timestamp(),
        signature: None,
    };
    if let Some(key) = args.sign {
        commit.signature = Some(sign(&serde_json::to_vec(&commit)?, &key, "commit")?);
    }
    let commit_hash = crate::objects::publish(repo_path, "commits", &serde_json::to_vec(&commit)?)?;
    let mut tx = crate::state::transaction::Transaction::new(repo_path, "commit");
    if args.all {
        tx.index(&index)?;
    }
    tx.metadata(branch, &commit_hash);
    if merge_head.is_some() {
        tx.remove("MERGE_HEAD");
        tx.remove("MERGE_STATE");
    }
    tx.commit()?;
    crate::stash::restore_auto(
        repo_path,
        state.as_ref().and_then(|s| s.autostash.as_deref()),
    )?;

    // The commit is durable at this point. A graph failure may therefore
    // return an error only when `kg.required` is set; the commit is never lost.
    let config = crate::codegraph::requested_config(repo_path);
    crate::codegraph::on_commit(repo_path, &commit_hash, &config)?;

    Ok(commit_hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn get_commit_rejects_unsafe_hashes() {
        let dir = tempdir().unwrap();
        let err = get_commit(dir.path(), "../HEAD").unwrap_err();
        assert!(err.to_string().contains("unsafe object hash"));

        let err = get_commit(dir.path(), "not-a-sha256").unwrap_err();
        assert!(err.to_string().contains("unsafe object hash"));
    }

    #[test]
    fn get_commit_details_reads_author_timestamp_and_legacy_commits() {
        let dir = tempdir().unwrap();
        let commits_dir = dir.path().join("objects").join("commits");
        fs::create_dir_all(&commits_dir).unwrap();

        let new_json = serde_json::json!({
            "tree": "b".repeat(64),
            "message": "with metadata",
            "parents": [],
            "author": "alice",
            "timestamp": 1700000000u64,
        });
        let new_hash = crate::objects::publish(
            dir.path(),
            "commits",
            &serde_json::to_vec(&new_json).unwrap(),
        )
        .unwrap();

        let (commit, meta) = get_commit_details(dir.path(), &new_hash).unwrap();
        assert_eq!(commit.message, "with metadata");
        assert_eq!(meta.author.as_deref(), Some("alice"));
        assert_eq!(meta.timestamp, Some(1700000000));

        let old_json = serde_json::json!({
            "tree": "b".repeat(64),
            "message": "legacy commit",
            "parent": "d".repeat(64),
        });
        let old_hash = crate::objects::publish(
            dir.path(),
            "commits",
            &serde_json::to_vec(&old_json).unwrap(),
        )
        .unwrap();

        let (old_commit, old_meta) = get_commit_details(dir.path(), &old_hash).unwrap();
        assert_eq!(old_commit.parents, vec!["d".repeat(64)]);
        assert_eq!(old_meta, CommitMetadata::default());
    }

    #[test]
    fn read_config_author_prefers_user_name_and_email() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("config"),
            r#"{"remotes": {}, "user": {"name": "Alice", "email": "alice@example.com"}}"#,
        )
        .unwrap();

        assert_eq!(
            read_config_author(dir.path()).as_deref(),
            Some("Alice <alice@example.com>")
        );
    }
}
