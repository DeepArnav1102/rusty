//! Scripting and prompt contracts. Bound subprocess time even with stdin open.
#[path = "support/repo.rs"]
mod fixture;
use fixture::Repo;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, Write},
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

fn cli(r: &Repo) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rusty"));
    cmd.current_dir(&r.root)
        .env("HOME", &r.home)
        .env("USERPROFILE", &r.home)
        .env("RUSTY_KG", "0")
        .env("RUSTY_GLOBAL_IGNORE", "");
    for key in [
        "RUSTY_TOKEN",
        "RUSTY_EMAIL",
        "RUSTY_SERVER",
        "RUSTY_SEQUENCE_EDITOR",
        "GIT_SEQUENCE_EDITOR",
        "RUSTY_EDITOR",
        "GIT_EDITOR",
        "VISUAL",
        "EDITOR",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn run(cmd: &mut Command, args: &[&str], stdin: Stdio, input: Option<&[u8]>, code: i32) -> Output {
    // Files let the child finish even when a preview exceeds the pipe buffer.
    let mut stdout = tempfile::tempfile().unwrap();
    let mut stderr = tempfile::tempfile().unwrap();
    let mut child = cmd
        .args(args)
        .stdin(stdin)
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap())
        .spawn()
        .unwrap();
    if let Some(data) = input {
        child.stdin.take().unwrap().write_all(data).unwrap();
    }
    let until = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("command blocked: {args:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let bytes = |file: &mut fs::File| {
        file.rewind().unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        data
    };
    let out = Output {
        status,
        stdout: bytes(&mut stdout),
        stderr: bytes(&mut stderr),
    };
    assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
    out
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

fn snapshot(r: &Repo) -> BTreeMap<PathBuf, Vec<u8>> {
    walkdir::WalkDir::new(&r.root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            (
                e.path().strip_prefix(&r.root).unwrap().to_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn history() -> Repo {
    let r = Repo::new();
    r.base();
    r.stage("file", "second\n");
    r.run(&["commit", "-m", "second"]);
    r
}

#[test]
fn reset_and_recovery_refusals_and_previews_preserve_every_file() {
    let r = history();
    for args in [
        &["reset", "--hard", "HEAD^"][..],
        &["recover", "reset", "--hard"],
    ] {
        r.put(".rusty/operations/leftover/backup", "keep until confirmed");
        let before = snapshot(&r);
        for flags in [
            &["--dry-run"][..],
            &["--dry-run", "--json", "--yes"],
            &[],
            &["--json"],
        ] {
            let preview = flags.contains(&"--dry-run");
            let out = run(
                &mut cli(&r),
                &[args, flags].concat(),
                Stdio::piped(),
                Some(b"yes\n"),
                if preview { 0 } else { 1 },
            );
            if !preview {
                assert!(String::from_utf8_lossy(&out.stderr).contains("--yes"));
                if flags.contains(&"--json") {
                    assert!(out.stdout.is_empty());
                }
            } else if flags.contains(&"--json") {
                assert_eq!(json(&out)["dry_run"], true);
            }
            assert_eq!(before, snapshot(&r), "{args:?} {flags:?}");
        }
        let out = run(
            &mut cli(&r),
            &[args, &["--json", "--yes"]].concat(),
            Stdio::null(),
            None,
            0,
        );
        assert_eq!(json(&out)["dry_run"], false);
        assert_eq!(
            r.read("file"),
            if args[0] == "reset" {
                b"base".as_slice()
            } else {
                b"second\n"
            }
        );
    }
}

#[test]
fn pending_journal_blocks_implicit_recovery_in_both_formats() {
    let r = history();
    r.put(".rusty/operations/active.json", "incomplete");
    let before = snapshot(&r);
    for args in [&["reset", "--hard"][..], &["recover", "reset"]] {
        for flags in [
            &["--json"][..],
            &[],
            &["--yes", "--dry-run"],
            &["--dry-run", "--json"],
        ] {
            r.refuse(&[args, flags].concat(), "recovery required");
            assert_eq!(snapshot(&r), before);
        }
    }
}

#[test]
fn local_previews_preserve_worktree_index_refs_and_objects() {
    let r = history();
    r.put("draft", "new content");
    let before = snapshot(&r);
    for args in [
        &["add", "--dry-run", "draft"][..],
        &["rm", "--dry-run", "file"],
        &["mv", "--dry-run", "file", "moved"],
        &["clean", "-nfi", "draft"],
        &["merge", "--dry-run", "topic"],
        &["rebase", "--dry-run", "--json", "topic"],
        &["gc", "--dry-run"],
        &["prune", "--dry-run"],
        &["reflog", "expire", "--dry-run", "--expire", "now"],
    ] {
        let out = run(&mut cli(&r), args, Stdio::piped(), None, 0);
        if args.contains(&"--json") {
            json(&out);
        }
        assert_eq!(snapshot(&r), before, "{args:?}");
    }
}

#[test]
fn json_readers_do_not_wait_for_input_or_write_to_repository() {
    let r = history();
    let before = snapshot(&r);
    for args in [
        &["status", "--json"][..],
        &["log", "--json"],
        &["show", "--json", "HEAD"],
        &["diff", "--json"],
        &["blame", "--json", "file"],
        &["reflog", "--json"],
        &["fsck", "--json"],
        &["recover", "reset", "--list", "--json"],
    ] {
        json(&run(&mut cli(&r), args, Stdio::piped(), None, 0));
    }
    let out = run(
        &mut cli(&r),
        &["check-ignore", "--stdin", "--json", "--non-matching"],
        Stdio::piped(),
        Some(b"file\n"),
        1,
    );
    assert_eq!(json(&out)[0]["ignored"], false);
    for args in [
        &["blame", "--json"][..],
        &["rebase", "--json"],
        &["rebase"],
        &["blame"],
    ] {
        let out = run(&mut cli(&r), args, Stdio::piped(), None, 1);
        assert!(out.stdout.is_empty());
    }
    assert_eq!(snapshot(&r), before);
}

#[test]
fn explicit_prompts_handle_eof_quit_and_piped_selections() {
    let r = history();
    r.put("draft", "keep");
    r.put("file", "changed");
    let before = snapshot(&r);
    for args in [
        &["clean", "-i", "draft"][..],
        &["add", "-i", "file"],
        &["restore", "-p", "file"],
    ] {
        run(&mut cli(&r), args, Stdio::null(), None, 1);
        run(&mut cli(&r), args, Stdio::piped(), Some(b"q\n"), 1);
        run(&mut cli(&r), args, Stdio::piped(), Some(b"n\n"), 0);
        assert_eq!(snapshot(&r), before);
    }
    run(
        &mut cli(&r),
        &["add", "-i", "file"],
        Stdio::piped(),
        Some(b"y\n"),
        0,
    );
    assert_ne!(
        r.read(".rusty/index"),
        before[&PathBuf::from(".rusty/index")]
    );
    assert_eq!(r.read("draft"), b"keep");
}

#[cfg(unix)]
#[test]
fn explicit_rebase_editor_cannot_pollute_json_or_run_during_preview() {
    let r = history();
    let before = snapshot(&r);
    let mut cmd = cli(&r);
    cmd.env("RUSTY_SEQUENCE_EDITOR", "echo editor-output; true");
    let out = run(
        &mut cmd,
        &["rebase", "-i", "--json", "--dry-run", "topic"],
        Stdio::null(),
        None,
        0,
    );
    assert_eq!(json(&out)["mode"], "replay");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("editor-output"));
    assert_eq!(snapshot(&r), before);
    let out = run(
        cli(&r).env("RUSTY_SEQUENCE_EDITOR", "echo editor-output; true"),
        &["rebase", "-i", "--json", "topic"],
        Stdio::null(),
        None,
        0,
    );
    assert!(json(&out)["head"].is_string());
    assert!(String::from_utf8_lossy(&out.stderr).contains("editor-output"));
}

#[test]
fn cancelling_a_batch_discards_earlier_answers_and_temporary_blobs() {
    let r = history();
    r.put("draft-a", "first");
    r.put("draft-b", "second");
    r.put("file", vec![0; 1024 * 1024 + 1]);
    r.put("keep", "edited");
    let before = snapshot(&r);
    for args in [
        &["add", "-i", "file", "keep"][..],
        &["restore", "-p", "file", "keep"],
        &["clean", "-i", "draft-a", "draft-b"],
    ] {
        for input in [b"y\nq\n".as_slice(), b"y\n"] {
            let out = run(&mut cli(&r), args, Stdio::piped(), Some(input), 1);
            assert!(out.stdout.is_empty(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("[y/n/q]"));
            assert_eq!(snapshot(&r), before, "{args:?}");
        }
    }
    run(
        &mut cli(&r),
        &["add", "-i", "file", "keep"],
        Stdio::piped(),
        Some(b"y\ny\n"),
        0,
    );
    r.run(&["commit", "-m", "accepted"]);
    assert_eq!(r.command(&["show", "HEAD:file"]).stdout, r.read("file"));
    assert_eq!(r.command(&["show", "HEAD:keep"]).stdout, b"edited");
}

#[cfg(target_os = "linux")]
#[test]
fn terminal_confirmations_and_redirected_results_use_separate_streams() {
    use std::os::fd::FromRawFd;
    let r = history();
    let terminal = |args: &[&str], answer: &[u8], code| {
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty initializes two independent descriptors on success;
        // each is transferred exactly once to an owning File.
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
        master.write_all(answer).unwrap();
        run(&mut cli(&r), args, slave.into(), None, code)
    };
    let log = terminal(&["log"], b"", 0);
    assert!(!String::from_utf8_lossy(&log.stdout).contains("Search commit"));
    for args in [
        &["blame", "--json"][..],
        &["blame", "--incremental"],
        &["rebase"],
        &["blame"],
    ] {
        assert!(terminal(args, b"", 1).stdout.is_empty());
    }
    for args in [
        &["reset", "--hard", "HEAD^", "--json"][..],
        &["recover", "reset", "--hard", "--json"],
    ] {
        let before = snapshot(&r);
        let no = terminal(args, b"n\n", 1);
        assert!(no.stdout.is_empty());
        assert_eq!(snapshot(&r), before);
        let yes = terminal(args, b"yes\n", 0);
        assert!(String::from_utf8_lossy(&yes.stderr).contains("[y/N]"));
        assert_eq!(json(&yes)["dry_run"], false);
    }
}

#[test]
fn non_interactive_commit_login_and_ff_merge_preview_stay_safe() {
    let r = history();
    r.run(&["switch", "topic"]);
    let before = snapshot(&r);

    let ff = run(
        &mut cli(&r),
        &["merge", "--dry-run", "main"],
        Stdio::null(),
        None,
        0,
    );
    let ff_out = String::from_utf8_lossy(&ff.stdout);
    assert!(!ff_out.contains("Fast-forwarding..."), "{ff_out}");
    assert_eq!(snapshot(&r), before);

    for args in [
        &["commit"][..],
        &["login"],
        &["login", "--email", "a@example.com", "--token-stdin"],
        &["rebase", "--abort", "--json"],
        &["rebase", "--continue", "--json"],
    ] {
        let out = run(&mut cli(&r), args, Stdio::null(), None, 1);
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
        assert!(!out.stderr.is_empty(), "{args:?}: {out:?}");
        assert_eq!(snapshot(&r), before, "{args:?}");
    }
}
