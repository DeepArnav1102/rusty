#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use serde_json::Value;

fn output(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().to_owned()
}
fn split(base: &str, main: &str, topic: &str) -> Repo {
    let r = Repo::new();
    for (branch, text) in [("base", base), ("main", main), ("topic", topic)] {
        if branch == "topic" {
            r.run(&["switch", "topic"]);
        }
        r.stage("file", text);
        r.run(&["commit", "-m", branch]);
        if branch == "base" {
            r.run(&["branch", "topic"]);
        }
    }
    r.run(&["switch", "main"]);
    r
}
fn id(r: &Repo, rev: &str) -> String {
    output(r, &["rev-parse", rev])
}

#[test]
fn separate_line_edits_preserve_line_endings_across_operations() {
    for action in ["merge", "rebase", "cherry-pick"] {
        let r = split("a\r\nb\r\nc", "A\r\nb\r\nc", "a\r\nB\r\nc");
        r.run(&[action, "topic"]);
        assert_eq!(r.read("file"), b"A\r\nB\r\nc", "{action}");
        if action == "merge" {
            r.run(&["commit", "-m", "merged"]);
        }
        assert_eq!(output(&r, &["show", "HEAD:file"]), "A\r\nB\r\nc");
        r.run(&["fsck", "--strict"]);
    }
}
#[test]
fn overlapping_changes_pause_with_nonzero_status_and_can_abort() {
    for action in ["merge", "rebase"] {
        let r = split("base", "left", "right");
        let head = id(&r, "HEAD");
        let o = r.command(&[action, "topic"]);
        assert_eq!(o.status.code(), Some(1), "{action}");
        assert!(r.read("file").starts_with(b"<<<<<<< "));
        r.run(&[action, "--abort"]);
        assert_eq!(id(&r, "HEAD"), head);
        assert_eq!(r.read("file"), b"left");
    }
}
#[test]
fn merge_preview_is_read_only_even_for_synthesized_blobs() {
    let r = split("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n");
    let index = r.read(".rusty/index");
    let blobs = || {
        std::fs::read_dir(r.root.join(".rusty/objects/blobs"))
            .unwrap()
            .count()
    };
    let n = blobs();
    assert!(output(&r, &["merge", "--preview", "topic"]).contains("file"));
    assert_eq!(n, blobs());
    assert_eq!(r.read(".rusty/index"), index);
    assert!(!r.root.join(".rusty/MERGE_HEAD").exists());
    r.refuse(&["merge", "--ff-only", "topic"], "fast-forward");
    r.run(&["merge", "topic"]);
    assert_eq!(r.read("file"), b"A\nb\nC\n");
    r.run(&["merge", "--abort"]);
    assert_eq!(r.read("file"), b"A\nb\nc\n");
}
#[test]
fn fast_forward_modes_and_squash_produce_expected_parentage() {
    for mode in ["--ff-only", "--no-ff", "--squash"] {
        let r = Repo::new();
        r.base();
        let base = id(&r, "HEAD");
        r.run(&["switch", "topic"]);
        r.stage("file", "topic");
        r.run(&["commit", "-m", "incoming"]);
        r.run(&["switch", "main"]);
        r.run(&["merge", mode, "topic"]);
        if mode == "--ff-only" {
            assert_eq!(id(&r, "HEAD"), id(&r, "topic"));
            continue;
        }
        assert_eq!(id(&r, "HEAD"), base);
        r.run(&["commit", "-m", "result"]);
        assert_eq!(id(&r, "HEAD^"), base);
        if mode == "--no-ff" {
            assert_eq!(id(&r, "HEAD^2"), id(&r, "topic"));
        } else {
            assert!(!r.command(&["rev-parse", "HEAD^2"]).status.success());
        }
        assert_eq!(r.read("file"), b"topic");
    }
}
#[test]
fn explicit_ours_strategy_keeps_tree_and_records_both_parents() {
    let r = split("base", "left", "right");
    r.run(&["merge", "--strategy", "ours", "topic"]);
    r.run(&["commit", "-m", "ours"]);
    assert_eq!(r.read("file"), b"left");
    assert_eq!(id(&r, "HEAD^2"), id(&r, "topic"));
}
#[test]
fn rebase_json_executes_unless_dry_run_and_describes_conflicts() {
    let r = split("base", "left", "right");
    let head = id(&r, "HEAD");
    let plan: Value =
        serde_json::from_str(&output(&r, &["rebase", "--dry-run", "--json", "topic"])).unwrap();
    assert_eq!(plan["mode"], "replay");
    assert_eq!(id(&r, "HEAD"), head);
    let paused = r.command(&["rebase", "--json", "topic"]);
    assert_eq!(paused.status.code(), Some(1));
    let info: Value = serde_json::from_slice(&paused.stdout).unwrap();
    assert_eq!(info["mode"], "conflict");
    assert_eq!(info["conflicts"][0]["path"], "file");
    r.stage("file", "resolved");
    let result: Value =
        serde_json::from_str(&output(&r, &["rebase", "--continue", "--json"])).unwrap();
    assert_eq!(result["head"], id(&r, "HEAD"));
    assert_eq!(id(&r, "HEAD^"), id(&r, "topic"));
}

#[test]
fn squash_conflict_still_requires_resolution_but_never_adds_a_parent() {
    let r = split("base", "left", "right");
    r.refuse(&["merge", "--squash", "topic"], "paused");
    r.run(&["add", "file"]);
    assert!(!r.command(&["commit", "-m", "markers"]).status.success());
    r.stage("file", "resolved");
    r.run(&["commit", "-m", "squashed"]);
    assert!(!r.command(&["rev-parse", "HEAD^2"]).status.success());
    assert!(!r.root.join(".rusty/MERGE_STATE").exists());
}

#[test]
fn json_fast_forward_moves_the_branch() {
    let r = Repo::new();
    r.base();
    r.stage("file", "next");
    r.run(&["commit", "-m", "next"]);
    r.run(&["switch", "topic"]);
    let result: Value = serde_json::from_str(&output(&r, &["rebase", "--json", "main"])).unwrap();
    assert_eq!(result["mode"], "fast_forward");
    assert_eq!(id(&r, "topic"), id(&r, "main"));
}

#[test]
fn cherry_pick_preserves_author_even_after_a_conflict() {
    for conflict in [false, true] {
        let r = Repo::new();
        r.base();
        r.stage("file", "incoming");
        r.run(&["commit", "--author", "Original Author", "-m", "change"]);
        r.run(&["switch", "topic"]);
        if conflict {
            r.stage("file", "different");
            r.run(&["commit", "-m", "ours"]);
            r.refuse(&["cherry-pick", "main"], "Merge conflict");
            r.stage("file", "resolved");
            r.run(&["cherry-pick", "--continue"]);
        } else {
            r.run(&["cherry-pick", "main"]);
        }
        assert!(output(&r, &["show"]).contains("Author: Original Author"));
    }
}

#[test]
fn deleting_nested_tags_releases_only_empty_namespaces() {
    let r = Repo::new();
    r.base();
    r.run(&["tag", "team/release/one"]);
    r.run(&["tag", "team/two"]);
    r.run(&["tag", "-d", "team/release/one"]);
    assert_eq!(id(&r, "team/two"), id(&r, "HEAD"));
    r.run(&["tag", "-d", "team/two"]);
    r.run(&["tag", "team"]);
    assert_eq!(id(&r, "team"), id(&r, "HEAD"));
}

#[test]
fn mixed_merge_keeps_clean_hunks_outside_markers_and_aborts_exactly() {
    let r = split(
        "a\nb\nc\nd\ne\n",
        "A\nb\nleft\nd\ne\n",
        "a\nb\nright\nd\nE\n",
    );
    let before = r.read(".rusty/index");
    r.refuse(&["merge", "topic"], "paused");
    let file = String::from_utf8(r.read("file")).unwrap();
    assert!(file.starts_with("A\nb\n<<<<<<< ours\n"), "{file}");
    assert!(file.ends_with(">>>>>>> theirs\nd\nE\n"), "{file}");
    r.run(&["merge", "--abort"]);
    assert_eq!(r.read("file"), b"A\nb\nleft\nd\ne\n");
    assert_eq!(r.read(".rusty/index"), before);
}

#[test]
fn binary_conflict_never_generates_text_markers() {
    let r = split("a\0b", "a\0x", "y\0b");
    r.refuse(&["merge", "topic"], "paused");
    assert_eq!(r.read("file"), b"a\0x");
    r.run(&["merge", "--abort"]);
    assert_eq!(r.read("file"), b"a\0x");
}

#[test]
fn revert_keeps_adjacent_edits_made_after_the_target() {
    let r = Repo::new();
    for (msg, data) in [
        ("base", "a\nb\n"),
        ("target", "A\nb\n"),
        ("later", "A\nB\n"),
    ] {
        r.stage("file", data);
        r.run(&["commit", "-m", msg]);
    }
    r.run(&["revert", "HEAD^"]);
    assert_eq!(r.read("file"), b"a\nB\n");
}
