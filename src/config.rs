use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::embed::{DEFAULT_EMBEDDING_MODEL, parse_model_name};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub embedding: EmbeddingConfig,
    pub redaction: RedactionConfig,
    pub detection: DetectionConfig,
    pub projects: ProjectsConfig,
    pub http: HttpConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HttpConfig {
    pub cors_origins: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ProjectsConfig {
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RedactionConfig {
    pub enabled: bool,
    pub extra_patterns: Vec<String>,
}

impl Default for RedactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            extra_patterns: Vec::new(),
        }
    }
}

/// `[detection]`: extra gate-only (tier 2) patterns. A match blocks export, git-sync and cloud
/// push like the built-in heuristics, and never changes text at save time.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DetectionConfig {
    pub extra_patterns: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct EmbeddingConfig {
    pub model: String,
}

impl Default for EmbeddingConfig {
    fn default() -> Self {
        Self {
            model: DEFAULT_EMBEDDING_MODEL.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InvalidPattern {
    pattern: String,
    error: String,
}

fn invalid_patterns_in(patterns: &[String]) -> Vec<InvalidPattern> {
    patterns
        .iter()
        .filter_map(|pattern| {
            regex::Regex::new(pattern).err().map(|e| InvalidPattern {
                pattern: pattern.clone(),
                error: e.to_string(),
            })
        })
        .collect()
}

fn validate_patterns(section: &str, patterns: &[String]) -> anyhow::Result<()> {
    let invalid = invalid_patterns_in(patterns);
    if invalid.is_empty() {
        return Ok(());
    }
    let details = invalid
        .iter()
        .map(|p| format!("  {:?}: {}", p.pattern, p.error))
        .collect::<Vec<_>>()
        .join("\n");
    anyhow::bail!(
        "invalid [{section}] extra_patterns; fix them in config.toml so secrets they target are not saved, exported or synced:\n{details}"
    )
}

impl RedactionConfig {
    #[must_use = "an invalid pattern disables that redaction rule"]
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_patterns("redaction", &self.extra_patterns)
    }
}

impl DetectionConfig {
    #[must_use = "an invalid pattern disables that detection rule"]
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_patterns("detection", &self.extra_patterns)
    }
}

impl Config {
    fn read_file(path: &Path) -> anyhow::Result<Option<Self>> {
        let contents = match std::fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => anyhow::bail!("could not read config at {}: {e}", path.display()),
        };
        let mut config: Self = toml::from_str(&contents)
            .map_err(|e| anyhow::anyhow!("invalid config at {}: {e}", path.display()))?;
        if parse_model_name(&config.embedding.model).is_none() {
            tracing::warn!(
                "Unknown embedding model '{}' in config, falling back to default",
                config.embedding.model
            );
            config.embedding = EmbeddingConfig::default();
        }
        Ok(Some(config))
    }

    /// Load config from a path, failing on an unreadable or unparsable file and on invalid
    /// `[redaction]` or `[detection]` extra_patterns. A missing file (or no path) yields the defaults.
    #[must_use = "a broken config must stop the command"]
    pub fn try_load_from_path(path: Option<&Path>) -> anyhow::Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let config = Self::read_file(path)?.unwrap_or_default();
        config.redaction.validate()?;
        config.detection.validate()?;
        Ok(config)
    }

    /// Load config from a specific path, or return defaults if path is None / file doesn't exist.
    /// Problems are logged at error level: an unparsable file falls back to the defaults and
    /// invalid redaction patterns are skipped.
    pub fn load_from_path(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let config = match Self::read_file(path) {
            Ok(config) => config.unwrap_or_default(),
            Err(e) => {
                tracing::error!("{e}; using the default config");
                return Self::default();
            }
        };
        for result in [config.redaction.validate(), config.detection.validate()] {
            if let Err(e) = result {
                tracing::error!("{e}");
            }
        }
        config
    }

    /// Load config from the standard platform-specific location.
    pub fn load() -> Self {
        let path = Self::default_path();
        Self::load_from_path(path.as_deref())
    }

    /// Strict variant of [`Config::load`] for commands that must not run with a broken config.
    #[must_use = "a broken config must stop the command"]
    pub fn try_load() -> anyhow::Result<Self> {
        let path = Self::default_path();
        Self::try_load_from_path(path.as_deref())
    }

    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("cortexmem").join("config.toml"))
    }
}
