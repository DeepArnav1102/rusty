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
    String::from_utf8(o.stdout).unwrap().trim().into()
}

#[test]
fn remote_urls_require_explicit_replacement() {
    let r = Repo::new();
    r.run(&["remote", "add", "team", "https://example.org/project/"]);
    let before = r.read(".rusty/config");
    r.refuse(
        &["remote", "add", "team", "https://other.example"],
        "already exists",
    );
    r.refuse(
        &["remote", "set-url", "missing", "https://other.example"],
        "not found",
    );
    r.refuse(
        &["remote", "add", "a/b", "https://example.org"],
        "Invalid remote",
    );
    r.refuse(
        &[
            "remote",
            "set-url",
            "team",
            "https://user:secret@example.org",
        ],
        "credentials",
    );
    assert_eq!(r.read(".rusty/config"), before);
    assert_eq!(
        out(&r, &["remote", "get-url", "team"]),
        "https://example.org/project"
    );
    r.run(&["remote", "set-url", "team", "https://other.example/"]);
    assert_eq!(
        out(&r, &["remote", "list", "-v"]),
        "team\thttps://other.example"
    );
    assert_eq!(out(&r, &["remote"]), "team");
}

#[test]
fn global_remotes_are_visible_and_protected() {
    let r = Repo::new();
    r.run(&[
        "config",
        "--global",
        "remotes.shared",
        "https://example.org",
    ]);
    assert_eq!(out(&r, &["remote", "-v"]), "shared\thttps://example.org");
    r.refuse(&["remote", "remove", "shared"], "global");
    r.refuse(
        &["remote", "add", "shared", "https://other.example"],
        "already exists",
    );
    r.run(&["remote", "add", "local", "https://example.org"]);
    r.refuse(&["remote", "rename", "local", "shared"], "already exists");
    assert!(
        !String::from_utf8(r.read(".rusty/config"))
            .unwrap()
            .contains("shared")
    );
}

#[test]
fn rename_and_remove_follow_implicit_and_explicit_upstreams() {
    let r = Repo::new();
    r.base();
    r.run(&["remote", "add", "origin", "https://example.org"]);
    let hash = r.read(".rusty/refs/heads/main");
    for branch in ["main", "team/v1"] {
        r.put(&format!(".rusty/refs/remotes/origin/{branch}"), &hash);
    }
    r.run(&["branch", "-u", "origin/team/v1", "topic"]);
    r.run(&["remote", "rename", "origin", "mirror"]);
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "mirror/main");
    assert_eq!(
        out(&r, &["branch", "--show-upstream", "topic"]),
        "mirror/team/v1"
    );
    assert_eq!(out(&r, &["branch", "-r"]), "mirror/main\n  mirror/team/v1");
    assert!(out(&r, &["remote", "show", "mirror"]).contains("mirror/team/v1"));
    assert_eq!(r.read(".rusty/refs/remotes/mirror/team/v1"), hash);
    r.run(&["remote", "remove", "mirror"]);
    assert_eq!(out(&r, &["branch", "-r"]), "");
    r.refuse(&["branch", "--show-upstream"], "No upstream");
    r.refuse(&["branch", "--show-upstream", "topic"], "No upstream");
    assert_eq!(r.read(".rusty/refs/heads/topic"), hash);
}

#[test]
fn ambiguous_checkout_and_rename_collision_preserve_refs() {
    let r = Repo::new();
    r.base();
    r.run(&["remote", "add", "team", "https://example.org"]);
    let hash = r.read(".rusty/refs/heads/main");
    r.put(".rusty/refs/remotes/team/new", &hash);
    r.put(".rusty/refs/remotes/other/new", &hash);
    r.refuse(&["switch", "new"], "Ambiguous");
    r.refuse(&["remote", "rename", "team", "other"], "tracking refs");
    assert_eq!(out(&r, &["remote"]), "team");
    r.put(".rusty/refs/remotes/team/unique", &hash);
    r.run(&["checkout", "unique"]);
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "team/unique");
    r.run(&["branch", "-u", "team/new"]);
    assert_eq!(out(&r, &["branch", "--show-upstream"]), "team/new");
}
