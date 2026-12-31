use super::{Repo, Value, fs, json, object, server};

fn batch(obj: &Value) -> (u16, Value) {
    (200, json!({"objects":[obj]}))
}

fn history() -> [Value; 5] {
    let blob = object("blob", b"tracked\n");
    let tree = object(
        "tree",
        json!({"entries":[{"name":"file","object_type":"blob","object_hash":blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let commit = |message: &str, parents: Value| {
        object(
            "commit",
            json!({"message":message,"tree":tree["hash"],"parents":parents})
                .to_string()
                .as_bytes(),
        )
    };
    let root = commit("root", json!([]));
    let mid = commit("middle", json!([root["hash"]]));
    let tip = commit("tip", json!([mid["hash"]]));
    [blob, tree, root, mid, tip]
}

fn refs(names: &[&str], tip: &Value) -> (u16, Value) {
    let branches: Vec<_> = names
        .iter()
        .map(|branch| json!({"branch":branch,"commitHash":tip["hash"]}))
        .collect();
    (200, json!({"branches":branches}))
}

fn output(r: &Repo, args: &[&str]) -> String {
    let out = r.command(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn cleaned(r: &Repo) {
    assert!(!r.root.join("copy").exists());
    assert!(fs::read_dir(&r.root).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".rusty-clone-")
    }));
}

#[test]
fn failures_clean_up_and_retry_selects_nested_branch() {
    let mut r = Repo::new();
    let [blob, tree, root, ..] = history();
    let ad = refs(&["z/b", "main/nested"], &root);
    let (origin, handle) = server(vec![
        (401, json!({})),
        ad.clone(),
        ad.clone(),
        batch(&root),
        batch(&tree),
        (200, json!({"objects":[]})),
        ad,
        batch(&root),
        batch(&tree),
        batch(&blob),
    ]);
    let url = format!("{origin}/copy/");
    r.refuse(&["clone", &url], "login");
    cleaned(&r);
    r.remote(&origin, &origin);
    r.refuse(&["clone", &url], "401");
    cleaned(&r);
    r.refuse(&["clone", &url, "-b", "absent"], "not found");
    cleaned(&r);
    r.refuse(&["clone", &url], "missing blob");
    cleaned(&r);
    let result = r.command(&["clone", &url, "--progress"]);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success() && stderr.contains("blob"),
        "{stderr}"
    );
    assert_eq!(handle.join().unwrap().len(), 10);
    r.root.push("copy");
    assert_eq!(r.read("file"), b"tracked\n");
    assert_eq!(output(&r, &["branch", "--show-current"]), "main/nested");
    assert_eq!(
        output(&r, &["branch", "--show-upstream"]),
        "origin/main/nested"
    );
    assert_eq!(
        output(&r, &["remote", "get-url", "origin"]),
        url.trim_end_matches('/')
    );
    r.run(&["fsck", "--strict"]);
}

#[test]
fn no_checkout_sets_head_and_preserves_other_tracking_refs() {
    let mut r = Repo::new();
    let [blob, tree, root, ..] = history();
    let (origin, handle) = server(vec![
        refs(&["main", "team/v1"], &root),
        batch(&root),
        batch(&tree),
        batch(&blob),
    ]);
    r.remote(&origin, &origin);
    r.run(&[
        "clone",
        &format!("{origin}/repo"),
        "copies/example",
        "--branch",
        "team/v1",
        "--no-checkout",
    ]);
    handle.join().unwrap();
    r.root.push("copies/example");
    assert!(!r.root.join("file").exists());
    assert!(r.read(".rusty/index").is_empty());
    assert!(r.root.join(".rusty/refs/remotes/origin/main").is_file());
    assert_eq!(output(&r, &["rev-parse", "HEAD"]), root["hash"]);
    assert_eq!(output(&r, &["branch", "--show-upstream"]), "origin/team/v1");
    r.run(&["reset", "--hard", "HEAD", "--yes"]);
    assert_eq!(r.read("file"), b"tracked\n");
}

#[test]
fn existing_destination_and_invalid_options_are_never_mutated() {
    let r = Repo::new();
    let url = "https://example.org/project";
    r.put("existing/data", b"mine");
    r.refuse(&["clone", url, "existing"], "already exists");
    r.refuse(&["clone", url, "existing/data"], "already exists");
    r.refuse(&["clone", url, "copy", "--depth", "0"], "invalid value");
    assert!(
        !r.command(&["clone", url, "copy", "-b", "../escape"])
            .status
            .success()
    );
    assert_eq!(r.read("existing/data"), b"mine");
    cleaned(&r);
}

#[test]
fn hosted_clone_uses_repository_name_and_accepts_a_different_destination() {
    let r = Repo::new();
    let (origin, handle) = server(vec![(200, json!({"branches":[]})); 2]);
    r.remote(&origin, &origin);
    let url = format!("{origin}/api/v1/repos/alice/rusty/");
    r.run(&["clone", &url]);
    assert!(r.root.join("rusty/.rusty/config").is_file());
    r.put("rusty/keep", b"original");
    r.refuse(&["clone", &url], "rusty clone <URL> <DIRECTORY>");
    r.run(&["clone", &url, "rusty-copy"]);
    assert_eq!(r.read("rusty/keep"), b"original");
    assert!(r.root.join("rusty-copy/.rusty/config").is_file());
    assert_eq!(handle.join().unwrap().len(), 2);
}

#[test]
fn empty_remote_keeps_an_unborn_main() {
    let mut r = Repo::new();
    r.run(&[
        "config",
        "--global",
        "remotes.origin",
        "https://example.org/other",
    ]);
    let (origin, handle) = server(vec![(200, json!({"branches":[]}))]);
    r.remote(&origin, &origin);
    r.run(&["clone", &format!("{origin}/repo"), "copy"]);
    handle.join().unwrap();
    r.root.push("copy");
    assert_eq!(
        output(&r, &["remote", "get-url", "origin"]),
        format!("{origin}/repo")
    );
    assert_eq!(
        output(&r, &["config", "--global", "remotes.origin"]),
        "https://example.org/other"
    );
    assert_eq!(output(&r, &["branch", "--show-current"]), "main");
    assert!(!r.root.join(".rusty/refs/heads/main").exists());
}

#[test]
fn depth_two_limits_requests_survives_gc_and_full_fetch_restores_history() {
    let mut r = Repo::new();
    let [blob, tree, root, mid, tip] = history();
    let ad = refs(&["main", "topic"], &tip);
    let (origin, handle) = server(vec![
        ad.clone(),
        batch(&tip),
        batch(&mid),
        batch(&tree),
        batch(&blob),
        ad.clone(),
        (200, json!({"objects":[]})),
        ad,
        batch(&root),
    ]);
    r.remote(&origin, &origin);
    r.run(&["clone", &format!("{origin}/repo"), "copy", "--depth", "2"]);
    r.root.push("copy");
    assert_eq!(output(&r, &["branch", "--show-current"]), "main");
    assert!(!r.root.join(".rusty/refs/remotes/origin/topic").exists());
    assert_eq!(output(&r, &["log", "--oneline"]).lines().count(), 2);
    assert_eq!(output(&r, &["rev-parse", "HEAD^"]), mid["hash"]);
    assert!(!r.command(&["rev-parse", "HEAD~2"]).status.success());
    let root_id = root["hash"].as_str().unwrap();
    assert!(!r.root.join(".rusty/objects/commits").join(root_id).exists());
    r.run(&["fsck", "--strict"]);
    r.run(&["gc", "--expire", "now"]);
    r.run(&["fsck", "--strict"]);
    let boundary = r.read(".rusty/shallow");
    r.refuse(&["fetch"], "Incomplete");
    assert_eq!(r.read(".rusty/shallow"), boundary);
    r.run(&["fetch"]);
    assert!(!r.root.join(".rusty/shallow").exists());
    assert_eq!(output(&r, &["rev-parse", "HEAD~2"]), root_id);
    assert_eq!(output(&r, &["log", "--oneline"]).lines().count(), 3);
    r.run(&["fsck", "--strict"]);
    let requests = handle.join().unwrap();
    assert!(
        requests[..5]
            .iter()
            .all(|request| !request.contains(root_id))
    );
}

#[test]
fn depth_one_preserves_raw_commit_and_reports_real_damage() {
    let mut r = Repo::new();
    let [blob, tree, _, _, tip] = history();
    let (origin, handle) = server(vec![
        refs(&["main", "team/release"], &tip),
        batch(&tip),
        batch(&tree),
        batch(&blob),
    ]);
    r.remote(&origin, &origin);
    r.run(&[
        "clone",
        &format!("{origin}/repo"),
        "copy",
        "--depth",
        "1",
        "-b",
        "team/release",
    ]);
    handle.join().unwrap();
    r.root.push("copy");
    assert_eq!(output(&r, &["rev-parse", "HEAD"]), tip["hash"]);
    assert_eq!(output(&r, &["log", "--oneline"]).lines().count(), 1);
    r.refuse(
        &["commit", "--amend", "-m", "replacement"],
        "shallow boundary",
    );
    r.refuse(&["push"], "incomplete history");
    r.run(&["fsck", "--strict"]);
    fs::remove_file(
        r.root
            .join(".rusty/objects/blobs")
            .join(blob["hash"].as_str().unwrap()),
    )
    .unwrap();
    assert!(!r.command(&["fsck", "--strict"]).status.success());
    r.refuse(&["gc", "--expire", "now"], "integrity");
}

#[test]
fn merge_depth_counts_generations_and_keeps_both_parents() {
    let mut r = Repo::new();
    let [blob, tree, root, left, _] = history();
    let make = |message: &str, parents: Value| {
        object(
            "commit",
            json!({"tree":tree["hash"],"message":message,"parents":parents})
                .to_string()
                .as_bytes(),
        )
    };
    let right = make("right", json!([root["hash"]]));
    let tip = make("merge", json!([left["hash"], right["hash"]]));
    let (origin, handle) = server(vec![
        refs(&["alpha", "master"], &tip),
        batch(&tip),
        (200, json!({"objects":[right,left]})),
        batch(&tree),
        batch(&blob),
    ]);
    r.remote(&origin, &origin);
    r.run(&["clone", &format!("{origin}/repo"), "copy", "--depth", "2"]);
    handle.join().unwrap();
    r.root.push("copy");
    assert_eq!(output(&r, &["branch", "--show-current"]), "master");
    assert_eq!(output(&r, &["rev-parse", "HEAD^1"]), left["hash"]);
    assert_eq!(output(&r, &["rev-parse", "HEAD^2"]), right["hash"]);
    assert_eq!(output(&r, &["log", "--oneline"]).lines().count(), 3);
    r.run(&["fsck", "--strict"]);
    r.put(
        ".rusty/shallow",
        json!({left["hash"].as_str().unwrap():[tip["hash"]]}).to_string(),
    );
    assert!(!r.command(&["fsck", "--strict"]).status.success());
    r.refuse(&["gc", "--expire", "now"], "integrity");
}
