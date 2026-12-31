use super::{Repo, Value, hash, json, server};

fn tip(r: &Repo, name: &str) -> String {
    String::from_utf8(r.read(&format!(".rusty/refs/heads/{name}")))
        .unwrap()
        .trim()
        .into()
}
fn ad(branches: &[(&str, &str)], cas: bool) -> (u16, Value) {
    let branches: Vec<_> = branches
        .iter()
        .map(|(name, id)| json!({"branch":name,"commitHash":id}))
        .collect();
    let capabilities = if cas { vec!["ref-cas-v1"] } else { vec![] };
    (
        200,
        json!({"branches":branches,"capabilities":capabilities}),
    )
}
fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}
fn out(r: &Repo, args: &[&str]) -> String {
    let o = r.command(args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim().into()
}
fn team(r: &Repo, url: &str) {
    r.remote(url, url);
    r.run(&["remote", "add", "team", &format!("{url}/team")]);
}

#[test]
fn named_push_skips_shared_history_then_uses_upstream_and_skips_noop() {
    let r = Repo::new();
    r.stage("f", "old");
    r.run(&["commit", "-m", "base"]);
    let base = tip(&r, "main");
    r.stage("f", "new");
    r.run(&["commit", "-m", "next"]);
    let id = tip(&r, "main");
    let commit: Value =
        serde_json::from_slice(&r.read(&format!(".rusty/objects/commits/{id}"))).unwrap();
    let blob = hash(b"new");
    let (url, handle) = server(vec![
        ad(&[("release/v1", &base)], false),
        (
            200,
            json!({"existing":[],"missing":[id,commit["tree"],blob]}),
        ),
        (200, json!({})),
        (200, json!({})),
        ad(&[("release/v1", &id)], false),
    ]);
    team(&r, &url);
    r.run(&["push", "-u", "team", "main:release/v1"]);
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "team/release/v1");
    assert_eq!(r.read(".rusty/refs/remotes/team/release/v1"), id.as_bytes());
    r.run(&["push"]);
    let requests = handle.join().unwrap();
    assert!(requests.iter().all(|s| s.contains(" /team/")));
    assert!(requests[1].starts_with("post /team/objects/batch-check "));
    assert_eq!(body(&requests[1])["hashes"].as_array().unwrap().len(), 3);
    assert!(!requests[1].contains(&base) && !requests[1].contains(&hash(b"old")));
    assert_eq!(body(&requests[2])["objects"].as_array().unwrap().len(), 3);
    assert_eq!(
        body(&requests[3]),
        json!({"branch":"release/v1","commitHash":id})
    );
    assert!(requests[4].starts_with("get /team/refs "));
}

#[test]
fn explicit_source_pushes_non_current_branch_without_switching() {
    let r = Repo::new();
    r.base();
    let topic = tip(&r, "topic");
    r.stage("file", "other");
    r.run(&["commit", "-m", "main only"]);
    let (url, h) = server(vec![ad(&[("shared", &topic)], false), (200, json!({}))]);
    team(&r, &url);
    r.run(&["push", "team", "topic", "-u"]);
    assert_eq!(out(&r, &["branch", "--show-current"]), "main");
    assert_eq!(
        out(&r, &["branch", "--show-upstream", "topic"]),
        "team/topic"
    );
    assert_eq!(
        body(&h.join().unwrap()[1]),
        json!({"branch":"topic","commitHash":topic})
    );
}

#[test]
fn detached_head_requires_a_named_destination() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    r.run(&["checkout", "--detach", "HEAD"]);
    let (url, h) = server(vec![ad(&[("main", &id)], false), (200, json!({}))]);
    r.remote(&url, &url);
    r.refuse(&["push"], "Detached HEAD");
    r.refuse(&["push", "origin", "HEAD:snapshot", "-u"], "detached HEAD");
    r.run(&["push", "origin", "HEAD:snapshot"]);
    assert_eq!(
        body(&h.join().unwrap()[1]),
        json!({"branch":"snapshot","commitHash":id})
    );
    assert_eq!(out(&r, &["rev-parse", "HEAD"]), id);
    assert!(!r.root.join(".rusty/refs/heads/snapshot").exists());
}

#[test]
fn branch_tag_and_deletion_previews_only_read_advertisements() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    r.run(&["tag", "v1"]);
    let (url, h) = server(vec![
        ad(&[], false),
        (200, json!({"tags":[]})),
        ad(&[("main", &id)], true),
    ]);
    team(&r, &url);
    r.put(".rusty/refs/remotes/team/main", &id);
    assert!(out(&r, &["push", "team", "topic", "-un"]).contains("team/topic"));
    assert!(out(&r, &["push", "--tags", "team", "--dry-run"]).contains("v1"));
    assert!(out(&r, &["push", "--delete", "team", "main", "--dry-run"]).contains("delete"));
    assert_eq!(r.read(".rusty/refs/remotes/team/main"), id.as_bytes());
    assert!(!r.root.join(".rusty/refs/remotes/team/topic").exists());
    r.refuse(&["branch", "--show-upstream", "topic"], "No upstream");
    assert!(
        h.join()
            .unwrap()
            .iter()
            .all(|req| req.starts_with("get /team/"))
    );
}

#[test]
fn ordinary_rejection_stale_lease_and_unsupported_server_never_upload() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    let other = "b".repeat(64);
    let supported = ad(&[("main", &other)], true);
    let legacy = ad(&[("main", &other)], false);
    let (url, h) = server(vec![
        supported.clone(),
        supported.clone(),
        legacy.clone(),
        legacy,
        supported,
    ]);
    team(&r, &url);
    r.put(".rusty/refs/remotes/team/main", &id);
    r.refuse(&["push", "team", "main"], "Non-fast-forward");
    r.refuse(
        &["push", "team", "main", "--force-with-lease"],
        "Stale lease",
    );
    r.refuse(
        &[
            "push",
            "team",
            "main",
            &format!("--force-with-lease={other}"),
        ],
        "ref-cas-v1",
    );
    r.refuse(&["push", "--delete", "team", "main"], "ref-cas-v1");
    r.refuse(
        &["push", "--force-with-lease=main:", "team", "main"],
        "Stale lease",
    );
    assert_eq!(r.read(".rusty/refs/remotes/team/main"), id.as_bytes());
    assert!(
        h.join()
            .unwrap()
            .iter()
            .all(|s| s.starts_with("get /team/refs "))
    );
}

#[test]
fn lease_race_and_unconfirmed_response_leave_tracking_intact() {
    let r = Repo::new();
    r.base();
    let new = tip(&r, "main");
    let old = "b".repeat(64);
    let refs = ad(&[("release", &old), ("already", &new)], true);
    let (url, h) = server(vec![
        refs.clone(),
        (409, json!({})),
        refs.clone(),
        (200, json!({})),
        refs,
        (
            200,
            json!({"updated":true,"branch":"release","commitHash":new}),
        ),
    ]);
    team(&r, &url);
    r.put(".rusty/refs/remotes/team/release", &old);
    let args = ["push", "-u", "team", "main:release", "--force-with-lease"];
    for error in ["Stale lease", "Unconfirmed"] {
        r.refuse(&args, error);
        assert_eq!(r.read(".rusty/refs/remotes/team/release"), old.as_bytes());
        r.refuse(&["branch", "--show-upstream"], "No upstream");
    }
    r.run(&[
        "push",
        "-u",
        "team",
        "main:release",
        &format!("--force-with-lease=release:{old}"),
    ]);
    assert_eq!(r.read(".rusty/refs/remotes/team/release"), new.as_bytes());
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "team/release");
    for req in h.join().unwrap().iter().skip(1).step_by(2) {
        assert!(req.starts_with("post /team/refs/compare-and-swap "));
        assert_eq!(
            body(req),
            json!({"branch":"release","expectedCommitHash":old,"commitHash":new})
        );
    }
}

#[test]
fn deletion_is_conditional_and_only_removes_matching_tracking_ref() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    let refs = ad(&[("team/v1", &id)], true);
    let (url, h) = server(vec![
        refs.clone(),
        (412, json!({})),
        refs,
        (
            200,
            json!({"updated":true,"branch":"team/v1","commitHash":null}),
        ),
    ]);
    team(&r, &url);
    for name in ["team", "origin"] {
        r.put(&format!(".rusty/refs/remotes/{name}/team/v1"), &id);
    }
    let args = ["push", "team", "--delete", "team/v1"];
    r.refuse(&args, "Stale lease");
    assert_eq!(r.read(".rusty/refs/remotes/team/team/v1"), id.as_bytes());
    r.run(&args);
    assert!(!r.root.join(".rusty/refs/remotes/team/team/v1").exists());
    assert_eq!(r.read(".rusty/refs/remotes/origin/team/v1"), id.as_bytes());
    assert_eq!(tip(&r, "main"), id);
    assert_eq!(
        body(&h.join().unwrap()[3]),
        json!({"branch":"team/v1","expectedCommitHash":id,"commitHash":null})
    );
}

#[test]
fn rejected_plain_ref_update_cannot_set_upstream() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    let (url, h) = server(vec![ad(&[("shared", &id)], false), (409, json!({}))]);
    team(&r, &url);
    r.refuse(&["push", "-u", "team", "main:new"], "rejected");
    assert!(!r.root.join(".rusty/refs/remotes/team/new").exists());
    r.refuse(&["branch", "--show-upstream"], "No upstream");
    assert_eq!(h.join().unwrap().len(), 2);
}

#[test]
fn named_tag_push_reuses_advertised_commit_and_preserves_branches() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    r.run(&["tag", "v2"]);
    let (url, h) = server(vec![
        (200, json!({"tags":[{"name":"v1","target":id}]})),
        (200, json!({})),
    ]);
    team(&r, &url);
    r.run(&["push", "team", "--tags"]);
    let requests = h.join().unwrap();
    assert!(requests[0].starts_with("get /team/tags "));
    assert!(requests[1].starts_with("post /team/tags "));
    assert_eq!(body(&requests[1])["tags"][0]["name"], "v2");
    assert_eq!(body(&requests[1])["tags"][0]["target"], id);
    assert!(!r.root.join(".rusty/refs/remotes/team").exists());
}

#[test]
fn stale_deletion_and_path_collisions_are_rejected_before_writes() {
    let r = Repo::new();
    r.base();
    let old = tip(&r, "main");
    let refs = ad(&[("release", &"d".repeat(64))], true);
    let (url, h) = server(vec![refs.clone(), refs.clone(), refs]);
    team(&r, &url);
    r.refuse(&["push", "team", "main:release/v1"], "Conflicting remote");
    r.refuse(
        &["push", "team", "main:release", "--force-with-lease"],
        "Stale lease",
    );
    r.put(".rusty/refs/remotes/team/release", &old);
    r.refuse(&["push", "team", "--delete", "release"], "Stale tracking");
    r.refuse(&["push", "team", "main:release/v1"], "Conflicting tracking");
    assert_eq!(r.read(".rusty/refs/remotes/team/release"), old.as_bytes());
    assert!(
        h.join()
            .unwrap()
            .iter()
            .all(|s| s.starts_with("get /team/refs "))
    );
}

#[test]
fn create_only_lease_sends_null_expectation_and_never_downgrades() {
    let r = Repo::new();
    r.base();
    let id = tip(&r, "main");
    let refs = ad(&[("main", &id)], true);
    let (url, h) = server(vec![
        refs.clone(),
        (404, json!({})),
        refs,
        (200, json!({"updated":true,"branch":"new","commitHash":id})),
    ]);
    team(&r, &url);
    let args = ["push", "--force-with-lease=new:", "team", "main:new"];
    r.refuse(&args, "404");
    assert!(!r.root.join(".rusty/refs/remotes/team/new").exists());
    r.run(&args);
    assert_eq!(r.read(".rusty/refs/remotes/team/new"), id.as_bytes());
    let requests = h.join().unwrap();
    for i in [1, 3] {
        assert!(requests[i].starts_with("post /team/refs/compare-and-swap "));
        assert_eq!(
            body(&requests[i]),
            json!({"branch":"new","expectedCommitHash":null,"commitHash":id})
        );
    }
}
