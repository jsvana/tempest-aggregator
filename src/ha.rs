use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;

use crate::config::HomeAssistantConfig;
use crate::models::Observation;
use crate::storage::Storage;

/// Spawns the background poller if a [home_assistant] section is configured.
pub fn spawn_poller(
    ha: Option<HomeAssistantConfig>,
    storage: Arc<dyn Storage>,
) -> Option<tokio::task::JoinHandle<()>> {
    let ha = ha?;
    if ha.token.is_empty() {
        tracing::warn!("home_assistant.token is empty and HA_TOKEN is unset; poller disabled");
        return None;
    }
    if ha.entities.is_empty() {
        tracing::warn!("home_assistant.entities is empty; poller disabled");
        return None;
    }
    if is_cleartext_remote(&ha.url) {
        tracing::warn!(
            "home_assistant.url is plain http to a non-loopback host ({}); the long-lived \
             token will be sent in cleartext on every poll. Use https://.",
            ha.url
        );
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .expect("building http client");

    Some(tokio::spawn(async move {
        let interval = Duration::from_secs(ha.poll_interval_secs.max(5));
        tracing::info!(
            "polling {} entities from {} every {:?}",
            ha.entities.len(),
            ha.url,
            interval
        );
        loop {
            match poll_once(&client, &ha, storage.as_ref()).await {
                Ok(count) => tracing::debug!("stored {count} observations"),
                Err(err) => tracing::warn!("poll failed: {err:#}"),
            }
            tokio::time::sleep(interval).await;
        }
    }))
}

/// True for an `http://` URL whose host is not loopback — i.e. a config that
/// transmits the HA token in cleartext across the network.
fn is_cleartext_remote(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

async fn poll_once(
    client: &reqwest::Client,
    ha: &HomeAssistantConfig,
    storage: &dyn Storage,
) -> Result<usize> {
    let now = Utc::now().timestamp();
    let base = ha.url.trim_end_matches('/');
    let mut observations = Vec::new();

    for entity in &ha.entities {
        match fetch_state(client, base, &ha.token, &entity.entity_id).await {
            Ok(Some(value)) => observations.push(Observation {
                metric: entity.metric.clone(),
                value,
                ts: now,
            }),
            Ok(None) => {
                tracing::debug!("{} has a non-numeric state; skipping", entity.entity_id)
            }
            Err(err) => tracing::warn!("fetching {} failed: {err:#}", entity.entity_id),
        }
    }

    let count = observations.len();
    if count > 0 {
        storage
            .insert_observations(&observations)
            .await
            .context("storing observations")?;
    }
    Ok(count)
}

async fn fetch_state(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    entity_id: &str,
) -> Result<Option<f64>> {
    let response = client
        .get(format!("{base}/api/states/{entity_id}"))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?;
    let body: serde_json::Value = response.json().await?;
    // Home Assistant reports "unavailable"/"unknown" as string states; skip those.
    Ok(body
        .get("state")
        .and_then(|s| s.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite()))
}
