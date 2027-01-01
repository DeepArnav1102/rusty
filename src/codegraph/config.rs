//! `.rusty/config` knowledge-graph settings.
//!
//! The config file is a JSON object. Existing readers ignore unknown keys, so
//! adding an optional `kg` object is backward compatible:
//!
//! ```json
//! { "kg": { "enabled": true, "semantic_check": "warn" } }
//! ```
//!
//! Invalid values warn and fall back to the defaults rather than aborting a VCS
//! command.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::Deserialize;

/// Merge pre-check policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum SemanticCheck {
    Off,
    #[default]
    Warn,
    Strict,
}

/// Minimum risk that blocks a merge in [`SemanticCheck::Strict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RiskThreshold {
    Low,
    Medium,
    #[default]
    High,
    Critical,
}

/// Knowledge-graph settings for one repository.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct KgConfig {
    /// Runtime opt-out without recompiling.
    pub enabled: bool,
    /// Turn graph failures into VCS failures (CI strict mode).
    pub required: bool,
    /// Repository-relative store directory.
    pub store_dir: PathBuf,
    /// Merge pre-check policy.
    pub semantic_check: SemanticCheck,
    /// Minimum risk that blocks a strict merge.
    pub semantic_check_threshold: RiskThreshold,
    /// Blast-radius depth cap.
    pub max_impact_depth: usize,
    /// Blast-radius node cap.
    pub max_impact_nodes: usize,
    /// Custom ignore filenames for full discovery.
    pub ignore_files: Vec<String>,
}

impl Default for KgConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            required: false,
            store_dir: PathBuf::from(".rusty/kg"),
            semantic_check: SemanticCheck::Warn,
            semantic_check_threshold: RiskThreshold::High,
            max_impact_depth: 8,
            max_impact_nodes: 500,
            ignore_files: vec![".kgignore".to_string(), ".rustyignore".to_string()],
        }
    }
}

impl KgConfig {
    /// Load settings from `<repo_path>/config`, falling back to defaults with a
    /// warning when the file is missing, unreadable, or malformed.
    ///
    /// `repo_path` is the `.rusty` directory, matching the rest of Rusty.
    pub fn load(repo_path: &Path) -> Self {
        let path = repo_path.join("config");
        let text = match crate::config::effective(repo_path) {
            Ok(value) => value.to_string(),
            Err(error) => {
                eprintln!(
                    "warning: could not read {}: {error}; using default knowledge-graph settings",
                    path.display()
                );
                return Self::default();
            }
        };

        match Self::parse(&text) {
            Ok(config) => config,
            Err(error) => {
                eprintln!(
                    "warning: invalid knowledge-graph settings in {}: {error}; using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Parse the whole config object and return the optional `kg` section.
    pub fn parse(text: &str) -> Result<Self> {
        let parsed: RepoConfig = serde_json::from_str(text)?;
        Ok(parsed.kg.unwrap_or_default())
    }

    /// Map these settings onto `kg`'s engine configuration.
    #[cfg(feature = "knowledge-graph")]
    pub fn engine_config(&self) -> kg::EngineConfig {
        kg::EngineConfig {
            store_dir: self.store_dir.clone(),
            ignore_filenames: self.ignore_files.clone(),
            ..kg::EngineConfig::default()
        }
    }

    /// Return the resolved enforcement policy for hooks and checks.
    #[cfg(any(test, feature = "knowledge-graph"))]
    pub fn policy(&self) -> Policy {
        Policy {
            enabled: self.enabled,
            required: self.required,
            strict: self.semantic_check == SemanticCheck::Strict,
        }
    }
}

// Check new writes separately so older configs with unfamiliar keys remain
// readable and users can still unset a bad setting.
pub(crate) fn validate_setting(
    repo: Option<&Path>,
    field: &str,
    value: &serde_json::Value,
) -> Result<()> {
    #[cfg(feature = "knowledge-graph")]
    use kg::query::{HARD_MAX_IMPACT_DEPTH, HARD_MAX_IMPACT_NODES};
    #[cfg(not(feature = "knowledge-graph"))]
    const HARD_MAX_IMPACT_DEPTH: usize = 32;
    #[cfg(not(feature = "knowledge-graph"))]
    const HARD_MAX_IMPACT_NODES: usize = 5000;

    let config: KgConfig = serde_json::from_value(serde_json::json!({(field): value}))?;
    match field {
        "enabled" | "required" | "semantic_check" | "semantic_check_threshold" => {}
        "max_impact_depth" => ensure!(
            (1..=HARD_MAX_IMPACT_DEPTH).contains(&config.max_impact_depth),
            "expected 1..={HARD_MAX_IMPACT_DEPTH}"
        ),
        "max_impact_nodes" => ensure!(
            (1..=HARD_MAX_IMPACT_NODES).contains(&config.max_impact_nodes),
            "expected 1..={HARD_MAX_IMPACT_NODES}"
        ),
        "ignore_files" => {
            for file in config.ignore_files {
                ensure!(!file.trim().is_empty(), "empty ignore filename");
                crate::path_check::validate_component(&file)?;
            }
        }
        "store_dir" => validate_store_setting(repo, &config.store_dir)?,
        _ => anyhow::bail!("unknown knowledge-graph setting"),
    }
    Ok(())
}

fn validate_store_setting(repo: Option<&Path>, path: &Path) -> Result<()> {
    let name = path.to_str().context("Invalid directory")?;
    let metadata = name.strip_prefix(".rusty/");
    let relative = metadata.unwrap_or(name);
    crate::path_check::validate_worktree_path(relative)?;
    ensure!(
        relative.split('/').all(|part| !part.trim().is_empty()),
        "empty directory name"
    );
    if metadata.is_some() {
        const RESERVED: &[&str] = &[
            "refs",
            "objects",
            "operations",
            "ledger",
            "HEAD",
            "config",
            "index",
            "lock",
            "format",
            "shallow",
            "navigation.json",
            "stashes.json",
            "MERGE_HEAD",
            "MERGE_STATE",
            "REBASE_STATE",
            "BISECT_STATE",
            "REPLAY_STATE",
        ];
        let first = relative.split('/').next().unwrap();
        ensure!(
            !RESERVED.iter().any(|s| first.eq_ignore_ascii_case(s)),
            "reserved repository path"
        );
    }
    // Global settings have no repository to inspect until they are loaded.
    let Some(p) = repo else { return Ok(()) };
    let root = if metadata.is_some() {
        p
    } else {
        p.parent().context("Missing repository root")?
    };
    let dest = crate::path_check::safe_join(root, relative)?;
    ensure!(!dest.try_exists()? || dest.is_dir(), "expected a directory");
    if metadata.is_none() {
        let store = normalize_slashes_for_overlap(path);
        for tracked in crate::index::Index::load(p)?.entries.keys() {
            ensure!(
                !paths_overlap(&normalize_slashes_for_overlap(Path::new(tracked)), &store),
                "overlaps tracked path {tracked}"
            );
        }
    }
    Ok(())
}

/// Resolved enforcement policy for knowledge-graph hooks and checks.
#[cfg(any(test, feature = "knowledge-graph"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub required: bool,
    pub strict: bool,
}

/// Per-invocation CLI overrides. CLI values win over environment and file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOverrides {
    pub no_graph: bool,
    pub semantic_check: Option<SemanticCheck>,
}

/// Environment overrides read from `RUSTY_KG*`. Kept as a value so resolution
/// can be tested without mutating the process environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvOverrides {
    pub enabled: Option<bool>,
    pub required: Option<bool>,
    pub enforce_required: bool,
    pub store_dir: Option<PathBuf>,
}

impl EnvOverrides {
    /// Read the supported environment variables once. Invalid booleans are
    /// ignored rather than failing the VCS command.
    pub fn from_env() -> Self {
        Self {
            enabled: env_bool("RUSTY_KG"),
            required: env_bool("RUSTY_KG_REQUIRED"),
            enforce_required: env_bool("RUSTY_KG_ENFORCE_REQUIRED").unwrap_or(false),
            store_dir: std::env::var_os("RUSTY_KG_STORE_DIR").map(PathBuf::from),
        }
    }
}

/// Apply overrides in precedence order: CLI > env > file > default.
///
/// When `RUSTY_KG_ENFORCE_REQUIRED=1` is set in CI and `required = true`,
/// `--no-graph` and `RUSTY_KG=0` cannot bypass graph enforcement.
pub fn resolve_config(cli: CliOverrides, env: EnvOverrides, file: KgConfig) -> KgConfig {
    let mut config = file;
    if let Some(enabled) = env.enabled {
        config.enabled = enabled;
    }
    if let Some(required) = env.required {
        config.required = required;
    }
    if let Some(store_dir) = env.store_dir {
        config.store_dir = store_dir;
    }
    if config
        .store_dir
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        eprintln!(
            "warning: ignoring unsafe kg.store_dir '{}' (parent traversal not allowed); using .rusty/kg",
            config.store_dir.display()
        );
        config.store_dir = PathBuf::from(".rusty/kg");
    }
    if env.enforce_required && config.required {
        // CI enforcement: `required = true` cannot be bypassed by `--no-graph` or `RUSTY_KG=0`.
        config.enabled = true;
    } else if cli.no_graph {
        config.enabled = false;
    } else if config.required && env.enabled.is_none() {
        // `required = true` in repo config implies graph checks are enabled
        // unless explicitly bypassed by `--no-graph` or `RUSTY_KG=0`.
        config.enabled = true;
    }
    if let Some(semantic_check) = cli.semantic_check {
        config.semantic_check = semantic_check;
    }
    config
}

fn env_bool(name: &str) -> Option<bool> {
    let value = std::env::var_os(name)?;
    parse_bool(&value.to_string_lossy())
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

static CLI_OVERRIDES: OnceLock<CliOverrides> = OnceLock::new();

/// Record the CLI overrides once at process startup.
pub fn set_cli_overrides(overrides: CliOverrides) {
    let _ = CLI_OVERRIDES.set(overrides);
}

/// CLI overrides for the current process, empty when none were recorded.
pub fn cli_overrides() -> CliOverrides {
    CLI_OVERRIDES.get().cloned().unwrap_or_default()
}

/// Effective settings for a VCS operation: file + environment + CLI.
pub fn requested_config(repo_path: &Path) -> KgConfig {
    let mut config = resolve_config(
        cli_overrides(),
        EnvOverrides::from_env(),
        KgConfig::load(repo_path),
    );
    contain_store_dir(repo_path, &mut config);
    config
}

fn resolve_existing_prefix(path: &Path) -> std::io::Result<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path.to_path_buf();
    while !current.exists() {
        let Some(name) = current.file_name() else {
            break;
        };
        if name == ".." {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "parent traversal in non-existent path suffix",
            ));
        }
        missing.push(name.to_os_string());
        let Some(parent) = current.parent() else {
            break;
        };
        current = parent.to_path_buf();
    }
    let mut resolved = fs::canonicalize(&current)?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

fn normalize_slashes_for_overlap(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    #[cfg(windows)]
    {
        trimmed.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_string()
    }
}

fn paths_overlap(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

/// Ensure `config.store_dir` stays canonically inside the repository root and
/// does not overlap any tracked files.
pub(crate) fn contain_store_dir(repo_path: &Path, config: &mut KgConfig) {
    let root = repo_path.parent().unwrap_or(repo_path);
    let Ok(canonical_root) = fs::canonicalize(root) else {
        if config.store_dir.is_absolute() {
            eprintln!(
                "warning: ignoring unsafe absolute kg.store_dir '{}'; using .rusty/kg",
                config.store_dir.display()
            );
            config.store_dir = PathBuf::from(".rusty/kg");
        }
        return;
    };

    let candidate = if config.store_dir.is_absolute() {
        config.store_dir.clone()
    } else {
        canonical_root.join(&config.store_dir)
    };

    let Ok(resolved) = resolve_existing_prefix(&candidate) else {
        eprintln!(
            "warning: ignoring invalid kg.store_dir '{}'; using .rusty/kg",
            config.store_dir.display()
        );
        config.store_dir = PathBuf::from(".rusty/kg");
        return;
    };

    let Ok(relative) = resolved.strip_prefix(&canonical_root) else {
        eprintln!(
            "warning: ignoring kg.store_dir '{}' outside repository root; using .rusty/kg",
            config.store_dir.display()
        );
        config.store_dir = PathBuf::from(".rusty/kg");
        return;
    };

    if relative.as_os_str().is_empty() {
        eprintln!(
            "warning: ignoring kg.store_dir '{}' pointing at repository root; using .rusty/kg",
            config.store_dir.display()
        );
        config.store_dir = PathBuf::from(".rusty/kg");
        return;
    }

    let store_rel = normalize_slashes_for_overlap(relative);
    if let Ok(index) = crate::index::Index::load(repo_path) {
        let overlaps = index.entries.keys().any(|tracked| {
            let tracked_norm = normalize_slashes_for_overlap(Path::new(tracked));
            paths_overlap(&tracked_norm, &store_rel)
        });
        if overlaps {
            eprintln!(
                "warning: ignoring kg.store_dir '{}' overlapping tracked files; using .rusty/kg",
                config.store_dir.display()
            );
            config.store_dir = PathBuf::from(".rusty/kg");
            return;
        }
    }

    config.store_dir = relative.to_path_buf();
}

#[derive(Debug, Deserialize, Default)]
struct RepoConfig {
    #[serde(default)]
    kg: Option<KgConfig>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn missing_config_uses_defaults() {
        let dir = tempdir().unwrap();
        let config = KgConfig::load(dir.path());
        assert_eq!(config, KgConfig::default());
    }

    #[test]
    fn partial_kg_object_keeps_defaults() {
        let config = KgConfig::parse(r#"{"kg":{"required":true}}"#).unwrap();
        assert!(config.required);
        assert!(config.enabled);
        assert_eq!(config.store_dir, PathBuf::from(".rusty/kg"));
        assert_eq!(config.semantic_check, SemanticCheck::Warn);
        assert_eq!(config.semantic_check_threshold, RiskThreshold::High);
    }

    #[test]
    fn full_kg_object_parses() {
        let config = KgConfig::parse(
            r#"{
                "remotes": {},
                "kg": {
                    "enabled": false,
                    "required": true,
                    "store_dir": ".rusty/graph",
                    "semantic_check": "strict",
                    "semantic_check_threshold": "medium",
                    "max_impact_depth": 4,
                    "max_impact_nodes": 42,
                    "ignore_files": [".kgignore", ".rustyignore", ".customignore"]
                }
            }"#,
        )
        .unwrap();

        assert!(!config.enabled);
        assert!(config.required);
        assert_eq!(config.store_dir, PathBuf::from(".rusty/graph"));
        assert_eq!(config.semantic_check, SemanticCheck::Strict);
        assert_eq!(config.semantic_check_threshold, RiskThreshold::Medium);
        assert_eq!(config.max_impact_depth, 4);
        assert_eq!(config.max_impact_nodes, 42);
        assert_eq!(config.ignore_files.len(), 3);
    }

    #[test]
    fn missing_kg_object_uses_defaults() {
        let config = KgConfig::parse(r#"{"remotes":{}}"#).unwrap();
        assert_eq!(config, KgConfig::default());
    }

    #[test]
    fn invalid_value_is_an_error_for_parse() {
        let error = KgConfig::parse(r#"{"kg":{"semantic_check":"sometimes"}}"#).unwrap_err();
        assert!(error.to_string().contains("unknown variant"));
    }

    #[test]
    fn invalid_config_falls_back_with_warning() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("config"),
            r#"{"kg":{"semantic_check":"sometimes"}}"#,
        )
        .unwrap();
        let config = KgConfig::load(dir.path());
        assert_eq!(config, KgConfig::default());
    }

    #[test]
    fn resolve_applies_env_over_file() {
        let file = KgConfig {
            enabled: true,
            required: false,
            store_dir: PathBuf::from(".rusty/kg"),
            ..KgConfig::default()
        };
        let env = EnvOverrides {
            enabled: Some(false),
            required: Some(true),
            store_dir: Some(PathBuf::from(".other/kg")),
            ..EnvOverrides::default()
        };

        let resolved = resolve_config(CliOverrides::default(), env, file);

        assert!(!resolved.enabled);
        assert!(resolved.required);
        assert_eq!(resolved.store_dir, PathBuf::from(".other/kg"));
    }

    #[test]
    fn resolve_applies_cli_over_env() {
        let file = KgConfig {
            enabled: false,
            semantic_check: SemanticCheck::Off,
            ..KgConfig::default()
        };
        let env = EnvOverrides {
            enabled: Some(true),
            ..EnvOverrides::default()
        };
        let cli = CliOverrides {
            no_graph: true,
            semantic_check: Some(SemanticCheck::Strict),
        };

        let resolved = resolve_config(cli, env, file);

        assert!(!resolved.enabled, "--no-graph must override RUSTY_KG=1");
        assert_eq!(resolved.semantic_check, SemanticCheck::Strict);
    }

    #[test]
    fn resolve_without_overrides_keeps_file_values() {
        let file = KgConfig {
            enabled: false,
            semantic_check: SemanticCheck::Strict,
            ..KgConfig::default()
        };

        let resolved = resolve_config(
            CliOverrides::default(),
            EnvOverrides::default(),
            file.clone(),
        );

        assert_eq!(resolved, file);
    }

    #[test]
    fn invalid_env_booleans_are_ignored() {
        assert_eq!(parse_bool("0"), Some(false));
        assert_eq!(parse_bool("on"), Some(true));
        assert_eq!(parse_bool(" somehow "), None);
    }

    #[cfg(feature = "knowledge-graph")]
    #[test]
    fn engine_config_maps_store_and_ignore_files() {
        let config = KgConfig {
            store_dir: PathBuf::from(".rusty/graph"),
            ignore_files: vec![".kgignore".into(), ".rustyignore".into()],
            ..KgConfig::default()
        };
        let engine = config.engine_config();
        assert_eq!(engine.store_dir, PathBuf::from(".rusty/graph"));
        assert_eq!(
            engine.ignore_filenames,
            vec![".kgignore".to_string(), ".rustyignore".to_string()]
        );
    }

    #[test]
    fn contain_store_dir_rejects_outside_absolute_and_root_paths() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        let outside = tempdir().unwrap();

        let mut cfg = KgConfig {
            store_dir: outside.path().join("evil-kg"),
            ..KgConfig::default()
        };
        contain_store_dir(&repo_path, &mut cfg);
        assert_eq!(cfg.store_dir, PathBuf::from(".rusty/kg"));

        let mut root_cfg = KgConfig {
            store_dir: PathBuf::from("."),
            ..KgConfig::default()
        };
        contain_store_dir(&repo_path, &mut root_cfg);
        assert_eq!(root_cfg.store_dir, PathBuf::from(".rusty/kg"));
    }

    #[test]
    fn contain_store_dir_normalizes_inside_absolute_path() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();

        let mut cfg = KgConfig {
            store_dir: dir.path().join(".").join(".rusty").join("custom-kg"),
            ..KgConfig::default()
        };
        contain_store_dir(&repo_path, &mut cfg);
        assert_eq!(cfg.store_dir, PathBuf::from(".rusty").join("custom-kg"));
    }

    #[test]
    fn contain_store_dir_rejects_tracked_file_overlap() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        let src_file = dir.path().join("src").join("lib.rs");
        fs::create_dir_all(src_file.parent().unwrap()).unwrap();
        fs::write(&src_file, "pub fn ok() {}\n").unwrap();
        let mut index = crate::index::Index::load(&repo_path).unwrap();
        let hash = crate::objects::hash_objects(&src_file, &repo_path).unwrap();
        index.add("src/lib.rs".to_string(), hash);
        index.save(&repo_path).unwrap();

        let mut cfg = KgConfig {
            store_dir: PathBuf::from("src"),
            ..KgConfig::default()
        };
        contain_store_dir(&repo_path, &mut cfg);
        assert_eq!(cfg.store_dir, PathBuf::from(".rusty/kg"));
    }

    #[test]
    fn contain_store_dir_rejects_symlink_escape_when_supported() {
        let dir = tempdir().unwrap();
        let repo_path = crate::repository::init_at(dir.path()).unwrap();
        let outside = tempdir().unwrap();
        let link_path = dir.path().join("escape_link");

        #[cfg(unix)]
        let link_res = std::os::unix::fs::symlink(outside.path(), &link_path);
        #[cfg(windows)]
        let link_res = std::os::windows::fs::symlink_dir(outside.path(), &link_path);

        if let Err(err) = link_res {
            if err.kind() == std::io::ErrorKind::PermissionDenied
                || err.raw_os_error() == Some(1314)
            {
                return;
            }
            panic!("unexpected symlink error: {err}");
        }

        let mut cfg = KgConfig {
            store_dir: PathBuf::from("escape_link/kg"),
            ..KgConfig::default()
        };
        contain_store_dir(&repo_path, &mut cfg);
        assert_eq!(cfg.store_dir, PathBuf::from(".rusty/kg"));
    }

    #[test]
    fn enforce_required_blocks_bypass_when_required_and_preserves_local_escape() {
        let required_file = KgConfig {
            required: true,
            ..KgConfig::default()
        };

        // Local dev: `--no-graph` bypasses `required` when CI enforcement is off.
        let local = resolve_config(
            CliOverrides {
                no_graph: true,
                semantic_check: None,
            },
            EnvOverrides::default(),
            required_file.clone(),
        );
        assert!(!local.policy().enabled);

        // CI mode: `RUSTY_KG_ENFORCE_REQUIRED=1` blocks `--no-graph` and `RUSTY_KG=0`.
        let ci_cli = resolve_config(
            CliOverrides {
                no_graph: true,
                semantic_check: None,
            },
            EnvOverrides {
                enforce_required: true,
                ..EnvOverrides::default()
            },
            required_file.clone(),
        );
        assert!(ci_cli.policy().enabled);
        assert!(ci_cli.policy().required);

        let ci_env = resolve_config(
            CliOverrides::default(),
            EnvOverrides {
                enabled: Some(false),
                enforce_required: true,
                ..EnvOverrides::default()
            },
            required_file,
        );
        assert!(ci_env.policy().enabled);

        // Non-required repo can still opt out even when `enforce_required` is set.
        let optional = resolve_config(
            CliOverrides {
                no_graph: true,
                semantic_check: None,
            },
            EnvOverrides {
                enforce_required: true,
                ..EnvOverrides::default()
            },
            KgConfig::default(),
        );
        assert!(!optional.policy().enabled);
    }

    #[test]
    fn policy_reflects_enabled_required_and_strict() {
        let cfg = KgConfig {
            enabled: true,
            required: true,
            semantic_check: SemanticCheck::Strict,
            ..KgConfig::default()
        };
        assert_eq!(
            cfg.policy(),
            Policy {
                enabled: true,
                required: true,
                strict: true,
            }
        );
    }
}
