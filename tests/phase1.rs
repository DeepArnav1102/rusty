#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;

fn hash(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

#[test]
fn writers_and_previews_respect_lock_and_pending_journals() {
    let repo = Repo::new();
    repo.base();
    repo.put("file", "dirty");
    let paths = [
        "file",
        ".rusty/index",
        ".rusty/refs/heads/main",
        ".rusty/config",
    ];
    let before = paths.map(|p| repo.read(p));
    for (marker, data, error) in [
        (
            ".rusty/lock",
            format!("pid: {}\n", std::process::id()),
            "locked",
        ),
        (
            ".rusty/operations/active.json",
            "{}".into(),
            "recovery required",
        ),
        (
            ".rusty/transactions/active.json",
            "{}".into(),
            "recovery required",
        ),
    ] {
        repo.put(marker, &data);
        for args in [
            &["add", "file"][..],
            &["commit", "-m", "blocked"],
            &["rm", "--cached", "file"],
            &["branch", "blocked"],
            &["remote", "add", "origin", "https://example.org"],
            &["stash"],
            &["checkout", "topic"],
            &["reset", "--hard", "--dry-run"],
            &["recover", "reset", "--json"],
            &["write-tree"],
            &["hash-object", "file"],
        ] {
            repo.refuse(args, error);
        }
        assert_eq!(before, paths.map(|p| repo.read(p)));
        assert_eq!(repo.read(marker), data.as_bytes());
        fs::remove_file(repo.root.join(marker)).unwrap();
    }
}

#[test]
fn cli_recovery_preserves_edits_and_retries_from_before_image() {
    let repo = Repo::new();
    repo.base();
    let old = hash(b"base");
    repo.put(&format!(".rusty/transactions/undo-test/{old}"), "base");
    let journal = json!({"version":1,"id":"undo-test","command":"checkout","changes":[
        {"target":{"File":"file"},"before":old,"after":hash(b"new"),"mode":null}
    ]});
    repo.put(".rusty/transactions/active.json", journal.to_string());
    repo.put("file", "later");
    repo.refuse(&["recover", "operation"], "Intervening edit");
    assert_eq!(repo.read("file"), b"later");
    repo.put("file", "new");
    repo.run(&["recover", "operation"]);
    assert_eq!(repo.read("file"), b"base");
    assert!(!repo.root.join(".rusty/transactions/active.json").exists());
    repo.run(&["checkout", "topic"]);
}

#[test]
fn corrupt_objects_never_advance_index_or_head() {
    let repo = Repo::new();
    repo.base();
    let index = repo.read(".rusty/index");
    let tip = repo.read(".rusty/refs/heads/main");
    let blob = format!(".rusty/objects/blobs/{}", hash(b"new"));
    repo.put(&blob, "wrong");
    repo.put("file", "new");
    repo.refuse(&["add", "file"], "corrupt object");
    assert_eq!(repo.read(&blob), b"wrong");
    assert_eq!(repo.read(".rusty/index"), index);
    let commit: Value = serde_json::from_slice(&repo.read(&format!(
        ".rusty/objects/commits/{}",
        String::from_utf8_lossy(&tip).trim()
    )))
    .unwrap();
    let tree = format!(".rusty/objects/trees/{}", commit["tree"].as_str().unwrap());
    repo.put(&tree, b"{}");
    repo.refuse(&["commit", "-m", "blocked"], "corrupt object");
    repo.refuse(&["checkout", "topic"], "Corrupt tree");
    assert_eq!(repo.read(".rusty/refs/heads/main"), tip);
    assert_eq!(repo.read(&tree), b"{}");
}

#[test]
fn unsafe_branches_revisions_and_index_collisions_fail_before_publish() {
    let repo = Repo::new();
    repo.base();
    let tip = repo.read(".rusty/refs/heads/main");
    repo.refuse(&["branch", "../../config"], "Unsafe ref");
    repo.refuse(&["merge", "../HEAD"], "Unsafe revision");
    repo.refuse(&["rebase", "../HEAD"], "Unsafe revision");
    repo.put(".rusty/HEAD", "ref: refs/heads/../../config\n");
    repo.refuse(&["commit", "-m", "blocked"], "Unsafe ref");
    repo.put(".rusty/HEAD", "ref: refs/heads/main\n");
    let mut index: Value = serde_json::from_slice(&repo.read(".rusty/index")).unwrap();
    index["entries"]["file/sub"] = index["entries"]["file"].clone();
    repo.put(".rusty/index", index.to_string());
    repo.refuse(&["commit", "-m", "blocked"], "collision");
    assert_eq!(repo.read(".rusty/refs/heads/main"), tip);
}

#[test]
fn filtered_reset_cannot_create_an_invalid_index() {
    let repo = Repo::new();
    repo.stage("a/b", "nested");
    repo.run(&["commit", "-m", "nested"]);
    fs::remove_dir_all(repo.root.join("a")).unwrap();
    repo.run(&["add", "a/b"]);
    repo.stage("a", "flat");
    let before = repo.read(".rusty/index");
    repo.refuse(&["reset", "--index", "--yes", "--", "a/b"], "collision");
    assert_eq!(repo.read(".rusty/index"), before);
    assert_eq!(repo.read("a"), b"flat");
    assert!(!repo.root.join(".rusty/operations/active.json").exists());
    repo.run(&["reset", "--index", "--yes", "--", "a"]);
    repo.run(&["fsck"]);
}

#[test]
fn stash_pop_checks_both_snapshots_and_fsck_retains_them() {
    let repo = Repo::new();
    repo.base();
    repo.stage("file", "staged");
    repo.put("file", "unstaged");
    repo.run(&["stash", "push"]);
    let store = repo.read(".rusty/stashes.json");
    let out = repo.command(&["fsck", "--json", "--unreachable"]);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success(), "{report}");
    assert_eq!(report["stats"]["unreachable_objects_count"], 0);
    let staged = format!(".rusty/objects/blobs/{}", hash(b"staged"));
    repo.put(&staged, b"damaged");
    repo.refuse(&["stash", "pop"], "corrupt object");
    assert_eq!(repo.read("file"), b"base");
    assert_eq!(repo.read(".rusty/stashes.json"), store);
    repo.put(&staged, b"staged");
    repo.run(&["stash", "pop"]);
    assert_eq!(repo.read("file"), b"unstaged");
    let index: Value = serde_json::from_slice(&repo.read(".rusty/index")).unwrap();
    assert_eq!(index["entries"]["file"]["blob_hash"], hash(b"staged"));
}

#[test]
fn conflict_pause_allows_staging_deletion_but_blocks_unrelated_writers() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["checkout", "topic"]);
    repo.stage("file", "theirs");
    repo.run(&["commit", "-m", "theirs"]);
    repo.run(&["checkout", "main"]);
    fs::remove_file(repo.root.join("file")).unwrap();
    repo.run(&["add", "file"]);
    repo.run(&["commit", "-m", "delete"]);
    repo.run(&["merge", "topic"]);
    repo.refuse(&["branch", "blocked"], "Merge in progress");
    repo.refuse(&["commit", "-m", "blocked"], "unresolved");
    assert_eq!(repo.read("file"), b"theirs");
    repo.run(&["merge", "--abort"]);
    assert!(!repo.root.join("file").exists());
    repo.run(&["merge", "topic"]);
    fs::remove_file(repo.root.join("file")).unwrap();
    repo.run(&["add", "file"]);
    repo.run(&["commit", "-m", "resolve by deletion"]);
    assert!(!repo.root.join("file").exists());
    for marker in ["MERGE_HEAD", "MERGE_STATE", "transactions/active.json"] {
        assert!(!repo.root.join(".rusty").join(marker).exists());
    }
    repo.run(&["fsck"]);
}

#[test]
fn rebase_can_abort_or_skip_a_delete_modify_conflict() {
    let repo = Repo::new();
    repo.base();
    fs::remove_file(repo.root.join("file")).unwrap();
    repo.run(&["add", "file"]);
    repo.run(&["commit", "-m", "delete"]);
    let main = repo.read(".rusty/refs/heads/main");
    repo.run(&["checkout", "topic"]);
    repo.stage("file", "changed");
    repo.run(&["commit", "-m", "modify"]);
    let topic = repo.read(".rusty/refs/heads/topic");
    repo.run(&["rebase", "main"]);
    repo.refuse(&["rebase", "--continue"], "Unresolved");
    repo.run(&["rebase", "--abort"]);
    assert_eq!(repo.read("file"), b"changed");
    assert_eq!(repo.read(".rusty/refs/heads/topic"), topic);
    repo.run(&["rebase", "main"]);
    repo.run(&["rebase", "--skip"]);
    assert!(!repo.root.join("file").exists());
    assert_eq!(repo.read(".rusty/refs/heads/topic"), main);
    repo.run(&["fsck"]);
}

#[test]
fn rm_cached_unstages_already_deleted_file_and_rejects_outside_paths() {
    let repo = Repo::new();
    repo.stage("sub/gone.txt", "bye");
    repo.run(&["commit", "-m", "add sub/gone.txt"]);

    fs::remove_file(repo.root.join("sub/gone.txt")).unwrap();
    repo.run(&["rm", "--cached", "sub/gone.txt"]);

    let index: Value = serde_json::from_slice(&repo.read(".rusty/index")).unwrap();
    assert!(index["entries"].get("sub/gone.txt").is_none());

    repo.refuse(&["rm", "--cached", "../outside.txt"], "outside");
    repo.run(&["commit", "-m", "remove deleted file"]);
    repo.run(&["fsck"]);
}

#[cfg(unix)]
#[test]
fn add_blame_and_stash_reject_symlinks() {
    let repo = Repo::new();
    repo.stage("real.txt", "line1\n");
    repo.run(&["commit", "-m", "base"]);

    let outside = repo.root.parent().unwrap().join("secret.txt");
    fs::write(&outside, "secret\n").unwrap();

    // 1. `rusty add` refuses symlinks pointing inside or outside the repo.
    std::os::unix::fs::symlink(repo.root.join("real.txt"), repo.root.join("sym_in.txt")).unwrap();
    repo.refuse(&["add", "sym_in.txt"], "symlink");
    std::os::unix::fs::symlink(&outside, repo.root.join("sym_out.txt")).unwrap();
    repo.refuse(&["add", "sym_out.txt"], "symlink");

    // 2. `blame --working-tree` refuses a tracked file replaced by a symlink.
    fs::remove_file(repo.root.join("real.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, repo.root.join("real.txt")).unwrap();
    repo.refuse(&["blame", "--working-tree", "real.txt"], "symlink");

    // Even a symlink pointing to another file inside the repo is refused by `blame --working-tree`.
    fs::write(repo.root.join("other.txt"), "other\n").unwrap();
    fs::remove_file(repo.root.join("real.txt")).unwrap();
    std::os::unix::fs::symlink(repo.root.join("other.txt"), repo.root.join("real.txt")).unwrap();
    repo.refuse(&["blame", "--working-tree", "real.txt"], "symlink");

    // 3. `stash` refuses a symlinked `.rusty/stashes.json` metadata file.
    fs::remove_file(repo.root.join("real.txt")).unwrap();
    repo.put("real.txt", "dirty\n");
    std::os::unix::fs::symlink(&outside, repo.root.join(".rusty/stashes.json")).unwrap();
    repo.refuse(&["stash", "push"], "symlink");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "secret\n");
}

#[test]
fn tag_create_list_delete_resolve_and_fsck() {
    let repo = Repo::new();
    repo.stage("a.txt", "one\n");
    repo.run(&["commit", "-m", "first"]);
    let first = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();

    repo.stage("a.txt", "two\n");
    repo.run(&["commit", "-m", "second"]);
    let second = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();

    repo.refuse(&["tag", "../evil"], "Unsafe");
    repo.refuse(&["tag", "HEAD"], "Unsafe");
    repo.run(&["tag", "v1.0"]);
    repo.run(&["tag", "v0.9", "HEAD^"]);
    repo.refuse(&["tag", "v1.0"], "already exists");
    repo.run(&["tag", "v1.0", "HEAD^", "-f"]);

    let listed = String::from_utf8(repo.command(&["tag"]).stdout).unwrap();
    assert_eq!(listed, "v0.9\nv1.0\n");

    let rev = String::from_utf8(repo.command(&["rev-parse", "v0.9"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    assert_eq!(rev, first);

    let show = String::from_utf8(repo.command(&["show", "v1.0"]).stdout).unwrap();
    assert!(show.contains(&first));

    repo.run(&["tag", "-d", "v0.9"]);
    let listed_after = String::from_utf8(repo.command(&["tag"]).stdout).unwrap();
    assert_eq!(listed_after, "v1.0\n");
    assert_ne!(first, second);
    repo.run(&["fsck", "--strict"]);
}

#[test]
fn cherry_pick_clean_and_conflict_continue_abort() {
    let repo = Repo::new();
    repo.stage("shared.txt", "base\n");
    repo.run(&["commit", "-m", "base"]);

    repo.run(&["branch", "topic"]);
    repo.run(&["checkout", "topic"]);
    repo.stage("feat.txt", "clean feat\n");
    repo.run(&["commit", "-m", "add feat"]);
    let clean_commit = String::from_utf8(repo.read(".rusty/refs/heads/topic"))
        .unwrap()
        .trim()
        .to_string();

    repo.stage("shared.txt", "topic change\n");
    repo.run(&["commit", "-m", "topic shared"]);
    let conflict_commit = String::from_utf8(repo.read(".rusty/refs/heads/topic"))
        .unwrap()
        .trim()
        .to_string();

    repo.run(&["checkout", "main"]);
    repo.stage("shared.txt", "main change\n");
    repo.run(&["commit", "-m", "main shared"]);

    // 1. Clean cherry-pick commits automatically.
    repo.run(&["cherry-pick", &clean_commit]);
    assert_eq!(repo.read("feat.txt"), b"clean feat\n");

    // 2. Conflicting cherry-pick pauses for resolution, supports --abort and --continue.
    repo.run(&["cherry-pick", &conflict_commit]);
    repo.refuse(&["cherry-pick", "--continue"], "Unresolved");
    repo.run(&["cherry-pick", "--abort"]);
    assert_eq!(repo.read("shared.txt"), b"main change\n");

    repo.run(&["cherry-pick", &conflict_commit]);
    repo.put("shared.txt", "resolved\n");
    repo.run(&["add", "shared.txt"]);
    repo.run(&["cherry-pick", "--continue"]);
    assert_eq!(repo.read("shared.txt"), b"resolved\n");
    repo.run(&["fsck"]);
}

#[test]
fn branch_start_point_delete_rename_and_show_current() {
    let repo = Repo::new();
    repo.stage("f.txt", "v1\n");
    repo.run(&["commit", "-m", "c1"]);
    let c1 = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();

    repo.stage("f.txt", "v2\n");
    repo.run(&["commit", "-m", "c2"]);

    let cur = String::from_utf8(repo.command(&["branch", "--show-current"]).stdout).unwrap();
    assert_eq!(cur.trim(), "main");

    repo.run(&["branch", "from-c1", "HEAD^"]);
    assert_eq!(
        String::from_utf8(repo.read(".rusty/refs/heads/from-c1"))
            .unwrap()
            .trim(),
        c1
    );

    repo.run(&["checkout", "-b", "unmerged"]);
    repo.stage("u.txt", "unmerged\n");
    repo.run(&["commit", "-m", "unmerged"]);
    repo.run(&["checkout", "main"]);

    repo.refuse(&["branch", "-d", "main"], "currently checked-out");
    repo.refuse(&["branch", "-d", "unmerged"], "not fully merged");
    repo.run(&["branch", "-D", "unmerged"]);
    repo.run(&["branch", "-d", "from-c1"]);
    assert!(!repo.root.join(".rusty/refs/heads/from-c1").exists());

    repo.run(&["branch", "-m", "trunk"]);
    let renamed = String::from_utf8(repo.command(&["branch", "--show-current"]).stdout).unwrap();
    assert_eq!(renamed.trim(), "trunk");
    repo.run(&["fsck"]);
}

#[test]
fn checkout_create_detach_and_restore_paths() {
    let repo = Repo::new();
    repo.stage("a.txt", "v1\n");
    repo.run(&["commit", "-m", "c1"]);
    let c1 = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();

    repo.stage("a.txt", "v2\n");
    repo.run(&["commit", "-m", "c2"]);

    // Restore working-tree file from index via `checkout -- <path>`.
    repo.put("a.txt", "dirty\n");
    repo.run(&["checkout", "--", "a.txt"]);
    assert_eq!(repo.read("a.txt"), b"v2\n");

    // Detached checkout at commit / HEAD^.
    repo.run(&["checkout", "--detach", "HEAD^"]);
    assert_eq!(repo.read("a.txt"), b"v1\n");
    assert_eq!(
        String::from_utf8(repo.read(".rusty/HEAD")).unwrap().trim(),
        c1
    );
    let cur = String::from_utf8(repo.command(&["branch", "--show-current"]).stdout).unwrap();
    assert!(cur.trim().is_empty());

    // `-b` creates new branch and switches to it.
    repo.run(&["checkout", "-b", "hotfix", "main"]);
    assert_eq!(repo.read("a.txt"), b"v2\n");
    let cur2 = String::from_utf8(repo.command(&["branch", "--show-current"]).stdout).unwrap();
    assert_eq!(cur2.trim(), "hotfix");
}

#[test]
fn rm_worktree_commit_options_log_show_and_rev_parse() {
    let repo = Repo::new();
    repo.stage("dir/keep.txt", "k1\n");
    repo.stage("dir/drop.txt", "d1\n");
    repo.run(&["commit", "-m", "initial"]);

    // Non-cached rm refuses dirty files unless -f, then deletes both index & disk.
    repo.put("dir/drop.txt", "modified\n");
    repo.refuse(&["rm", "dir/drop.txt"], "local modifications");
    repo.run(&["rm", "-f", "dir/drop.txt"]);
    assert!(!repo.root.join("dir/drop.txt").exists());
    repo.run(&["commit", "-m", "remove drop"]);

    // `commit -a` auto-stages tracked edits; `--amend` replaces tip; `--allow-empty` succeeds.
    repo.put("dir/keep.txt", "k2\n");
    repo.run(&["commit", "-a", "-m", "auto edit"]);
    repo.run(&["commit", "--amend", "-m", "amended edit"]);
    repo.run(&["commit", "--allow-empty", "-m", "empty marker"]);

    let log_oneline =
        String::from_utf8(repo.command(&["log", "-n", "2", "--oneline"]).stdout).unwrap();
    let lines: Vec<_> = log_oneline.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("empty marker"));
    assert!(lines[1].contains("amended edit"));

    let short = String::from_utf8(repo.command(&["rev-parse", "--short", "HEAD"]).stdout).unwrap();
    assert_eq!(short.trim().len(), 8);
    let abbrev =
        String::from_utf8(repo.command(&["rev-parse", "--abbrev-ref", "HEAD"]).stdout).unwrap();
    assert_eq!(abbrev.trim(), "main");

    let show = String::from_utf8(repo.command(&["show", "HEAD^"]).stdout).unwrap();
    assert!(show.contains("amended edit"));
    assert!(show.contains("+k2"));
    repo.run(&["fsck"]);
}
