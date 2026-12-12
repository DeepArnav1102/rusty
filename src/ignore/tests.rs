use super::*;
use std::fs;
use tempfile::TempDir;

fn test_config() -> IgnoreConfig {
    IgnoreConfig {
        use_ignore: true,
        honor_gitignore: false,
        global_file: None,
        case_insensitive: false,
    }
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn root_ignore(dir: &TempDir, content: &str) {
    write(dir.path(), ".rustyignore", content);
}

#[test]
fn internal_paths_are_always_ignored() {
    let dir = TempDir::new().unwrap();
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(engine.is_ignored(".rusty", true));
    assert!(engine.is_ignored(".rusty/index", false));
    assert!(engine.is_ignored("nested/.git/HEAD", false));
    assert!(!engine.is_ignored(".rustyignore", false));
    assert!(!engine.is_ignored("a.txt", false));
}

#[test]
fn matches_gitignore_globs_and_anchoring() {
    let dir = TempDir::new().unwrap();
    root_ignore(
        &dir,
        "target/\n*.log\n!keep.log\n/gen.txt\nsrc/generated/\nfile?.txt\n[ab].txt\n\\#literal\n",
    );
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(engine.is_ignored("target", true));
    assert!(engine.is_ignored("target/debug/app", false));
    assert!(engine.is_ignored("deep/server.log", false));
    assert!(!engine.is_ignored("keep.log", false));
    assert!(!engine.is_ignored("app.logger", false));
    assert!(engine.is_ignored("gen.txt", false));
    assert!(!engine.is_ignored("sub/gen.txt", false));
    assert!(engine.is_ignored("src/generated/code.rs", false));
    assert!(engine.is_ignored("file1.txt", false));
    assert!(!engine.is_ignored("file10.txt", false));
    assert!(engine.is_ignored("a.txt", false));
    assert!(engine.is_ignored("b.txt", false));
    assert!(!engine.is_ignored("c.txt", false));
    assert!(engine.is_ignored("#literal", false));
}

#[test]
fn supports_double_star() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "**/generated/\na/**/b.txt\n");
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(engine.is_ignored("generated/file.rs", false));
    assert!(engine.is_ignored("x/y/generated/file.rs", false));
    assert!(engine.is_ignored("a/b.txt", false));
    assert!(engine.is_ignored("a/x/b.txt", false));
    assert!(engine.is_ignored("a/x/y/b.txt", false));
}

#[test]
fn negation_cannot_reinclude_under_ignored_parent() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "build/\n!build/keep.txt\n");
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(engine.is_ignored("build", true));
    assert!(engine.is_ignored("build/keep.txt", false));
}

#[test]
fn later_pattern_wins() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.txt\n!a.txt\na.txt\n");
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(engine.is_ignored("a.txt", false));
    assert!(engine.is_ignored("b.txt", false));
}

#[test]
fn nested_files_override_shallower_rules() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.log\n");
    write(dir.path(), "src/.rustyignore", "!keep.log\n*.gen\n");
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(!engine.is_ignored("src/keep.log", false));
    assert!(engine.is_ignored("other.log", false));
    assert!(engine.is_ignored("src/a.gen", false));
}

#[test]
fn deeper_gitignore_beats_shallow_rustyignore() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.log\n");
    write(dir.path(), "src/.gitignore", "!keep.log\n");
    let mut config = test_config();
    config.honor_gitignore = true;
    let mut engine = IgnoreEngine::load(dir.path(), &config);

    assert!(!engine.is_ignored("src/keep.log", false));
    assert!(engine.is_ignored("other.log", false));
}

#[test]
fn same_directory_rustyignore_beats_gitignore() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".gitignore", "*.log\n");
    root_ignore(&dir, "!keep.log\n");
    let mut config = test_config();
    config.honor_gitignore = true;
    let mut engine = IgnoreEngine::load(dir.path(), &config);

    assert!(!engine.is_ignored("keep.log", false));
    assert!(engine.is_ignored("other.log", false));
}

#[test]
fn info_exclude_and_global_file_are_honored() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".rusty/info/exclude", "local.txt\n");
    let global = dir.path().join("global-ignore");
    fs::write(&global, "global.txt\n").unwrap();

    let mut config = test_config();
    config.global_file = Some(global);
    let mut engine = IgnoreEngine::load(dir.path(), &config);

    assert!(engine.is_ignored("local.txt", false));
    assert!(engine.is_ignored("global.txt", false));
    assert!(!engine.is_ignored("normal.txt", false));
}

#[test]
fn gitignore_can_be_disabled() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".gitignore", "*.log\n");

    let mut engine = IgnoreEngine::load(dir.path(), &test_config());
    assert!(!engine.is_ignored("app.log", false));

    let mut config = test_config();
    config.honor_gitignore = true;
    let mut engine = IgnoreEngine::load(dir.path(), &config);
    assert!(engine.is_ignored("app.log", false));
}

#[test]
fn use_ignore_false_bypasses_rules_but_not_internal_paths() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.log\n");
    let mut config = test_config();
    config.use_ignore = false;
    let mut engine = IgnoreEngine::load(dir.path(), &config);

    assert!(!engine.is_ignored("app.log", false));
    assert!(engine.is_ignored(".rusty", true));
}

#[test]
fn explain_reports_source_and_pattern() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.log\n");
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    let decision = engine.explain("app.log", false);
    assert!(decision.ignored);
    assert_eq!(decision.pattern.as_deref(), Some("*.log"));
    assert_eq!(
        decision.source.as_deref(),
        Some(dir.path().join(".rustyignore").as_path())
    );
}

#[test]
fn case_insensitive_matching_is_configurable() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.LOG\n");

    let mut engine = IgnoreEngine::load(dir.path(), &test_config());
    assert!(!engine.is_ignored("app.log", false));

    let mut config = test_config();
    config.case_insensitive = true;
    let mut engine = IgnoreEngine::load(dir.path(), &config);
    assert!(engine.is_ignored("app.log", false));
}

#[test]
fn windows_separators_are_normalized() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.log\n");
    let mut engine = IgnoreEngine::load(dir.path(), &test_config());

    assert!(engine.is_ignored("src\\app.log", false));
}

#[test]
fn discover_skips_ignored_and_internal_paths() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "target/\n*.log\n");
    write(dir.path(), "src/lib.rs", "");
    write(dir.path(), "target/debug/app", "");
    write(dir.path(), "app.log", "");
    write(dir.path(), ".rusty/index", "");

    let mut engine = IgnoreEngine::load(dir.path(), &test_config());
    let files = engine.discover(dir.path()).unwrap();

    assert_eq!(
        files,
        vec![".rustyignore".to_string(), "src/lib.rs".to_string()]
    );
}

#[test]
fn discover_all_includes_ignored_but_not_internal_paths() {
    let dir = TempDir::new().unwrap();
    root_ignore(&dir, "*.log\n");
    write(dir.path(), "src/lib.rs", "");
    write(dir.path(), "app.log", "");
    write(dir.path(), ".rusty/index", "");

    let mut engine = IgnoreEngine::load(dir.path(), &test_config());
    let files = engine.discover_all(dir.path()).unwrap();

    assert_eq!(
        files,
        vec![
            ".rustyignore".to_string(),
            "app.log".to_string(),
            "src/lib.rs".to_string()
        ]
    );
}

#[test]
fn repo_relative_resolves_missing_paths() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();

    let existing_parent = root.join("src").join("lib.rs");
    assert_eq!(
        repo_relative(&root, existing_parent.to_str().unwrap()).unwrap(),
        "src/lib.rs"
    );

    let missing = root.join("missing").join("nested.txt");
    assert_eq!(
        repo_relative(&root, missing.to_str().unwrap()).unwrap(),
        "missing/nested.txt"
    );

    let outside = root.join("..").join("outside.txt");
    assert!(repo_relative(&root, outside.to_str().unwrap()).is_err());
}
