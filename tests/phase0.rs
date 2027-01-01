use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;

#[path = "phase0/auth.rs"]
mod auth;
#[path = "phase0/clone.rs"]
mod clone;
#[path = "phase0/graph_settings.rs"]
mod graph_settings;
#[path = "phase0/pull.rs"]
mod pull;
#[path = "phase0/push.rs"]
mod push;

impl Repo {
    fn remote(&self, server: &str, destination: &str) {
        let creds = json!({"server":server,"email":"test@example.org","token":"test-secret"});
        fs::write(self.home.join(".rusty/credentials.json"), creds.to_string()).unwrap();
        self.put(
            ".rusty/config",
            json!({"remotes":{"origin":format!("{destination}/repo")}}).to_string(),
        );
    }
}

#[test]
fn checkout_preserves_staged_add_modify_and_delete_before_tracking() {
    for change in ["add", "modify", "delete"] {
        let repo = Repo::new();
        repo.base();
        repo.run(&["switch", "topic"]);
        repo.stage("file", "incoming");
        repo.stage("added", "incoming");
        repo.run(&["commit", "-m", "overlapping edits"]);
        repo.run(&["switch", "main"]);
        repo.put(
            ".rusty/refs/remotes/origin/incoming",
            repo.read(".rusty/refs/heads/topic"),
        );
        match change {
            "add" => repo.stage("added", "mine"),
            "modify" => repo.stage("file", "mine"),
            _ => repo.run(&["rm", "--cached", "file"]),
        }
        let path = if change == "add" { "added" } else { "file" };
        let before = [path, ".rusty/index", ".rusty/HEAD"].map(|p| repo.read(p));
        repo.refuse(&["checkout", "incoming"], "staged changes");
        assert_eq!(
            before,
            [path, ".rusty/index", ".rusty/HEAD"].map(|p| repo.read(p))
        );
        assert!(!repo.root.join(".rusty/refs/heads/incoming").exists());
    }
}

#[test]
fn merge_checks_delete_modify_before_any_clean_write() {
    let repo = Repo::new();
    repo.base();
    repo.run(&["checkout", "topic"]);
    repo.stage("file", "incoming");
    repo.stage("keep", "incoming clean change");
    repo.run(&["commit", "-m", "modify"]);
    repo.run(&["checkout", "main"]);
    repo.run(&["rm", "--cached", "file"]);
    repo.run(&["commit", "-m", "delete"]);
    repo.put("file", "my untracked work");
    let paths = ["file", "keep", ".rusty/index", ".rusty/refs/heads/main"];
    let before = paths.map(|p| repo.read(p));
    repo.refuse(&["merge", "topic"], "untracked");
    assert_eq!(before, paths.map(|p| repo.read(p)));
    assert!(!repo.root.join(".rusty/MERGE_HEAD").exists());
}

#[test]
fn rebase_checks_clean_and_conflict_only_paths_introduced_by_replay() {
    for conflict in [true, false] {
        let repo = Repo::new();
        repo.base();
        let path = if conflict { "file" } else { "new" };
        if conflict {
            repo.run(&["rm", "--cached", path]);
            fs::remove_file(repo.root.join(path)).unwrap();
        }
        repo.stage("keep", "upstream");
        repo.run(&["commit", "-m", "upstream"]);
        repo.run(&["checkout", "topic"]);
        repo.stage(path, "first replay");
        repo.stage("other", "clean change");
        repo.run(&["commit", "-m", "introduce"]);
        repo.run(&["rm", "--cached", path]);
        repo.run(&["commit", "-m", "remove at tip"]);
        repo.put(path, "my untracked work");
        let tip = repo.read(".rusty/refs/heads/topic");
        repo.refuse(&["rebase", "main"], "untracked");
        assert_eq!(repo.read(path), b"my untracked work");
        assert_eq!(repo.read(".rusty/refs/heads/topic"), tip);
        assert!(!repo.root.join("other").exists());
        repo.run(&["rebase", "--abort"]);
        assert_eq!(repo.read(path), b"my untracked work");
        assert_eq!(repo.read("other"), b"clean change");
    }
}

#[test]
fn checkout_refuses_blocking_parent_and_preserves_temp_lookalikes() {
    let repo = Repo::new();
    repo.base();
    repo.stage("dir/nested", "tracked");
    repo.run(&["commit", "-m", "nested"]);
    repo.run(&["checkout", "topic"]);
    repo.put("dir", "untracked");
    repo.refuse(&["checkout", "main"], "untracked");
    assert_eq!(repo.read("dir"), b"untracked");
    fs::remove_file(repo.root.join("dir")).unwrap();
    repo.put(".file.rusty-tmp-checkout", "mine");
    repo.run(&["checkout", "main"]);
    assert_eq!(repo.read(".file.rusty-tmp-checkout"), b"mine");
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn object(kind: &str, data: &[u8]) -> Value {
    json!({"type":kind, "hash":hash(data), "data":BASE64.encode(data), "encoding":"base64"})
}

// One connection per response, matching the sequential client. Bound the wait
// so that a missing request is a test failure rather than a hung test suite.
fn server(responses: Vec<(u16, Value)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    socket.set_nonblocking(true).unwrap();
    let handle = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, body) in responses {
            let start = std::time::Instant::now();
            let mut stream = loop {
                match socket.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(10) =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("Expected another request: {e}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            let lower = headers.to_lowercase();
            let len = lower
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap_or("0")
                .parse()
                .unwrap();
            let mut data = vec![0; len];
            reader.read_exact(&mut data).unwrap();
            requests.push(format!("{lower}{}", String::from_utf8(data).unwrap()));
            let location = if status == 307 {
                format!("Location: {}\r\n", body.as_str().unwrap())
            } else {
                String::new()
            };
            let body = body.to_string();
            write!(stream, "HTTP/1.1 {status} Test\r\n{location}X-Request-Id: test-request-123\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{body}", body.len()).unwrap();
        }
        requests
    });
    (origin, handle)
}

#[test]
fn tag_sync_round_trips_annotations_and_reachable_objects_without_branches() {
    let r = Repo::new();
    r.stage("file", "only tagged");
    r.run(&["commit", "-m", "tag base"]);
    r.run(&["tag", "team/v1", "-m", "release"]);
    r.run(&["tag", "stable"]);
    let hash = String::from_utf8(r.read(".rusty/refs/tags/stable")).unwrap();
    let commit: Value =
        serde_json::from_slice(&r.read(&format!(".rusty/objects/commits/{hash}"))).unwrap();
    let tree = commit["tree"].as_str().unwrap();
    let blob = crate::hash(b"only tagged");
    r.stage("file", "different");
    r.run(&["commit", "-m", "not tagged"]);
    let (origin, handle) = server(vec![
        (200, json!({"tags":[]})),
        (200, json!({"existing":[],"missing":[hash,tree,blob]})),
        (200, json!({})),
        (200, json!({})),
    ]);
    r.remote(&origin, &origin);
    r.run(&["push", "--tags"]);
    let requests = handle.join().unwrap();
    assert!(requests[0].starts_with("get /repo/tags "));
    assert!(requests[3].starts_with("post /repo/tags "));
    let body = |i: usize| {
        serde_json::from_str::<Value>(requests[i].split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    let uploaded = body(2);
    let tags = body(3);
    assert_eq!(tags["tags"].as_array().unwrap().len(), 2);
    let mut responses = vec![(200, tags)];
    for kind in ["commit", "tree", "blob"] {
        let obj = uploaded["objects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["type"] == kind)
            .unwrap();
        responses.push((200, json!({"objects":[obj]})));
    }
    let (origin, handle) = server(responses);
    let dst = Repo::new();
    dst.remote(&origin, &origin);
    dst.run(&["fetch", "--tags"]);
    handle.join().unwrap();
    assert_eq!(
        dst.read(".rusty/refs/tags/team/v1"),
        r.read(".rusty/refs/tags/team/v1")
    );
    assert_eq!(dst.read(".rusty/refs/tags/stable"), hash.as_bytes());
    assert!(!dst.root.join(".rusty/refs/heads/main").exists());
    dst.run(&["show", "team/v1:file"]);
    dst.run(&["fsck", "--strict"]);
}

#[test]
fn fetch_tags_rejects_duplicate_and_conflicting_names_and_preserves_signed_data() {
    let r = Repo::new();
    r.base();
    let id = String::from_utf8(r.read(".rusty/refs/heads/main")).unwrap();
    let note =
        json!({"message":"release","tagger":"A","timestamp":42,"signature":"armored test payload"});
    let item = json!({"name":"team","target":id.trim(),"annotation":note});
    let (origin, handle) = server(vec![
        (200, json!({"tags":[item,item]})),
        (
            200,
            json!({"tags":[item,{"name":"team/v1","target":id.trim()}]}),
        ),
        (200, json!({"tags":[item]})),
        (200, json!({"tags":[item]})),
    ]);
    r.remote(&origin, &origin);
    r.refuse(&["fetch", "--tags"], "Duplicate");
    r.refuse(&["fetch", "--tags"], "Conflicting");
    assert!(!r.root.join(".rusty/refs/tags/team").exists());
    r.run(&["fetch", "--tags"]);
    r.run(&["push", "--tags"]);
    let tag: Value = serde_json::from_slice(&r.read(".rusty/refs/tags/team")).unwrap();
    assert_eq!(tag["annotation"], note);
    assert!(
        handle
            .join()
            .unwrap()
            .iter()
            .all(|s| s.starts_with("get /repo/tags "))
    );
}

#[test]
fn tag_sync_refuses_collisions_unsafe_names_and_incomplete_objects() {
    let r = Repo::new();
    r.base();
    r.run(&["tag", "v1"]);
    let before = r.read(".rusty/refs/tags/v1");
    let conflict = json!({"tags":[{"name":"a","target":"a".repeat(64)},{"name":"v1","target":"b".repeat(64)}]});
    let (origin, handle) = server(vec![
        (200, conflict.clone()),
        (200, conflict),
        (
            200,
            json!({"tags":[{"name":"../heads/main","target":"a".repeat(64)}]}),
        ),
        (
            200,
            json!({"tags":[{"name":"new","target":"a".repeat(64)}]}),
        ),
        (200, json!({"objects":[]})),
        (404, json!({})),
    ]);
    r.remote(&origin, &origin);
    r.refuse(&["fetch", "--tags"], "v1");
    r.refuse(&["push", "--tags"], "v1");
    r.refuse(&["fetch", "--tags"], "ref");
    r.refuse(&["fetch", "--tags"], "Incomplete");
    r.refuse(&["push", "--tags"], "404");
    handle.join().unwrap();
    assert_eq!(r.read(".rusty/refs/tags/v1"), before);
    for name in ["a", "new"] {
        assert!(!r.root.join(".rusty/refs/tags").join(name).exists());
    }
}

#[test]
fn push_negotiates_only_missing_objects_and_stops_on_invalid_checks() {
    let repo = Repo::new();
    repo.stage("file", "payload");
    repo.run(&["commit", "-m", "tip"]);
    let tip = String::from_utf8(repo.read(".rusty/refs/heads/main")).unwrap();
    let tip = tip.trim();
    let commit: Value =
        serde_json::from_slice(&repo.read(&format!(".rusty/objects/commits/{tip}"))).unwrap();
    let blob = hash(b"payload");
    let check = json!({"existing":[tip,commit["tree"]],"missing":[blob]});
    let ad = (200, json!({"branches":[]}));
    let (origin, handle) = server(vec![
        ad.clone(),
        (403, json!({})),
        ad.clone(),
        (200, json!({"existing":[tip],"missing":[]})),
        ad.clone(),
        (200, check.clone()),
        (500, json!({})),
        ad,
        (200, check),
        (200, json!({})),
        (200, json!({})),
    ]);
    repo.remote(&origin, &origin);
    repo.refuse(&["push"], "403");
    repo.refuse(&["push"], "Incomplete object check");
    repo.refuse(&["push"], "500");
    assert!(!repo.root.join(".rusty/refs/remotes/origin/main").exists());
    repo.run(&["push"]);
    assert_eq!(repo.read(".rusty/refs/remotes/origin/main"), tip.as_bytes());
    let requests = handle.join().unwrap();
    assert!(requests[9].starts_with("post /repo/objects/batch-store "));
    let upload: Value =
        serde_json::from_str(requests[9].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(upload, json!({"objects":[object("blob", b"payload")]}));
    assert!(requests[10].starts_with("post /repo/refs "));
}

#[test]
fn fetch_all_respects_config_and_named_tag_preview_is_read_only() {
    let r = Repo::new();
    let empty = (200, json!({"branches":[]}));
    let tags = (200, json!({"tags":[{"name":"v2","target":"b".repeat(64)}]}));
    let (origin, handle) = server(vec![empty.clone(), empty.clone(), empty, tags]);
    r.remote(&origin, &origin);
    r.run(&["remote", "add", "team", &format!("{origin}/team")]);
    r.put(".rusty/refs/remotes/team/keep", "unchanged");
    r.refuse(&["config", "fetch.prune", "sometimes"], "boolean");
    r.run(&["config", "fetch.prune", "false"]);
    r.run(&["fetch", "--all"]);
    assert_eq!(r.read(".rusty/refs/remotes/team/keep"), b"unchanged");
    r.run(&["fetch", "team", "--prune"]);
    assert!(!r.root.join(".rusty/refs/remotes/team/keep").exists());
    r.run(&["fetch", "team", "--tags", "--dry-run"]);
    assert!(!r.root.join(".rusty/refs/tags/v2").exists());
    let requests = handle.join().unwrap();
    assert!(requests[0].starts_with("get /repo/refs "));
    assert!(requests[1].starts_with("get /team/refs "));
    assert!(requests[3].starts_with("get /team/tags "));
}

#[test]
fn named_fetch_plans_pruning_and_both_tracking_ref_transitions() {
    let r = Repo::new();
    r.base();
    let bytes = r.read(".rusty/refs/heads/main");
    let tip = std::str::from_utf8(&bytes).unwrap().trim();
    let refs = |branch: &str| {
        (
            200,
            json!({"branches":[{"branch":branch,"commitHash":tip}]}),
        )
    };
    let (origin, handle) = server(vec![
        refs("release"),
        refs("release"),
        refs("release"),
        refs("release/v2"),
    ]);
    r.remote(&origin, &origin);
    r.run(&["remote", "add", "team", &format!("{origin}/team")]);
    r.put(".rusty/refs/remotes/team/release/v1", tip);
    r.put(".rusty/refs/remotes/origin/keep", tip);
    r.run(&["fetch", "team", "--dry-run"]);
    r.refuse(&["fetch", "team", "--no-prune"], "--prune");
    assert_eq!(
        r.read(".rusty/refs/remotes/team/release/v1"),
        tip.as_bytes()
    );
    r.run(&["fetch", "team", "--prune", "--progress"]);
    assert_eq!(r.read(".rusty/refs/remotes/team/release"), tip.as_bytes());
    r.run(&["fetch", "team"]);
    assert_eq!(
        r.read(".rusty/refs/remotes/team/release/v2"),
        tip.as_bytes()
    );
    assert_eq!(r.read(".rusty/refs/remotes/origin/keep"), tip.as_bytes());
    assert!(
        handle
            .join()
            .unwrap()
            .iter()
            .all(|req| req.starts_with("get /team/refs "))
    );
}

#[test]
fn selective_fetch_and_pull_use_the_requested_remote_only() {
    let r = Repo::new();
    r.base();
    let bytes = r.read(".rusty/refs/heads/main");
    let tip = std::str::from_utf8(&bytes).unwrap().trim();
    let refs = (
        200,
        json!({"branches":[{"branch":"release","commitHash":tip},{"branch":"ignore","commitHash":"a".repeat(64)}]}),
    );
    let (origin, handle) = server(vec![refs.clone(), refs.clone(), refs]);
    r.remote(&origin, &origin);
    r.run(&["remote", "add", "team", &format!("{origin}/team")]);
    r.put(".rusty/refs/remotes/team/keep", tip);
    r.refuse(&["fetch", "team", "missing"], "not found");
    r.run(&["fetch", "team", "release"]);
    r.run(&["branch", "-u", "team/release"]);
    r.run(&["pull"]);
    assert_eq!(r.read(".rusty/refs/remotes/team/keep"), tip.as_bytes());
    assert!(!r.root.join(".rusty/refs/remotes/team/ignore").exists());
    assert!(
        handle
            .join()
            .unwrap()
            .iter()
            .all(|req| req.starts_with("get /team/refs "))
    );
}

#[test]
fn fetch_refuses_incomplete_history_then_repairs_cached_descendants() {
    let repo = Repo::new();
    let blob = object("blob", b"content");
    let tree = object(
        "tree",
        json!({"entries":[{"name":"file","object_type":"blob","object_hash":blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let commit = object(
        "commit",
        json!({"message":"tip","tree":tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );
    let refs = json!({"branches":[{"branch":"main","commitHash":commit["hash"]}]});
    let mut bad = blob.clone();
    bad["data"] = json!(BASE64.encode(b"corrupt"));
    let (origin, handle) = server(vec![
        (200, refs.clone()),
        (200, json!({"objects":[commit]})),
        (200, json!({"objects":[tree]})),
        (200, json!({"objects":[]})),
        (200, refs.clone()),
        (200, json!({"objects":[bad]})),
        (200, refs.clone()),
        (404, json!({})),
        (404, json!({})),
        (200, refs.clone()),
        (200, json!({"objects":[blob]})),
        (200, refs),
        (200, json!({"branches":[{}]})),
    ]);
    repo.remote(&origin, &origin);
    let main = ".rusty/refs/remotes/origin/main";
    let stale = ".rusty/refs/remotes/origin/stale";
    let blob_path = format!(".rusty/objects/blobs/{}", blob["hash"].as_str().unwrap());
    repo.put(main, "original");
    repo.put(stale, "stale");
    for reason in ["missing blob", "corrupted", "Failed to fetch object"] {
        repo.refuse(&["fetch"], reason);
        assert_eq!(repo.read(main), b"original");
        assert_eq!(repo.read(stale), b"stale");
        assert!(!repo.root.join(&blob_path).exists());
    }
    repo.run(&["fetch"]);
    assert_eq!(repo.read(main), commit["hash"].as_str().unwrap().as_bytes());
    assert_eq!(repo.read(&blob_path), b"content");
    assert!(!repo.root.join(stale).exists());
    repo.put(&blob_path, "corrupt cache");
    repo.put(stale, "preserve");
    repo.refuse(&["fetch"], "Corrupt cached blob");
    repo.refuse(&["fetch"], "Malformed remote branch list");
    assert_eq!(repo.read(stale), b"preserve");
    let requests = handle.join().unwrap();
    assert!(requests[10].contains(blob["hash"].as_str().unwrap()));
    assert!(requests[0].contains("x-rusty-token: test-secret"));
}

#[test]
fn remote_origin_mismatch_and_redirect_never_reach_second_listener() {
    let repo = Repo::new();
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let other = format!("http://{}", sink.local_addr().unwrap());
    let (origin, handle) = server(vec![(307, json!(other))]);
    repo.remote(&origin, &other);
    for cmd in ["fetch", "push"] {
        repo.refuse(&[cmd], "does not match");
    }
    repo.remote(&origin, &origin);
    repo.refuse(&["fetch"], "307");
    let requests = handle.join().unwrap();
    assert!(requests[0].contains("authorization: bearer test-secret"));
    assert_eq!(
        sink.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn login_does_not_forward_pat_on_redirect() {
    use std::process::Stdio;
    let repo = Repo::new();
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    sink.set_nonblocking(true).unwrap();
    let (origin, handle) = server(vec![(
        307,
        json!(format!("http://{}", sink.local_addr().unwrap())),
    )]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&repo.root)
        .env("HOME", &repo.home)
        .env("USERPROFILE", &repo.home)
        .args(["login", "--server", &origin])
        .env_remove("RUSTY_TOKEN")
        .env_remove("RUSTY_SERVER")
        .env_remove("RUSTY_EMAIL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"test@example.org\ntest-secret\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(handle.join().unwrap()[0].contains("test-secret"));
    assert_eq!(
        sink.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(!repo.home.join(".rusty/credentials.json").exists());
}
