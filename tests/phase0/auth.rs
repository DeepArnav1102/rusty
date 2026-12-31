use super::{Repo, Value, fs, json, server};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

fn cli(r: &Repo) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rusty"));
    cmd.current_dir(&r.root)
        .env("HOME", &r.home)
        .env("USERPROFILE", &r.home)
        .env_remove("RUSTY_TOKEN")
        .env_remove("RUSTY_EMAIL")
        .env_remove("RUSTY_SERVER")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}
fn login(r: &Repo, url: &str, email: &str, token: &str) -> Output {
    let mut child = cli(r)
        .args(["login", "--server", url, "--email", email, "--token-stdin"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
    let out = child.wait_with_output().unwrap();
    for stream in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(token));
    }
    out
}
fn ok(out: Output) -> Output {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}
fn account(r: &Repo, extra: &[&str]) -> Value {
    let args = [&["whoami", "--json"][..], extra].concat();
    serde_json::from_slice(&ok(r.command(&args)).stdout).unwrap()
}

#[test]
fn login_shows_the_hosted_default_before_prompting_for_credentials() {
    let r = Repo::new();
    let out = cli(&r).arg("login").stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Server: https://rustygoobackend.onrender.com\nEmail: "),
        "{stderr}"
    );
    assert!(!r.home.join(".rusty/credentials.json").exists());
}

#[test]
fn server_override_alone_supports_saved_login_and_rustygoo_repo_paths() {
    let r = Repo::new();
    let (url, handle) = server(vec![
        (
            200,
            json!({"success":true, "data":{"user":{"username":"alice"}}}),
        ),
        (200, json!({"success":true, "branches":[]})),
    ]);
    let mut child = cli(&r)
        .env("RUSTY_SERVER", &url)
        .args(["login", "--email", "alice@example.org", "--token-stdin"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "git_pat_example").unwrap();
    ok(child.wait_with_output().unwrap());
    r.run(&[
        "remote",
        "add",
        "origin",
        &format!("{url}/api/v1/repos/alice/demo"),
    ]);
    r.run(&["fetch"]);
    let requests = handle.join().unwrap();
    assert!(requests[0].starts_with("post /api/v1/auth/cli/login "));
    assert!(requests[1].starts_with("get /api/v1/repos/alice/demo/refs "));
    assert!(requests[1].contains("authorization: bearer git_pat_example"));
}

#[test]
fn fallback_only_on_two_not_found_responses_and_private_storage() {
    let r = Repo::new();
    let (url, handle) = server(vec![
        (404, json!({})),
        (404, json!({})),
        (200, json!({"valid":true})),
        (200, json!({"data":{"user":{"username":"verified"}}})),
    ]);
    ok(login(&r, &url, "one@example.org", "example-secret"));
    let path = r.home.join(".rusty/credentials.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(path.is_file());
    assert_eq!(
        account(&r, &[]),
        json!({"verified":true,"email":"one@example.org","username":"verified","server":url})
    );
    let requests = handle.join().unwrap();
    assert!(requests[0].starts_with("post /api/v1/auth/cli/login "));
    assert!(requests[1].starts_with("post /api/v1/auth/cli-login "));
    assert!(requests[2].starts_with("post /auth/verify-token "));
    assert!(requests[2].contains("\"token\":\"example-secret\""));
    assert!(requests[3].contains("\"pat\":\"example-secret\""));
}

#[test]
fn rejection_preserves_existing_session_and_never_prints_server_body() {
    let r = Repo::new();
    let (url, handle) = server(vec![
        (200, json!({"success":true})),
        (401, json!({"message":"rejected-token"})),
        (200, json!({"valid":false})),
        (403, json!({"message":"stored-token"})),
    ]);
    ok(login(&r, &url, "one@example.org", "stored-token"));
    let path = r.home.join(".rusty/credentials.json");
    let before = fs::read(&path).unwrap();
    let rejected = login(&r, &url, "one@example.org", "rejected-token");
    assert!(!rejected.status.success());
    let message = String::from_utf8_lossy(&rejected.stderr);
    assert!(message.contains("401 Unauthorized") && message.contains("account email"));
    assert!(message.contains("request ID: test-request-123"));
    assert!(
        !login(&r, &url, "one@example.org", "unverified-token")
            .status
            .success()
    );
    let out = r.command(&["whoami", "--json"]);
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"verified":false})
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("stored-token"));
    assert_eq!(before, fs::read(path).unwrap());
    assert!(
        handle
            .join()
            .unwrap()
            .iter()
            .all(|s| s.starts_with("post /api/v1/auth/cli/login "))
    );
}

#[test]
fn multiple_servers_and_accounts_migrate_legacy_and_scope_logout() {
    let r = Repo::new();
    let success = (200, json!({"valid":true}));
    let (a, first) = server(vec![
        success.clone(),
        success.clone(),
        (200, json!({"branches":[]})),
        success.clone(),
    ]);
    let (b, second) = server(vec![success.clone(), success]);
    r.remote(&a, &a);
    ok(login(&r, &a, "two@example.org", "second-secret"));
    ok(login(&r, &b, "three@example.org", "third-secret"));
    assert_eq!(account(&r, &[])["email"], "three@example.org");
    assert_eq!(
        account(&r, &["--server", &a, "--account", "test@example.org"])["email"],
        "test@example.org"
    );
    r.run(&["fetch"]);
    r.run(&["logout", "--server", &a, "--account", "two@example.org"]);
    assert_eq!(account(&r, &["--server", &a])["email"], "test@example.org");
    r.run(&["logout", "--server", &a]);
    r.refuse(&["fetch"], "does not match");
    let saved = fs::read_to_string(r.home.join(".rusty/credentials.json")).unwrap();
    assert!(
        !saved.contains("test-secret")
            && !saved.contains("second-secret")
            && saved.contains("third-secret")
    );
    r.run(&["logout", "--all"]);
    assert!(!r.home.join(".rusty/credentials.json").exists());
    let requests = first.join().unwrap();
    assert!(requests[2].contains("authorization: bearer second-secret"));
    assert!(requests[3].contains("test-secret"));
    assert!(
        second
            .join()
            .unwrap()
            .iter()
            .all(|req| req.contains("third-secret"))
    );
}

#[test]
fn environment_is_ephemeral_and_bound_to_an_explicit_server() {
    let r = Repo::new();
    let (url, handle) = server(vec![
        (200, json!({"success":true})),
        (200, json!({"valid":true})),
        (200, json!({"branches":[]})),
    ]);
    let run = |args: &[&str]| {
        cli(&r)
            .env("RUSTY_EMAIL", "env@example.org")
            .env("RUSTY_SERVER", &url)
            .env("RUSTY_TOKEN", "session-secret")
            .args(args)
            .output()
            .unwrap()
    };
    ok(run(&["login"]));
    let out = ok(run(&["whoami", "--json"]));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["email"],
        "env@example.org"
    );
    r.run(&["remote", "add", "origin", &format!("{url}/repo")]);
    ok(run(&["fetch"]));
    assert!(
        !run(&["login", "--server", "http://127.0.0.1:1"])
            .status
            .success()
    );
    assert!(
        !cli(&r)
            .env("RUSTY_TOKEN", "session-secret")
            .args(["fetch"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!r.home.join(".rusty/credentials.json").exists());
    assert!(
        handle
            .join()
            .unwrap()
            .iter()
            .all(|req| req.contains("session-secret"))
    );
}

#[test]
fn malformed_storage_and_missing_email_are_refused() {
    let r = Repo::new();
    let file = r.home.join(".rusty/credentials.json");
    fs::write(&file, "broken").unwrap();
    r.refuse(&["logout"], "Invalid credentials");
    r.refuse(&["login", "--token-stdin"], "--email");
    assert_eq!(fs::read(file).unwrap(), b"broken");
}

#[cfg(unix)]
#[test]
fn symlinked_credentials_are_never_read_or_replaced() {
    let r = Repo::new();
    let file = r.home.join(".rusty/credentials.json");
    let other = r.home.join("other");
    fs::write(&other, "preserve").unwrap();
    std::os::unix::fs::symlink(&other, &file).unwrap();
    r.refuse(&["logout", "--all"], "symlink");
    assert!(file.is_symlink());
    assert_eq!(fs::read(other).unwrap(), b"preserve");
}

#[cfg(target_os = "linux")]
#[test]
fn terminal_hides_pat_and_restores_echo_on_success_and_cancel() {
    use std::{
        io::Read,
        os::fd::{AsRawFd, FromRawFd},
    };
    let r = Repo::new();
    let (url, handle) = server(vec![(200, json!({"success":true})); 2]);
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: openpty initializes the two output descriptors on success;
    // all optional name and terminal settings pointers are null.
    let (mut master, slave) = unsafe {
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null()
            ),
            0
        );
        (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave))
    };
    let echo = || {
        let mut settings = std::mem::MaybeUninit::uninit();
        // SAFETY: slave is live and successful tcgetattr initializes settings.
        unsafe {
            assert_eq!(libc::tcgetattr(slave.as_raw_fd(), settings.as_mut_ptr()), 0);
            settings.assume_init().c_lflag & libc::ECHO != 0
        }
    };
    for (input, error) in [
        ("\x03", Some("Login cancelled")),
        ("\r", Some("No personal access token received")),
        ("two words\r", Some("without spaces")),
        ("  interactive-secret \r", None),
        ("\x1b[200~ git_pat_pasted\n\x1b[201~\r", None),
    ] {
        assert!(echo());
        let mut child = cli(&r)
            .args(["login", "--server", &url, "--email", "one@example.org"])
            .stdin(slave.try_clone().unwrap())
            .spawn()
            .unwrap();
        let mut prompt = [0; 23];
        child
            .stderr
            .as_mut()
            .unwrap()
            .read_exact(&mut prompt)
            .unwrap();
        assert_eq!(&prompt, b"Personal access token: ");
        assert!(!echo());
        master.write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), error.is_none(), "{stderr}");
        if let Some(error) = error {
            assert!(stderr.contains(error), "{stderr}");
        }
        for stream in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(stream);
            assert!(!text.contains("git_pat_pasted") && !text.contains("interactive-secret"));
        }
        assert!(echo());
    }
    let requests = handle.join().unwrap();
    assert!(requests[0].contains("\"pat\":\"interactive-secret\""));
    assert!(requests[1].contains("\"pat\":\"git_pat_pasted\""));
}

#[test]
fn connection_failure_does_not_retry_another_endpoint() {
    use std::net::TcpListener;
    let r = Repo::new();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let mut child = cli(&r)
        .args([
            "login",
            "--server",
            &url,
            "--email",
            "one@example.org",
            "--token-stdin",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "test-secret").unwrap();
    let (stream, _) = socket.accept().unwrap();
    drop(stream);
    // A second connection would make the client block on an unanswered request.
    socket.set_nonblocking(true).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(!r.home.join(".rusty/credentials.json").exists());
}

#[test]
fn simultaneous_logins_are_preserved_and_plain_logout_removes_one() {
    let r = Repo::new();
    let (a, first) = server(vec![(200, json!({"success":true}))]);
    let (b, second) = server(vec![(200, json!({"success":true}))]);
    std::thread::scope(|scope| {
        scope.spawn(|| ok(login(&r, &a, "one@example.org", "secret-one")));
        scope.spawn(|| ok(login(&r, &b, "two@example.org", "secret-two")));
    });
    first.join().unwrap();
    second.join().unwrap();
    let path = r.home.join(".rusty/credentials.json");
    let stored = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
    let before = stored();
    assert_eq!(before["profiles"].as_array().unwrap().len(), 2);
    r.run(&["logout"]);
    assert_eq!(stored()["profiles"], json!([before["profiles"][0]]));
    r.run(&["logout"]);
    assert!(!path.exists());
}
