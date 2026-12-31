#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;
use serde_json::Value;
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

fn commit_as(r: &Repo, author: &str, message: &str) {
    let o = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&r.root)
        .env("HOME", &r.home)
        .env("USERPROFILE", &r.home)
        .env("RUSTY_GLOBAL_IGNORE", "")
        .env("RUSTY_KG", "0")
        .env("RUSTY_AUTHOR", author)
        .args(["commit", "-m", message])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "commit failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn blame_json(r: &Repo, args: &[&str]) -> Vec<Value> {
    let text = out(r, &[&["blame", "--json"][..], args].concat());
    serde_json::from_str::<Value>(&text)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn blame_follows_renames_and_supports_incremental_output() {
    let r = Repo::new();
    r.stage("old.txt", "alpha\nbeta\n");
    commit_as(&r, "Alice", "initial");
    let initial = out(&r, &["rev-parse", "HEAD"]).trim().to_string();

    r.run(&["mv", "old.txt", "new.txt"]);
    r.put("new.txt", "alpha\nchanged\n");
    r.run(&["add", "new.txt"]);
    commit_as(&r, "Bob", "rename and edit");
    let rename = out(&r, &["rev-parse", "HEAD"]).trim().to_string();

    let lines = blame_json(&r, &["new.txt"]);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["author"], "Alice");
    assert_eq!(lines[0]["commit"], initial);
    assert_eq!(lines[0]["content"], "alpha");
    assert_eq!(lines[1]["author"], "Bob");
    assert_eq!(lines[1]["commit"], rename);
    assert_eq!(lines[1]["content"], "changed");

    let incremental = out(&r, &["blame", "--incremental", "new.txt"]);
    assert!(
        incremental.contains(&format!("{initial} 1 1 1\n")),
        "{incremental}"
    );
    assert!(incremental.contains("author Alice\n"), "{incremental}");
    assert!(incremental.contains("filename new.txt\n"), "{incremental}");
    assert!(incremental.contains("summary initial\n"), "{incremental}");
    assert!(incremental.contains("\talpha\n"), "{incremental}");
    assert!(
        incremental.contains(&format!("{rename} 2 2 1\n")),
        "{incremental}"
    );
    assert!(incremental.contains("author Bob\n"), "{incremental}");
    assert!(incremental.contains("\tchanged\n"), "{incremental}");
    r.refuse(
        &["blame", "--incremental", "--json", "new.txt"],
        "cannot be used with",
    );
}

#[test]
fn blame_whitespace_ignore_and_copy_detection_preserve_original_authors() {
    let r = Repo::new();
    r.stage("source.txt", "one\ntwo\nthree\nfour\n");
    r.stage("ws.txt", "fn a() {\n  let x = 1;\n}\n");
    commit_as(&r, "Alice", "originals");

    r.put("ws.txt", "fn  a(){\nlet x=1;\n}\n");
    r.run(&["add", "ws.txt"]);
    r.stage("copy.txt", "one\ntwo\nthree\nfour\nnew\n");
    commit_as(&r, "Bob", "whitespace and copy");

    let strict = blame_json(&r, &["ws.txt"]);
    assert_eq!(strict[0]["author"], "Bob");
    assert_eq!(strict[1]["author"], "Bob");
    let ignored = blame_json(&r, &["--ignore-whitespace", "ws.txt"]);
    assert_eq!(ignored[0]["author"], "Alice");
    assert_eq!(ignored[1]["author"], "Alice");
    assert_eq!(ignored[2]["author"], "Alice");

    let no_copy = blame_json(&r, &["copy.txt"]);
    assert!(
        no_copy.iter().all(|line| line["author"] == "Bob"),
        "{no_copy:?}"
    );
    let copied = blame_json(&r, &["-C", "copy.txt"]);
    assert_eq!(copied[0]["author"], "Alice");
    assert_eq!(copied[1]["author"], "Alice");
    assert_eq!(copied[2]["author"], "Alice");
    assert_eq!(copied[3]["author"], "Alice");
    assert_eq!(copied[4]["author"], "Bob");
    assert_eq!(copied[4]["content"], "new");
}
