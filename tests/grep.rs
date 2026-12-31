#[path = "support/repo.rs"]
mod fixture;

use fixture::Repo;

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
fn grep_searches_regex_paths_and_revisions() {
    let r = Repo::new();
    r.stage("src/a.rs", "fn alpha() {}\nlet beta = 42;\n");
    r.stage("src/b.rs", "fn alpha_two() {}\n");
    r.stage("docs/readme.txt", "alpha docs\n");
    r.run(&["commit", "-m", "files"]);
    r.put("src/a.rs", "fn alpha() {}\nlet beta = 43;\n");

    assert_eq!(
        out(&r, &["grep", "-n", "beta"]),
        "src/a.rs:2:let beta = 43;\n"
    );
    assert_eq!(
        out(&r, &["grep", "-n", "--cached", "beta"]),
        "src/a.rs:2:let beta = 42;\n"
    );
    assert_eq!(
        out(&r, &["grep", "-n", "--revision", "HEAD", "beta"]),
        "src/a.rs:2:let beta = 42;\n"
    );

    let regex = out(&r, &["grep", "-E", r"alpha\w*\(\)", "--", "src"]);
    assert!(regex.contains("src/a.rs:fn alpha() {}"), "{regex}");
    assert!(regex.contains("src/b.rs:fn alpha_two() {}"), "{regex}");
    assert!(!regex.contains("docs"), "{regex}");
    let glob = out(&r, &["grep", "-l", "-E", "alpha", "src/*.rs"]);
    assert_eq!(glob, "src/a.rs\nsrc/b.rs\n");
    let docs = out(&r, &["grep", "alpha", "docs"]);
    assert_eq!(docs, "docs/readme.txt:alpha docs\n");

    let none = r.command(&["grep", "absent-token"]);
    assert_eq!(none.status.code(), Some(1));
    assert!(none.stdout.is_empty());
    let bad = r.command(&["grep", "-E", "["]);
    assert!(!bad.status.success() && bad.stdout.is_empty());
    r.refuse(&["grep", "alpha", "../outside"], "outside");
    r.refuse(
        &["grep", "--cached", "--revision", "HEAD", "alpha"],
        "cannot be used with",
    );
}

#[test]
fn grep_supports_context_counts_filenames_only_and_ignore_case() {
    let r = Repo::new();
    r.stage(
        "file",
        "zero\none\ntwo\nMATCH three\nfour\nfive\nsix\nseven\nmatch eight\nnine\n",
    );
    r.run(&["commit", "-m", "lines"]);
    assert_eq!(
        out(&r, &["grep", "-n", "-i", "-C", "1", "match"]),
        "file-3-two\nfile:4:MATCH three\nfile-5-four\n--\nfile-8-seven\nfile:9:match eight\nfile-10-nine\n"
    );
    assert_eq!(out(&r, &["grep", "-n", "match"]), "file:9:match eight\n");
    assert_eq!(out(&r, &["grep", "-i", "-l", "match"]), "file\n");
    assert_eq!(out(&r, &["grep", "-i", "-c", "match"]), "file:2\n");
}
