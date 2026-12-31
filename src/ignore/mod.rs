//! Git-compatible ignore rules for the working tree.
//!
//! `.rustyignore` uses the same syntax as `.gitignore`. Rules are layered:
//! nested `.rustyignore` files (deepest first), nested `.gitignore` files when
//! enabled, `.rusty/info/exclude`, and a user-global ignore file.

#[cfg(test)]
mod tests;
mod walk;

use ::ignore::Match;
use ::ignore::gitignore::{Gitignore, GitignoreBuilder, Glob};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

const INTERNAL_COMPONENTS: [&str; 2] = [".rusty", ".git"];

/// Runtime configuration for ignore handling.
#[derive(Debug, Clone)]
pub struct IgnoreConfig {
    /// Apply ignore rules at all. `false` is used by `add --force`.
    pub use_ignore: bool,
    /// Also honor `.gitignore` files as a lower-precedence compatibility layer.
    pub honor_gitignore: bool,
    /// User-global ignore file (Git's `core.excludesFile` equivalent).
    pub global_file: Option<PathBuf>,
    /// Match paths case-insensitively.
    pub case_insensitive: bool,
}

impl Default for IgnoreConfig {
    fn default() -> Self {
        Self {
            use_ignore: true,
            honor_gitignore: true,
            global_file: dirs::home_dir().map(|home| home.join(".rusty").join("ignore")),
            case_insensitive: cfg!(windows),
        }
    }
}

impl IgnoreConfig {
    /// Load ignore settings from `.rusty/config` (repo_path is the `.rusty`
    /// directory), then apply environment overrides.
    pub fn load(repo_path: &Path) -> Self {
        let mut config = Self::default();
        let config_path = repo_path.join("config");

        if let Ok(value) = crate::config::effective(repo_path) {
            match serde_json::from_value::<RepoConfig>(value) {
                Ok(parsed) => {
                    if let Some(ignore) = parsed.ignore {
                        if let Some(value) = ignore.honor_gitignore {
                            config.honor_gitignore = value;
                        }
                        if let Some(value) = ignore.case_insensitive {
                            config.case_insensitive = value;
                        }
                        if let Some(value) = ignore.global_file {
                            config.global_file = if value.is_empty() {
                                None
                            } else {
                                Some(expand_tilde(&value))
                            };
                        }
                    }
                }
                Err(error) => {
                    eprintln!(
                        "warning: invalid ignore settings in {}: {error}; using defaults",
                        config_path.display()
                    );
                }
            }
        }

        if let Some(value) = env_bool("RUSTY_IGNORE_GITIGNORE") {
            config.honor_gitignore = value;
        }
        if let Some(value) = env_bool("RUSTY_IGNORE_CASE") {
            config.case_insensitive = value;
        }
        if let Ok(value) = std::env::var("RUSTY_GLOBAL_IGNORE") {
            config.global_file = if value.is_empty() {
                None
            } else {
                Some(expand_tilde(&value))
            };
        }

        config
    }
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RepoConfig {
    #[serde(default)]
    ignore: Option<IgnoreFileConfig>,
}

#[derive(Debug, Deserialize, Default)]
struct IgnoreFileConfig {
    honor_gitignore: Option<bool>,
    global_file: Option<String>,
    case_insensitive: Option<bool>,
}

fn env_bool(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?;
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        other => {
            eprintln!("warning: invalid boolean value for {name}: {other:?}; ignoring");
            None
        }
    }
}

fn expand_tilde(value: &str) -> PathBuf {
    if let Some(rest) = value.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(value)
}

/// Result of one ignore query, including the rule that decided it.
#[derive(Debug, Clone, Default)]
pub struct IgnoreDecision {
    pub ignored: bool,
    pub source: Option<PathBuf>,
    pub pattern: Option<String>,
    /// True when an ignored ancestor directory caused the result.
    pub parent: bool,
}

#[derive(Debug, Clone)]
struct RuleLayer {
    source: PathBuf,
    matcher: Gitignore,
}

#[derive(Debug, Default)]
struct DirRules {
    loaded: bool,
    layers: Vec<RuleLayer>,
}

/// Layered ignore matcher for one repository.
pub struct IgnoreEngine {
    root: PathBuf,
    config: IgnoreConfig,
    base: Vec<RuleLayer>,
    dirs: BTreeMap<String, DirRules>,
    ignored_dirs: BTreeMap<String, IgnoreDecision>,
}

impl IgnoreEngine {
    pub fn load(repo_root: &Path, config: &IgnoreConfig) -> Self {
        let root = repo_root.to_path_buf();
        let mut base = Vec::new();

        let info_exclude = root.join(".rusty").join("info").join("exclude");
        if let Some(layer) = load_layer(&info_exclude, &root, config) {
            base.push(layer);
        }
        if let Some(global) = &config.global_file
            && let Some(layer) = load_layer(global, &root, config)
        {
            base.push(layer);
        }

        Self {
            root,
            config: config.clone(),
            base,
            dirs: BTreeMap::new(),
            ignored_dirs: BTreeMap::new(),
        }
    }

    /// True for any path containing the repository metadata directories.
    pub fn is_internal_path(rel_path: &str) -> bool {
        normalize(rel_path)
            .split('/')
            .any(|component| INTERNAL_COMPONENTS.contains(&component))
    }

    pub fn is_ignored(&mut self, rel_path: &str, is_dir: bool) -> bool {
        self.explain(rel_path, is_dir).ignored
    }

    /// Return the ignore decision and the rule that produced it.
    pub fn explain(&mut self, rel_path: &str, is_dir: bool) -> IgnoreDecision {
        let rel = normalize(rel_path);
        if rel.is_empty() {
            return IgnoreDecision::default();
        }
        if Self::is_internal_path(&rel) {
            return IgnoreDecision {
                ignored: true,
                source: None,
                pattern: Some("internal repository path".to_string()),
                parent: false,
            };
        }
        if !self.config.use_ignore {
            return IgnoreDecision::default();
        }

        let components: Vec<&str> = rel.split('/').collect();
        for depth in 1..components.len() {
            let ancestor = components[..depth].join("/");
            let mut decision = self.dir_decision(&ancestor);
            if decision.ignored {
                decision.parent = true;
                return decision;
            }
        }

        self.match_in_layers(&rel, is_dir)
    }

    fn dir_decision(&mut self, rel_dir: &str) -> IgnoreDecision {
        if let Some(decision) = self.ignored_dirs.get(rel_dir) {
            return decision.clone();
        }
        let decision = self.match_in_layers(rel_dir, true);
        self.ignored_dirs
            .insert(rel_dir.to_string(), decision.clone());
        decision
    }

    fn match_in_layers(&mut self, rel_path: &str, is_dir: bool) -> IgnoreDecision {
        let parent = parent_dir(rel_path);
        self.ensure_chain_loaded(&parent);
        let absolute = self.root.join(rel_path);

        for prefix in dir_prefixes(&parent) {
            if let Some(rules) = self.dirs.get(&prefix) {
                for layer in &rules.layers {
                    if let Some(decision) = match_layer(layer, &absolute, is_dir) {
                        return decision;
                    }
                }
            }
        }
        for layer in &self.base {
            if let Some(decision) = match_layer(layer, &absolute, is_dir) {
                return decision;
            }
        }

        IgnoreDecision::default()
    }

    fn ensure_chain_loaded(&mut self, dir: &str) {
        let mut prefixes = dir_prefixes(dir);
        prefixes.reverse();
        for prefix in prefixes {
            if self.dirs.get(&prefix).is_some_and(|rules| rules.loaded) {
                continue;
            }

            let matcher_root = if prefix.is_empty() {
                self.root.clone()
            } else {
                self.root.join(&prefix)
            };
            let mut layers = Vec::new();

            if let Some(layer) = load_layer(
                &matcher_root.join(".rustyignore"),
                &matcher_root,
                &self.config,
            ) {
                layers.push(layer);
            }
            if self.config.honor_gitignore
                && let Some(layer) = load_layer(
                    &matcher_root.join(".gitignore"),
                    &matcher_root,
                    &self.config,
                )
            {
                layers.push(layer);
            }

            self.dirs.insert(
                prefix,
                DirRules {
                    loaded: true,
                    layers,
                },
            );
        }
    }
}

fn load_layer(path: &Path, matcher_root: &Path, config: &IgnoreConfig) -> Option<RuleLayer> {
    if !path.is_file() {
        return None;
    }

    let mut builder = GitignoreBuilder::new(matcher_root);
    let _ = builder.case_insensitive(config.case_insensitive);
    if let Some(error) = builder.add(path) {
        eprintln!(
            "warning: could not fully parse ignore file {}: {error}",
            path.display()
        );
    }

    match builder.build() {
        Ok(matcher) if !matcher.is_empty() => Some(RuleLayer {
            source: path.to_path_buf(),
            matcher,
        }),
        Ok(_) => None,
        Err(error) => {
            eprintln!(
                "warning: could not parse ignore file {}: {error}",
                path.display()
            );
            None
        }
    }
}

fn match_layer(layer: &RuleLayer, absolute: &Path, is_dir: bool) -> Option<IgnoreDecision> {
    match layer.matcher.matched(absolute, is_dir) {
        Match::Ignore(glob) => Some(decision(true, layer, glob)),
        Match::Whitelist(glob) => Some(decision(false, layer, glob)),
        Match::None => None,
    }
}

fn decision(ignored: bool, layer: &RuleLayer, glob: &Glob) -> IgnoreDecision {
    IgnoreDecision {
        ignored,
        source: Some(layer.source.clone()),
        pattern: Some(glob.original().to_string()),
        parent: false,
    }
}

fn normalize(rel_path: &str) -> String {
    let mut value = rel_path.replace('\\', "/");
    while value.starts_with("./") {
        value = value[2..].to_string();
    }
    value.trim_matches('/').to_string()
}

fn parent_dir(rel_path: &str) -> String {
    match rel_path.rfind('/') {
        Some(index) => rel_path[..index].to_string(),
        None => String::new(),
    }
}

/// Directory prefixes from deepest to root (`"a/b"` -> `["a/b", "a", ""]`).
fn dir_prefixes(dir: &str) -> Vec<String> {
    let mut prefixes = Vec::new();
    let mut current = dir;
    loop {
        prefixes.push(current.to_string());
        if current.is_empty() {
            break;
        }
        match current.rfind('/') {
            Some(index) => current = &current[..index],
            None => {
                prefixes.push(String::new());
                break;
            }
        }
    }
    prefixes
}

/// Resolve a user-supplied path to a repository-relative, `/`-separated path.
/// Works for paths that do not exist yet (unlike `canonicalize`).
pub fn repo_relative(repo_root: &Path, raw: &str) -> Result<String> {
    let input = Path::new(raw);
    let absolute = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()?.join(input)
    };

    let absolute = crate::path_check::canonicalize_best_effort(&absolute)?;
    let relative = absolute
        .strip_prefix(repo_root)
        .with_context(|| format!("path is outside the repository: {raw}"))?;

    let mut components = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(value) => components.push(value.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                components.pop();
            }
            Component::RootDir | Component::Prefix(_) => {
                anyhow::bail!("path is outside the repository: {raw}");
            }
        }
    }

    Ok(components.join("/"))
}

/// Implementation of `rusty check-ignore`. Returns true when any path matched.
pub fn check_ignore(
    repo_path: &Path,
    paths: &[String],
    verbose: bool,
    json: bool,
    non_matching: bool,
) -> Result<bool> {
    let mut stdout = std::io::stdout().lock();
    check_ignore_to(repo_path, paths, verbose, json, non_matching, &mut stdout)
}

/// Write `rusty check-ignore` results to any writer. Returns true when any path matched.
pub fn check_ignore_to(
    repo_path: &Path,
    paths: &[String],
    verbose: bool,
    json: bool,
    non_matching: bool,
    out: &mut impl std::io::Write,
) -> Result<bool> {
    let repo_root = repo_path
        .parent()
        .context("Invalid repository path")?
        .canonicalize()?;
    let config = IgnoreConfig::load(repo_path);
    let mut engine = IgnoreEngine::load(&repo_root, &config);
    let mut any_ignored = false;
    let mut rows = Vec::new();

    for raw in paths {
        let rel = repo_relative(&repo_root, raw)?;
        let is_dir = repo_root.join(&rel).is_dir();
        let decision = engine.explain(&rel, is_dir);
        if !decision.ignored && !non_matching {
            continue;
        }
        any_ignored |= decision.ignored;
        if json {
            rows.push(serde_json::json!({"path":raw,"ignored":decision.ignored,"source":decision.source,"pattern":decision.pattern}));
        } else if !decision.ignored {
            writeln!(out, "::\t{raw}")?;
        } else if verbose {
            let source = decision
                .source
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "internal".to_string());
            let pattern = decision.pattern.unwrap_or_default();
            writeln!(out, "{source}:{pattern}\t{raw}")?;
        } else {
            writeln!(out, "{raw}")?;
        }
    }

    if json {
        writeln!(out, "{}", serde_json::to_string(&rows)?)?;
    }
    Ok(any_ignored)
}

#[cfg(test)]
mod writer_tests {
    use super::*;
    use std::fs;

    #[test]
    fn check_ignore_to_writes_json_to_custom_writer() {
        let dir = tempfile::tempdir().unwrap();
        let rusty = dir.path().join(".rusty");
        fs::create_dir_all(&rusty).unwrap();
        fs::write(dir.path().join(".rustyignore"), "*.log\n").unwrap();
        let paths = vec![
            dir.path().join("app.log").to_string_lossy().into_owned(),
            dir.path().join("main.rs").to_string_lossy().into_owned(),
        ];
        let mut buf = Vec::new();
        let matched = check_ignore_to(&rusty, &paths, false, true, true, &mut buf).unwrap();
        assert!(matched);
        let parsed: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(parsed[0]["ignored"], true);
        assert_eq!(parsed[1]["ignored"], false);
    }
}
