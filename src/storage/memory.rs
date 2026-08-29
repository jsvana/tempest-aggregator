use std::collections::HashMap;
use std::sync::RwLock;

use anyhow::{bail, Result};
use async_trait::async_trait;

use crate::models::{Observation, TokenInfo};

use super::Storage;

/// Cap per-metric history so an always-on poller cannot grow memory unbounded.
const MAX_SAMPLES_PER_METRIC: usize = 100_000;
/// Cap the number of distinct metric names. The push ingest path accepts
/// caller-supplied metric names, so without this a `write` token could grow the
/// map without bound (one `String` + `Vec` per name) until the process is OOM-killed.
const MAX_METRICS: usize = 10_000;

#[derive(Default)]
pub struct MemoryStorage {
    observations: RwLock<HashMap<String, Vec<Observation>>>,
    /// token_hash -> info
    tokens: RwLock<HashMap<String, TokenInfo>>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl Storage for MemoryStorage {
    async fn insert_observations(&self, observations: &[Observation]) -> Result<()> {
        let mut store = self.observations.write().unwrap();
        for obs in observations {
            if !store.contains_key(&obs.metric) && store.len() >= MAX_METRICS {
                bail!("metric cardinality limit reached ({MAX_METRICS} distinct metrics)");
            }
            let series = store.entry(obs.metric.clone()).or_default();
            // Keep the series sorted by ts (inserting after any equal-ts samples)
            // so eviction drops the OLDEST data, not the earliest-inserted. This
            // stops a client-controlled `ts` backfill from flushing recent samples.
            let idx = series.partition_point(|existing| existing.ts <= obs.ts);
            series.insert(idx, obs.clone());
            if series.len() > MAX_SAMPLES_PER_METRIC {
                let excess = series.len() - MAX_SAMPLES_PER_METRIC;
                series.drain(..excess);
            }
        }
        Ok(())
    }

    async fn latest(&self) -> Result<Vec<Observation>> {
        let store = self.observations.read().unwrap();
        // The series is kept sorted by ts, so the tail is the latest sample
        // (last-inserted on a ts tie) — matching the SQLite backend's tiebreak.
        let mut result: Vec<Observation> = store
            .values()
            .filter_map(|series| series.last().cloned())
            .collect();
        result.sort_by(|a, b| a.metric.cmp(&b.metric));
        Ok(result)
    }

    async fn samples(&self, metric: &str, since: i64, until: i64) -> Result<Vec<f64>> {
        let store = self.observations.read().unwrap();
        Ok(store
            .get(metric)
            .map(|series| {
                series
                    .iter()
                    .filter(|obs| obs.ts >= since && obs.ts < until)
                    .map(|obs| obs.value)
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn metrics(&self) -> Result<Vec<String>> {
        let store = self.observations.read().unwrap();
        let mut metrics: Vec<String> = store.keys().cloned().collect();
        metrics.sort();
        Ok(metrics)
    }

    async fn create_token(
        &self,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        created_at: i64,
        prefix: Option<&str>,
    ) -> Result<()> {
        let mut tokens = self.tokens.write().unwrap();
        if tokens.values().any(|info| info.name == name) {
            bail!("a token named {name} already exists");
        }
        tokens.insert(
            token_hash.to_string(),
            TokenInfo {
                name: name.to_string(),
                scopes: scopes.to_vec(),
                created_at,
                prefix: prefix.map(str::to_string),
            },
        );
        Ok(())
    }

    async fn lookup_token(&self, token_hash: &str) -> Result<Option<TokenInfo>> {
        Ok(self.tokens.read().unwrap().get(token_hash).cloned())
    }

    async fn list_tokens(&self) -> Result<Vec<TokenInfo>> {
        let mut tokens: Vec<TokenInfo> = self.tokens.read().unwrap().values().cloned().collect();
        tokens.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(tokens)
    }

    async fn revoke_token(&self, name: &str) -> Result<bool> {
        let mut tokens = self.tokens.write().unwrap();
        let before = tokens.len();
        tokens.retain(|_, info| info.name != name);
        Ok(tokens.len() < before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(metric: &str, value: f64, ts: i64) -> Observation {
        Observation {
            metric: metric.to_string(),
            value,
            ts,
        }
    }

    #[tokio::test]
    async fn latest_uses_highest_ts_and_breaks_ties_by_last_insert() {
        let store = MemoryStorage::new();
        store
            .insert_observations(&[
                obs("m", 1.0, 100),
                obs("m", 2.0, 50),  // older backfill must not become "latest"
                obs("m", 3.0, 100), // ties newest ts, inserted later -> wins
            ])
            .await
            .unwrap();

        let latest = store.latest().await.unwrap();
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].ts, 100);
        assert_eq!(latest[0].value, 3.0);
    }
}
