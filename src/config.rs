use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    pub home_assistant: Option<HomeAssistantConfig>,
    #[serde(default)]
    pub auth: AuthConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub bind: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:8080".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    pub backend: StorageBackend,
    /// SQLite database path. Ignored by the memory backend.
    pub path: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            backend: StorageBackend::Sqlite,
            // Absolute path under the container's declared /data volume so an
            // omitted [storage] section does not silently persist to the
            // ephemeral container layer (lost on recreate).
            path: "/data/tempest.db".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
    Sqlite,
    Memory,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HomeAssistantConfig {
    /// Base URL, e.g. "http://homeassistant.local:8123"
    pub url: String,
    /// Long-lived access token. Falls back to the HA_TOKEN env var if empty.
    #[serde(default)]
    pub token: String,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,
    pub entities: Vec<EntityMapping>,
}

fn default_poll_interval() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize)]
pub struct EntityMapping {
    /// Home Assistant entity, e.g. "sensor.tempest_st_00012345_temperature"
    pub entity_id: String,
    /// Metric name stored and exposed by the API, e.g. "temperature"
    pub metric: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AuthConfig {
    /// Pre-provisioned tokens (SHA-256 hex of the token string). Useful for
    /// the memory backend, where CLI-created tokens do not survive restarts.
    #[serde(default)]
    pub static_tokens: Vec<StaticToken>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StaticToken {
    pub token_sha256: String,
    pub scopes: Vec<String>,
    /// Metric namespace this token owns (see [`crate::models::TokenInfo::prefix`]).
    /// Omit for an unrestricted (admin) token.
    #[serde(default)]
    pub prefix: Option<String>,
}

pub fn load(path: &Path) -> Result<Config> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("reading config file {}", path.display()))?;
    let mut config: Config =
        toml::from_str(&raw).with_context(|| format!("parsing config file {}", path.display()))?;

    if let Some(ha) = config.home_assistant.as_mut() {
        if ha.token.is_empty() {
            if let Ok(token) = std::env::var("HA_TOKEN") {
                ha.token = token;
            }
        }
    }

    Ok(config)
}
