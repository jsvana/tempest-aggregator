pub mod memory;
pub mod sqlite;

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;

use crate::config::{StorageBackend, StorageConfig};
use crate::models::{Observation, TokenInfo};

#[async_trait]
pub trait Storage: Send + Sync {
    async fn insert_observations(&self, observations: &[Observation]) -> Result<()>;

    /// Most recent observation for every known metric.
    async fn latest(&self) -> Result<Vec<Observation>>;

    /// Sample values for one metric in the half-open window [since, until).
    async fn samples(&self, metric: &str, since: i64, until: i64) -> Result<Vec<f64>>;

    async fn metrics(&self) -> Result<Vec<String>>;

    async fn create_token(
        &self,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        created_at: i64,
        prefix: Option<&str>,
    ) -> Result<()>;

    async fn lookup_token(&self, token_hash: &str) -> Result<Option<TokenInfo>>;

    async fn list_tokens(&self) -> Result<Vec<TokenInfo>>;

    /// Returns true if a token with that name existed and was removed.
    async fn revoke_token(&self, name: &str) -> Result<bool>;
}

pub async fn open(config: &StorageConfig) -> Result<Arc<dyn Storage>> {
    match config.backend {
        StorageBackend::Sqlite => Ok(Arc::new(sqlite::SqliteStorage::open(&config.path).await?)),
        StorageBackend::Memory => Ok(Arc::new(memory::MemoryStorage::new())),
    }
}
