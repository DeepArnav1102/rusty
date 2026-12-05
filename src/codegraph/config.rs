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

use anyhow::Result;
use serde::Deserialize;

/// Merge pre-check policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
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
