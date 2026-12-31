#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;
use serde_json::Value;
use std::fs;
use std::process::Command;

fn out(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn cached_diff_works_before_the_first_commit() {
    let r = Repo::new();
    fs::remove_file(r.root.join(".rustyignore")).unwrap();
    r.stage("new.txt", "hello\n");
    let patch = out(&r, &["diff", "--cached"]);
    assert!(patch.contains("--- /dev/null"), "{patch}");
    assert!(patch.contains("+++ b/new.txt"), "{patch}");
    assert!(patch.contains("+hello"), "{patch}");
    let json: Value = serde_json::from_str(&out(&r, &["diff", "--cached", "--json"])).unwrap();
    assert_eq!(json["files"][0]["status"], "Added");

    let quiet = r.command(&["diff", "--cached", "--quiet"]);
    assert_eq!(quiet.status.code(), Some(1));
    assert!(quiet.stdout.is_empty() && quiet.stderr.is_empty());
    let exit = r.command(&["diff", "--cached", "--exit-code"]);
    assert_eq!(exit.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&exit.stdout).contains("+hello"));

    r.run(&["commit", "-m", "first"]);
    let clean = r.command(&["diff", "--cached", "--quiet"]);
    assert_eq!(clean.status.code(), Some(0));
    assert!(clean.stdout.is_empty());
    let clean_exit = r.command(&["diff", "--exit-code"]);
    assert_eq!(clean_exit.status.code(), Some(0));
    assert!(clean_exit.stdout.is_empty());
}

#[test]
fn name_only_and_name_status_cover_edits_renames_and_deletions() {
    let r = Repo::new();
    fs::remove_file(r.root.join(".rustyignore")).unwrap();
    r.base();
    r.stage("gone.txt", "gone\n");
    r.stage("old.txt", "one\ntwo\nthree\nfour\n");
    r.run(&["commit", "-m", "files"]);
    r.run(&["rm", "gone.txt"]);
    fs::rename(r.root.join("old.txt"), r.root.join("new.txt")).unwrap();
    r.stage("new.txt", "one\ntwo\nthree\nfour\n");
    r.run(&["rm", "--cached", "old.txt"]);
    r.put("keep", "changed\n");
    r.stage("added.txt", "fresh\n");

    let names = out(&r, &["diff", "--name-only", "HEAD", "--"]);
    let mut lines: Vec<_> = names.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        ["added.txt", "gone.txt", "keep", "new.txt", "old.txt"],
        "{names}"
    );

    let working = out(&r, &["diff", "--name-status", "-M", "HEAD"]);
    assert!(
        working.lines().any(|line| line == "R100\told.txt\tnew.txt"),
        "{working}"
    );
    assert!(
        working.lines().any(|line| line == "A\tadded.txt"),
        "{working}"
    );
    assert!(
        working.lines().any(|line| line == "D\tgone.txt"),
        "{working}"
    );
    assert!(working.lines().any(|line| line == "M\tkeep"), "{working}");
}

#[test]
fn word_diff_highlights_changed_tokens_without_reprinting_unchanged_ones() {
    let r = Repo::new();
    fs::remove_file(r.root.join(".rustyignore")).unwrap();
    r.base();
    r.stage("file", "the quick brown fox\n");
    r.run(&["commit", "-m", "words"]);
    r.put("file", "the slow brown fox\nsecond line\n");
    let out = out(&r, &["diff", "--word-diff", "--color", "never"]);
    assert!(out.contains("the [-quick-]{+slow+} brown fox"), "{out}");
    assert!(out.contains("second line"), "{out}");
    assert!(!out.contains("-the quick brown fox"), "{out}");
}

#[cfg(unix)]
#[test]
fn external_diff_receives_paths_hashes_modes_and_file_contents() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    r.base();
    r.put("file", "after\n");
    let script = r.home.join("external-diff");
    fs::write(
        &script,
        "#!/bin/sh\nprintf 'count=%s\\n' \"$#\"\nprintf 'path=%s oldmode=%s newmode=%s\\n' \"$1\" \"$4\" \"$7\"\nprintf 'old=%s\\n' \"$(cat \"$2\")\"\nprintf 'new=%s\\n' \"$(cat \"$5\")\"\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&r.root)
        .env("HOME", &r.home)
        .env("RUSTY_GLOBAL_IGNORE", "")
        .env("RUSTY_KG", "0")
        .env("RUSTY_EXTERNAL_DIFF", &script)
        .args(["diff", "--ext-diff"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("count=7"), "{text}");
    assert!(
        text.contains("path=file oldmode=100644 newmode=100644"),
        "{text}"
    );
    assert!(text.contains("old=base"), "{text}");
    assert!(text.contains("new=after"), "{text}");
}

#[test]
fn root_show_uses_the_safe_renderer_for_binary_and_text() {
    let r = Repo::new();
    r.put("bin", b"head\0tail");
    r.put("text", "line one\n");
    r.run(&["add", "."]);
    r.run(&["commit", "-m", "root"]);
    let shown = out(&r, &["show", "HEAD"]);
    assert!(!shown.contains('\0'), "raw NUL leaked into show output");
    assert!(
        shown.contains("Binary file") || shown.contains("binary"),
        "{shown}"
    );
    assert!(shown.contains("+line one"), "{shown}");
}

#[test]
fn show_supports_stat_json_renames_and_parent_selection() {
    let r = Repo::new();
    r.base();
    r.run(&["switch", "topic"]);
    r.stage("side.txt", "side\n");
    r.run(&["commit", "-m", "side change"]);
    r.run(&["switch", "main"]);
    r.stage("main.txt", "main\n");
    r.run(&["commit", "-m", "main change"]);
    r.run(&["merge", "topic"]);
    r.run(&["commit", "-m", "merge topic"]);
    let merge = out(&r, &["rev-parse", "HEAD"]);
    assert!(merge.trim().len() == 64);

    let first = out(&r, &["show", "--parent", "1", "HEAD"]);
    assert!(first.contains("+++ b/side.txt"), "{first}");
    assert!(!first.contains("b/main.txt"), "{first}");
    let second = out(&r, &["show", "--parent", "2", "HEAD"]);
    assert!(second.contains("+++ b/main.txt"), "{second}");
    assert!(!second.contains("b/side.txt"), "{second}");
    r.refuse(&["show", "--parent", "3", "HEAD"], "parent");

    let stat = out(&r, &["show", "--stat", "HEAD"]);
    assert!(stat.contains("side.txt"), "{stat}");
    let json: Value = serde_json::from_str(&out(&r, &["show", "--json", "HEAD"])).unwrap();
    assert_eq!(json["commit"], merge.trim());
    assert_eq!(json["parents"].as_array().unwrap().len(), 2);
    assert_eq!(json["diff"]["files"][0]["path"], "side.txt");

    r.run(&["switch", "topic"]);
    r.run(&["mv", "file", "renamed"]);
    r.run(&["commit", "-m", "rename"]);
    let rename = out(&r, &["show", "-M", "HEAD"]);
    assert!(rename.contains("rename from file"), "{rename}");
    assert!(rename.contains("rename to renamed"), "{rename}");
}
