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
        repo.put(
            ".rusty/refs/remotes/origin/incoming",
            repo.read(".rusty/refs/heads/main"),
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
            write!(stream, "HTTP/1.1 {status} Test\r\n{location}Content-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{body}", body.len()).unwrap();
        }
        requests
    });
    (origin, handle)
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
    let (origin, handle) = server(vec![
        (403, json!({})),
        (200, json!({"existing":[tip],"missing":[]})),
        (200, check.clone()),
        (500, json!({})),
        (200, check),
        (200, json!({})),
        (200, json!({})),
    ]);
    repo.remote(&origin, &origin);
    repo.refuse(&["push"], "403");
    repo.refuse(&["push"], "Incomplete object check");
    repo.refuse(&["push"], "500");
    repo.run(&["push"]);
    let requests = handle.join().unwrap();
    assert!(requests[5].starts_with("post /repo/objects/batch-store "));
    let upload: Value =
        serde_json::from_str(requests[5].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(upload, json!({"objects":[object("blob", b"payload")]}));
    assert!(requests[6].starts_with("post /repo/refs "));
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

#[test]
fn clone_cleans_up_destination_on_failure_and_checks_out_nested_branch() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".rusty")).unwrap();
    let work = tempfile::tempdir().unwrap();

    let blob = object("blob", b"nested branch content\n");
    let tree = object(
        "tree",
        json!({"entries":[{"name":"app.txt","object_type":"blob","object_hash":blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let commit = object(
        "commit",
        json!({"message":"nested tip","tree":tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );
    let refs = json!({"branches":[{"branch":"feature/mvp","commitHash":commit["hash"]}]});

    let (origin, handle) = server(vec![
        (500, json!({})),
        (200, refs),
        (200, json!({"objects":[commit]})),
        (200, json!({"objects":[tree]})),
        (200, json!({"objects":[blob]})),
    ]);
    let creds = json!({"server":origin,"email":"test@example.org","token":"test-secret"});
    fs::write(
        home.path().join(".rusty/credentials.json"),
        creds.to_string(),
    )
    .unwrap();

    let fail_out = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(work.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("RUSTY_KG", "0")
        .args(["clone", &format!("{origin}/repo"), "broken-clone"])
        .output()
        .unwrap();
    assert!(!fail_out.status.success());
    assert!(
        !work.path().join("broken-clone").exists(),
        "failed clone must remove newly created destination directory"
    );

    let ok_out = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(work.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("RUSTY_KG", "0")
        .args(["clone", &format!("{origin}/repo"), "nested-ok"])
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "nested clone failed: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let cloned = work.path().join("nested-ok");
    assert_eq!(
        fs::read(cloned.join("app.txt")).unwrap(),
        b"nested branch content\n"
    );
    assert_eq!(
        fs::read_to_string(cloned.join(".rusty/HEAD"))
            .unwrap()
            .trim(),
        "ref: refs/heads/feature/mvp"
    );
    assert_eq!(
        fs::read_to_string(cloned.join(".rusty/refs/heads/feature/mvp"))
            .unwrap()
            .trim(),
        commit["hash"].as_str().unwrap()
    );
    let _ = handle.join().unwrap();
}

#[test]
fn push_reports_detached_head_cleanly() {
    let repo = Repo::new();
    repo.stage("file", "payload");
    repo.run(&["commit", "-m", "tip"]);
    let tip = repo.read(".rusty/refs/heads/main");
    repo.put(".rusty/HEAD", tip);
    let (origin, _handle) = server(vec![]);
    repo.remote(&origin, &origin);
    repo.refuse(&["push"], "HEAD is detached");
}

#[test]
fn fetch_handles_directory_to_file_and_file_to_directory_ref_transitions() {
    let repo = Repo::new();
    let blob = object("blob", b"ref transition\n");
    let tree = object(
        "tree",
        json!({"entries":[{"name":"f.txt","object_type":"blob","object_hash":blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let commit_a = object(
        "commit",
        json!({"message":"a","tree":tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );
    let commit_b = object(
        "commit",
        json!({"message":"b","tree":tree["hash"],"parents":[commit_a["hash"]]})
            .to_string()
            .as_bytes(),
    );
    let refs_dir_to_file = json!({"branches":[{"branch":"team","commitHash":commit_a["hash"]}]});
    let refs_file_to_dir =
        json!({"branches":[{"branch":"team/next","commitHash":commit_b["hash"]}]});

    let (origin, handle) = server(vec![
        (200, refs_dir_to_file),
        (200, json!({"objects":[commit_a]})),
        (200, json!({"objects":[tree]})),
        (200, json!({"objects":[blob]})),
        (200, refs_file_to_dir),
        (200, json!({"objects":[commit_b]})),
    ]);
    repo.remote(&origin, &origin);

    // 1. Directory -> File: origin/team/topic exists locally, remote now advertises `team`.
    repo.put(".rusty/refs/remotes/origin/team/topic", "stale-hash");
    repo.run(&["fetch"]);
    assert!(repo.root.join(".rusty/refs/remotes/origin/team").is_file());
    assert!(
        !repo
            .root
            .join(".rusty/refs/remotes/origin/team/topic")
            .exists()
    );
    assert_eq!(
        repo.read(".rusty/refs/remotes/origin/team"),
        commit_a["hash"].as_str().unwrap().as_bytes()
    );

    // 2. File -> Directory: origin/team exists locally as a file, remote now advertises `team/next`.
    repo.run(&["fetch"]);
    assert!(repo.root.join(".rusty/refs/remotes/origin/team").is_dir());
    assert!(
        repo.root
            .join(".rusty/refs/remotes/origin/team/next")
            .is_file()
    );
    assert_eq!(
        repo.read(".rusty/refs/remotes/origin/team/next"),
        commit_b["hash"].as_str().unwrap().as_bytes()
    );

    let _ = handle.join().unwrap();
}

#[cfg(unix)]
#[test]
fn fetch_rejects_symlink_under_remote_tracking_refs() {
    let repo = Repo::new();
    let blob = object("blob", b"x\n");
    let tree = object(
        "tree",
        json!({"entries":[{"name":"x","object_type":"blob","object_hash":blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let commit = object(
        "commit",
        json!({"message":"c","tree":tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );
    let refs = json!({"branches":[{"branch":"team","commitHash":commit["hash"]}]});
    let (origin, handle) = server(vec![(200, refs)]);
    repo.remote(&origin, &origin);

    let remotes_dir = repo.root.join(".rusty/refs/remotes/origin");
    fs::create_dir_all(&remotes_dir).unwrap();
    let target = repo.root.join("outside-target");
    fs::write(&target, b"keep").unwrap();
    std::os::unix::fs::symlink(&target, remotes_dir.join("team")).unwrap();

    repo.refuse(&["fetch"], "Unsafe tracking ref");
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    let _ = handle.join().unwrap();
}

#[test]
fn login_falls_back_through_404_to_verify_token_with_0600_creds() {
    use std::process::Stdio;
    let repo = Repo::new();
    let (origin, handle) = server(vec![
        (404, json!({"message":"not found"})),
        (404, json!({"message":"not found"})),
        (200, json!({"ok":true})),
    ]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&repo.root)
        .env("HOME", &repo.home)
        .env("USERPROFILE", &repo.home)
        .args(["login", "--server", &origin])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"alice@example.org\nsecret-pat\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "login failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let requests = handle.join().unwrap();
    assert!(requests[0].starts_with("post /api/v1/auth/cli/login "));
    assert!(requests[1].starts_with("post /api/v1/auth/cli-login "));
    assert!(requests[2].starts_with("post /auth/verify-token "));
    assert!(requests[2].contains("secret-pat"));

    let creds_path = repo.home.join(".rusty/credentials.json");
    assert!(creds_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&creds_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn remote_add_validates_names_urls_and_malformed_config() {
    let repo = Repo::new();
    repo.refuse(
        &["remote", "add", "../evil", "https://example.org"],
        "unsafe",
    );
    repo.refuse(
        &["remote", "add", "origin", "http://evil.example.org/repo"],
        "HTTPS",
    );
    repo.refuse(
        &[
            "remote",
            "add",
            "origin",
            "https://user:pass@example.org/repo",
        ],
        "credentials",
    );
    repo.refuse(
        &["remote", "add", "origin", "https://example.org/repo?x=1"],
        "queries",
    );

    repo.put(".rusty/config", r#"{"kg":{"enabled":true}}"#);
    repo.run(&["remote", "add", "origin", "https://example.org/repo"]);
    let cfg: Value = serde_json::from_slice(&repo.read(".rusty/config")).unwrap();
    assert_eq!(cfg["remotes"]["origin"], "https://example.org/repo");
    assert_eq!(cfg["kg"]["enabled"], true);

    repo.put(".rusty/config", r#"{"remotes":[]}"#);
    repo.refuse(
        &["remote", "add", "origin", "https://example.org/repo"],
        "JSON object",
    );
}

#[test]
fn login_retains_credentials_across_multiple_servers() {
    use std::process::Stdio;
    let repo = Repo::new();
    let (origin_a, handle_a) = server(vec![
        (200, json!({"data":{"user":{"username":"alice"}}})),
        (200, json!({"branches":[]})),
    ]);
    let (origin_b, handle_b) = server(vec![(200, json!({"data":{"user":{"username":"bob"}}}))]);

    for (origin, line) in [
        (&origin_a, "alice@a.org\npat-a\n"),
        (&origin_b, "bob@b.org\npat-b\n"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rusty"))
            .current_dir(&repo.root)
            .env("HOME", &repo.home)
            .env("USERPROFILE", &repo.home)
            .args(["login", "--server", origin])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let whoami = repo.command(&["whoami"]);
    assert!(whoami.status.success());
    let whoami_out = String::from_utf8_lossy(&whoami.stdout);
    assert!(whoami_out.contains("bob@b.org"));
    assert!(whoami_out.contains(&origin_a));

    // Fetch against Server A must still use Server A's token (`pat-a`), not `pat-b`.
    repo.put(
        ".rusty/config",
        json!({"remotes":{"origin":format!("{origin_a}/repo")}}).to_string(),
    );
    repo.run(&["fetch"]);
    let reqs_a = handle_a.join().unwrap();
    let _ = handle_b.join().unwrap();
    assert!(reqs_a[1].contains("x-rusty-token: pat-a"));
}

#[test]
fn push_uses_typed_existence_check_on_cross_type_digest_collision() {
    let repo = Repo::new();
    repo.stage("file", "payload");
    repo.run(&["commit", "-m", "tip"]);
    let tip = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();
    let commit: Value =
        serde_json::from_slice(&repo.read(&format!(".rusty/objects/commits/{tip}"))).unwrap();
    let tree_hash = commit["tree"].as_str().unwrap().to_string();
    let blob_hash = hash(b"payload");

    // Server claims `tree_hash` exists only as a `blob` (cross-type collision);
    // client must still upload the `tree` object while skipping `commit` and `blob`.
    let check = json!({
        "existing": [tip, tree_hash, blob_hash],
        "missing": [],
        "existing_typed": {
            tip.clone(): ["commit"],
            tree_hash.clone(): ["blob"],
            blob_hash: ["blob"],
        }
    });
    let (origin, handle) = server(vec![(200, check), (200, json!({})), (200, json!({}))]);
    repo.remote(&origin, &origin);
    repo.run(&["push"]);

    let requests = handle.join().unwrap();
    let upload: Value =
        serde_json::from_str(requests[1].split_once("\r\n\r\n").unwrap().1).unwrap();
    let tree_bytes = repo.read(&format!(".rusty/objects/trees/{tree_hash}"));
    assert_eq!(upload, json!({"objects":[object("tree", &tree_bytes)]}));
}

#[test]
fn remote_management_list_set_url_rename_show_and_remove() {
    let repo = Repo::new();
    repo.run(&["remote", "add", "upstream", "https://a.example/repo"]);
    repo.run(&["remote", "add", "origin", "https://b.example/repo"]);

    let list_plain = repo.command(&["remote"]);
    assert!(list_plain.status.success());
    assert_eq!(
        String::from_utf8_lossy(&list_plain.stdout),
        "origin\nupstream\n"
    );

    let list_verbose = repo.command(&["remote", "list", "-v"]);
    assert!(list_verbose.status.success());
    assert_eq!(
        String::from_utf8_lossy(&list_verbose.stdout),
        "origin\thttps://b.example/repo\nupstream\thttps://a.example/repo\n"
    );

    repo.run(&["remote", "set-url", "upstream", "https://c.example/repo"]);
    repo.refuse(
        &["remote", "set-url", "missing", "https://c.example/repo"],
        "not found",
    );

    repo.put(".rusty/refs/remotes/upstream/dev", "0".repeat(64));
    repo.run(&["remote", "rename", "upstream", "mirror"]);
    assert!(!repo.root.join(".rusty/refs/remotes/upstream").exists());
    assert!(repo.root.join(".rusty/refs/remotes/mirror/dev").is_file());

    let show = repo.command(&["remote", "show", "mirror"]);
    assert!(show.status.success());
    let show_text = String::from_utf8_lossy(&show.stdout);
    assert!(show_text.contains("https://c.example/repo"));
    assert!(show_text.contains("dev"));

    repo.run(&["remote", "remove", "mirror"]);
    assert!(!repo.root.join(".rusty/refs/remotes/mirror").exists());
    let after = repo.command(&["remote"]);
    assert_eq!(String::from_utf8_lossy(&after.stdout), "origin\n");
}

#[test]
fn non_interactive_login_whoami_json_and_per_server_logout() {
    use std::process::Stdio;
    let repo = Repo::new();
    let (origin_a, handle_a) = server(vec![(200, json!({"data":{"user":{"username":"alice"}}}))]);
    let (origin_b, handle_b) = server(vec![(200, json!({"data":{"user":{"username":"bob"}}}))]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&repo.root)
        .env("HOME", &repo.home)
        .env("USERPROFILE", &repo.home)
        .args([
            "login",
            "--server",
            &origin_a,
            "--email",
            "alice@a.org",
            "--token-stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"pat-secret-a\n")
        .unwrap();
    let out_a = child.wait_with_output().unwrap();
    assert!(
        out_a.status.success(),
        "{}",
        String::from_utf8_lossy(&out_a.stderr)
    );

    let out_b = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(&repo.root)
        .env("HOME", &repo.home)
        .env("USERPROFILE", &repo.home)
        .env("RUSTY_TOKEN", "pat-secret-b")
        .args(["login", "--server", &origin_b, "--email", "bob@b.org"])
        .output()
        .unwrap();
    assert!(
        out_b.status.success(),
        "{}",
        String::from_utf8_lossy(&out_b.stderr)
    );

    let whoami = repo.command(&["whoami", "--json"]);
    assert!(whoami.status.success());
    let whoami_raw = String::from_utf8_lossy(&whoami.stdout);
    assert!(!whoami_raw.contains("pat-secret-a"));
    assert!(!whoami_raw.contains("pat-secret-b"));
    let parsed: Value = serde_json::from_str(&whoami_raw).unwrap();
    assert_eq!(parsed["authenticated"], true);
    assert_eq!(parsed["active"]["email"], "bob@b.org");
    assert_eq!(parsed["servers"].as_array().unwrap().len(), 2);

    repo.run(&["logout", "--server", &origin_b]);
    let after_partial: Value =
        serde_json::from_slice(&repo.command(&["whoami", "--json"]).stdout).unwrap();
    assert_eq!(after_partial["authenticated"], true);
    assert_eq!(after_partial["active"]["email"], "alice@a.org");
    assert_eq!(after_partial["servers"].as_array().unwrap().len(), 1);

    repo.run(&["logout", "--all"]);
    let after_all: Value =
        serde_json::from_slice(&repo.command(&["whoami", "--json"]).stdout).unwrap();
    assert_eq!(after_all["authenticated"], false);

    let _ = handle_a.join().unwrap();
    let _ = handle_b.join().unwrap();
}

#[test]
fn multi_remote_fetch_dry_run_branch_filter_push_options_and_upstreams() {
    let repo = Repo::new();
    repo.stage("file.txt", "base\n");
    repo.run(&["commit", "-m", "base"]);
    let main_tip = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();

    let dev_blob = object("blob", b"dev branch\n");
    let dev_tree = object(
        "tree",
        json!({"entries":[{"name":"dev.txt","object_type":"blob","object_hash":dev_blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let dev_commit = object(
        "commit",
        json!({"message":"dev","tree":dev_tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );
    let refs = json!({
        "branches": [
            {"branch": "dev", "commitHash": dev_commit["hash"]},
            {"branch": "other", "commitHash": dev_commit["hash"]},
        ]
    });

    let commit_main_obj: Value =
        serde_json::from_slice(&repo.read(&format!(".rusty/objects/commits/{main_tip}"))).unwrap();
    let tree_main_hash = commit_main_obj["tree"].as_str().unwrap().to_string();
    let blob_main_hash = hash(b"base\n");
    let check_all_present = json!({
        "existing": [main_tip, tree_main_hash, blob_main_hash],
        "missing": []
    });
    let check_dev_present = json!({
        "existing": [dev_commit["hash"], dev_tree["hash"], dev_blob["hash"]],
        "missing": []
    });

    let (origin, handle) = server(vec![
        (200, refs.clone()),
        (200, refs),
        (200, json!({"objects":[dev_commit]})),
        (200, json!({"objects":[dev_tree]})),
        (200, json!({"objects":[dev_blob]})),
        (200, check_all_present.clone()),
        (200, check_all_present.clone()),
        (200, json!({})),
        (200, check_dev_present),
        (200, json!({})),
        (200, check_all_present),
        (200, json!({})),
    ]);

    let creds = json!({"server":origin,"email":"t@example.org","token":"pat"});
    fs::write(repo.home.join(".rusty/credentials.json"), creds.to_string()).unwrap();
    repo.run(&["remote", "add", "upstream", &format!("{origin}/repo")]);

    // 1. Dry-run fetch writes nothing on disk.
    repo.run(&["fetch", "upstream", "--dry-run"]);
    assert!(!repo.root.join(".rusty/refs/remotes/upstream").exists());

    // 2. Branch-filtered fetch leaves existing `upstream/other` tracking ref intact.
    repo.put(".rusty/refs/remotes/upstream/other", "a".repeat(64));
    repo.run(&["fetch", "upstream", "--branch", "dev"]);
    assert!(repo.root.join(".rusty/refs/remotes/upstream/dev").is_file());
    assert!(
        repo.root
            .join(".rusty/refs/remotes/upstream/other")
            .is_file()
    );

    let branches_r = repo.command(&["branch", "-r"]);
    let branch_text = String::from_utf8_lossy(&branches_r.stdout);
    assert!(branch_text.contains("upstream/dev"));
    assert!(branch_text.contains("upstream/other"));

    // 3. Checkout auto-tracks unique non-origin branch and records upstream.
    repo.run(&["checkout", "dev"]);
    assert_eq!(repo.read("dev.txt"), b"dev branch\n");
    let cfg: Value = serde_json::from_slice(&repo.read(".rusty/config")).unwrap();
    assert_eq!(cfg["upstreams"]["dev"], "upstream");

    // 4. Push dry-run, push -u, and push --all.
    repo.run(&["checkout", "main"]);
    repo.run(&["push", "upstream", "--dry-run"]);
    assert!(!repo.root.join(".rusty/refs/remotes/upstream/main").exists());

    repo.run(&["push", "upstream", "main", "-u"]);
    assert_eq!(
        repo.read(".rusty/refs/remotes/upstream/main"),
        main_tip.as_bytes()
    );
    let cfg_after: Value = serde_json::from_slice(&repo.read(".rusty/config")).unwrap();
    assert_eq!(cfg_after["upstreams"]["main"], "upstream");

    repo.run(&["push", "--all", "upstream"]);
    let requests = handle.join().unwrap();
    assert!(requests[7].starts_with("post /repo/refs "));
    assert!(requests[9].starts_with("post /repo/refs "));
    assert!(requests[11].starts_with("post /repo/refs "));
}

#[test]
fn pull_supports_remote_branch_ff_only_and_rebase() {
    let repo = Repo::new();
    repo.stage("shared.txt", "base\n");
    repo.run(&["commit", "-m", "base"]);
    let base_hash = String::from_utf8(repo.read(".rusty/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string();

    // Diverge locally.
    repo.stage("local.txt", "local\n");
    repo.run(&["commit", "-m", "local"]);

    // Remote advances from base_hash with a disjoint file.
    let remote_blob = object("blob", b"remote\n");
    let base_blob = object("blob", b"base\n");
    let remote_tree = object(
        "tree",
        json!({"entries":[
            {"name":"remote.txt","object_type":"blob","object_hash":remote_blob["hash"]},
            {"name":"shared.txt","object_type":"blob","object_hash":base_blob["hash"]},
        ]})
        .to_string()
        .as_bytes(),
    );
    let remote_commit = object(
        "commit",
        json!({"message":"remote","tree":remote_tree["hash"],"parents":[base_hash]})
            .to_string()
            .as_bytes(),
    );
    let refs = json!({"branches":[{"branch":"main","commitHash":remote_commit["hash"]}]});

    let (origin, handle) = server(vec![
        (200, refs.clone()),
        (200, json!({"objects":[remote_commit]})),
        (200, json!({"objects":[remote_tree]})),
        (200, json!({"objects":[remote_blob]})),
        (200, refs),
    ]);
    let creds = json!({"server":origin,"email":"t@example.org","token":"pat"});
    fs::write(repo.home.join(".rusty/credentials.json"), creds.to_string()).unwrap();
    repo.run(&["remote", "add", "upstream", &format!("{origin}/repo")]);

    repo.refuse(&["pull", "upstream", "main", "--ff-only"], "fast-forward");
    repo.run(&["pull", "upstream", "main", "--rebase"]);
    assert_eq!(repo.read("local.txt"), b"local\n");
    assert_eq!(repo.read("remote.txt"), b"remote\n");
    let _ = handle.join().unwrap();
}

#[test]
fn clone_supports_branch_and_no_checkout() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".rusty")).unwrap();
    let work = tempfile::tempdir().unwrap();

    let main_blob = object("blob", b"main\n");
    let main_tree = object(
        "tree",
        json!({"entries":[{"name":"main.txt","object_type":"blob","object_hash":main_blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let main_commit = object(
        "commit",
        json!({"message":"main","tree":main_tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );

    let dev_blob = object("blob", b"dev\n");
    let dev_tree = object(
        "tree",
        json!({"entries":[{"name":"dev.txt","object_type":"blob","object_hash":dev_blob["hash"]}]})
            .to_string()
            .as_bytes(),
    );
    let dev_commit = object(
        "commit",
        json!({"message":"dev","tree":dev_tree["hash"],"parents":[]})
            .to_string()
            .as_bytes(),
    );
    let refs = json!({
        "branches": [
            {"branch": "main", "commitHash": main_commit["hash"]},
            {"branch": "dev", "commitHash": dev_commit["hash"]},
        ]
    });

    let (origin, handle) = server(vec![
        (200, refs.clone()),
        (200, json!({"objects":[dev_commit, main_commit]})),
        (200, json!({"objects":[dev_tree, main_tree]})),
        (200, json!({"objects":[dev_blob, main_blob]})),
        (200, refs.clone()),
        (200, json!({"objects":[dev_commit, main_commit]})),
        (200, json!({"objects":[dev_tree, main_tree]})),
        (200, json!({"objects":[dev_blob, main_blob]})),
        (200, refs),
        (200, json!({"objects":[dev_commit, main_commit]})),
        (200, json!({"objects":[dev_tree, main_tree]})),
        (200, json!({"objects":[dev_blob, main_blob]})),
    ]);
    let creds = json!({"server":origin,"email":"t@example.org","token":"pat"});
    fs::write(
        home.path().join(".rusty/credentials.json"),
        creds.to_string(),
    )
    .unwrap();

    // 1. Missing --branch cleans up cloned directory.
    let bad = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(work.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("RUSTY_KG", "0")
        .args([
            "clone",
            &format!("{origin}/repo"),
            "missing-b",
            "-b",
            "nope",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!work.path().join("missing-b").exists());

    // 2. -b dev checks out dev instead of main.
    let dev_out = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(work.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("RUSTY_KG", "0")
        .args(["clone", &format!("{origin}/repo"), "dev-clone", "-b", "dev"])
        .output()
        .unwrap();
    assert!(
        dev_out.status.success(),
        "{}",
        String::from_utf8_lossy(&dev_out.stderr)
    );
    assert!(work.path().join("dev-clone/dev.txt").is_file());
    assert!(!work.path().join("dev-clone/main.txt").exists());

    // 3. --no-checkout fetches tracking refs without creating worktree files.
    let no_co = Command::new(env!("CARGO_BIN_EXE_rusty"))
        .current_dir(work.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("RUSTY_KG", "0")
        .args(["clone", &format!("{origin}/repo"), "no-co", "--no-checkout"])
        .output()
        .unwrap();
    assert!(
        no_co.status.success(),
        "{}",
        String::from_utf8_lossy(&no_co.stderr)
    );
    assert!(
        work.path()
            .join("no-co/.rusty/refs/remotes/origin/main")
            .is_file()
    );
    assert!(!work.path().join("no-co/main.txt").exists());
    assert!(!work.path().join("no-co/dev.txt").exists());

    let _ = handle.join().unwrap();
}
