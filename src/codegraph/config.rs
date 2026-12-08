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

use anyhow::Result;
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
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::default(),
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
    pub store_dir: Option<PathBuf>,
}

impl EnvOverrides {
    /// Read the supported environment variables once. Invalid booleans are
    /// ignored rather than failing the VCS command.
    pub fn from_env() -> Self {
        Self {
            enabled: env_bool("RUSTY_KG"),
            required: env_bool("RUSTY_KG_REQUIRED"),
            store_dir: std::env::var_os("RUSTY_KG_STORE_DIR").map(PathBuf::from),
        }
    }
}

/// Apply overrides in precedence order: CLI > env > file > default.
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
    if cli.no_graph {
        config.enabled = false;
    } else if config.required {
        // `required = true` in repo config implies graph checks are enabled
        // unless explicitly bypassed locally via `--no-graph`.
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
    resolve_config(
        cli_overrides(),
        EnvOverrides::from_env(),
        KgConfig::load(repo_path),
    )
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
}
