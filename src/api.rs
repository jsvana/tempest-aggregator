use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{middleware, Extension, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tower::limit::GlobalConcurrencyLimitLayer;
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::key_extractor::SmartIpKeyExtractor;
use tower_governor::GovernorLayer;
use tower_http::timeout::TimeoutLayer;

use crate::auth;
use crate::config::Config;
use crate::models::{Observation, TokenInfo};
use crate::stats;
use crate::storage::Storage;

/// Reject clocks more than this far in the future so a caller cannot pin a
/// metric's "latest" value with a timestamp real samples can never exceed.
const MAX_FUTURE_SKEW_SECS: i64 = 60;
/// Cap distinct-metric name length; keeps stored/echoed names bounded.
const MAX_METRIC_LEN: usize = 128;
/// Cap observations per request so one body cannot hold the SQLite write lock
/// for an unbounded batch.
const MAX_OBSERVATIONS_PER_REQUEST: usize = 10_000;
/// Upper bound on a distribution query window (30 days) to prevent full-table scans.
const MAX_WINDOW_SECS: i64 = 30 * 86_400;
/// Fail any request that runs longer than this (bounds slow/hung handlers).
const REQUEST_TIMEOUT_SECS: u64 = 15;
/// Cap total in-flight `/api/v1` requests so the small SQLite pool and the tokio
/// runtime cannot be saturated by a burst of expensive reads.
const MAX_INFLIGHT_REQUESTS: usize = 128;
/// Per-IP rate limit: replenish one request every 500ms (~2/s sustained)...
const RATE_LIMIT_REPLENISH_MS: u64 = 500;
/// ...with a burst allowance well above what a legitimate poller/reader needs.
const RATE_LIMIT_BURST: u32 = 30;

#[derive(Clone)]
pub struct AppState {
    pub storage: Arc<dyn Storage>,
    pub config: Arc<Config>,
}

pub fn router(state: AppState) -> Router {
    let read_routes = Router::new()
        .route("/latest", get(latest))
        .route("/metrics", get(list_metrics))
        .route("/distributions/{metric}", get(distribution))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_read,
        ));
    let write_routes = Router::new()
        .route("/observations", post(ingest))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_write,
        ));

    // Per-IP rate limiting. SmartIpKeyExtractor reads X-Forwarded-For / Forwarded
    // (set by the terminating reverse proxy) and falls back to the peer IP from
    // ConnectInfo, so the server must be served with connect-info (see main.rs).
    let mut governor_builder = GovernorConfigBuilder::default();
    let mut governor_builder = governor_builder.key_extractor(SmartIpKeyExtractor);
    governor_builder
        .per_millisecond(RATE_LIMIT_REPLENISH_MS)
        .burst_size(RATE_LIMIT_BURST);
    let governor_conf = Arc::new(
        governor_builder
            .finish()
            .expect("governor config has non-zero period and burst"),
    );

    // Reclaim idle per-IP buckets so the limiter map cannot grow without bound.
    let limiter = governor_conf.limiter().clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            limiter.retain_recent();
        }
    });

    // Applied outermost-first: rate limit rejects floods cheaply, the concurrency
    // limit caps in-flight work, then the timeout bounds each surviving request —
    // all ahead of the per-route auth middleware and its pre-auth DB lookup.
    let api = read_routes
        .merge(write_routes)
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(REQUEST_TIMEOUT_SECS),
        ))
        .layer(GlobalConcurrencyLimitLayer::new(MAX_INFLIGHT_REQUESTS))
        .layer(GovernorLayer::new(governor_conf));

    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api)
        .with_state(state)
}

async fn healthz() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok" }))
}

#[derive(Serialize)]
struct LatestEntry {
    value: f64,
    ts: i64,
    time: String,
    age_secs: i64,
}

async fn latest(
    State(state): State<AppState>,
) -> Result<Json<HashMap<String, LatestEntry>>, ApiError> {
    let now = Utc::now().timestamp();
    let observations = state.storage.latest().await?;
    let entries = observations
        .into_iter()
        .map(|obs| {
            let time = DateTime::<Utc>::from_timestamp(obs.ts, 0)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_default();
            (
                obs.metric,
                LatestEntry {
                    value: obs.value,
                    ts: obs.ts,
                    time,
                    // saturating: guards against overflow if a pre-existing row
                    // has an out-of-range ts (new writes are bounds-checked at ingest).
                    age_secs: now.saturating_sub(obs.ts),
                },
            )
        })
        .collect();
    Ok(Json(entries))
}

async fn list_metrics(State(state): State<AppState>) -> Result<Json<Vec<String>>, ApiError> {
    Ok(Json(state.storage.metrics().await?))
}

#[derive(Deserialize)]
struct DistributionQuery {
    /// e.g. "90s", "15m", "24h", "7d". Defaults to 24h.
    window: Option<String>,
    buckets: Option<usize>,
}

async fn distribution(
    State(state): State<AppState>,
    Path(metric): Path<String>,
    Query(query): Query<DistributionQuery>,
) -> Result<Response, ApiError> {
    let window_raw = query.window.as_deref().unwrap_or("24h");
    let Some(window_secs) = stats::parse_window(window_raw) else {
        return Ok(client_error(
            StatusCode::BAD_REQUEST,
            "invalid window; use e.g. 90s, 15m, 24h, 7d",
        ));
    };
    if window_secs > MAX_WINDOW_SECS {
        return Ok(client_error(
            StatusCode::BAD_REQUEST,
            "window too large; maximum is 30d",
        ));
    }
    let buckets = query.buckets.unwrap_or(20).clamp(1, 500);

    let now = Utc::now().timestamp();
    let samples = state
        .storage
        .samples(&metric, now - window_secs, now + 1)
        .await?;

    match stats::compute(&metric, window_secs, samples, buckets) {
        Some(dist) => Ok(Json(dist).into_response()),
        None => Ok(client_error(
            StatusCode::NOT_FOUND,
            "no samples for metric in window",
        )),
    }
}

#[derive(Deserialize)]
struct ObservationIn {
    metric: String,
    value: f64,
    /// Unix seconds. Defaults to the server's current time.
    ts: Option<i64>,
}

async fn ingest(
    State(state): State<AppState>,
    Extension(token): Extension<TokenInfo>,
    Json(body): Json<Vec<ObservationIn>>,
) -> Result<Response, ApiError> {
    let now = Utc::now().timestamp();
    if body.len() > MAX_OBSERVATIONS_PER_REQUEST {
        return Ok(client_error(
            StatusCode::BAD_REQUEST,
            "too many observations in one request",
        ));
    }
    let mut observations = Vec::with_capacity(body.len());
    for obs in body {
        if let Err(msg) = validate_metric(&obs.metric) {
            return Ok(client_error(StatusCode::BAD_REQUEST, msg));
        }
        // Per-namespace write authorization: a scoped token may only write
        // metrics under its own `<prefix>.`. `None` prefix = unrestricted.
        if let Some(prefix) = &token.prefix {
            if !metric_in_namespace(&obs.metric, prefix) {
                return Ok(client_error(
                    StatusCode::FORBIDDEN,
                    "metric outside this token's namespace",
                ));
            }
        }
        if !obs.value.is_finite() {
            return Ok(client_error(
                StatusCode::BAD_REQUEST,
                "value must be finite",
            ));
        }
        let ts = obs.ts.unwrap_or(now);
        if ts < 0 || ts > now + MAX_FUTURE_SKEW_SECS {
            return Ok(client_error(
                StatusCode::BAD_REQUEST,
                "ts out of range (must be >= 0 and not in the future)",
            ));
        }
        observations.push(Observation {
            metric: obs.metric,
            value: obs.value,
            ts,
        });
    }
    state.storage.insert_observations(&observations).await?;
    tracing::info!(
        token = %token.name,
        count = observations.len(),
        "ingested observations"
    );
    Ok(Json(serde_json::json!({ "inserted": observations.len() })).into_response())
}

/// Metric names must be non-empty, bounded, and restricted to a safe charset so
/// they cannot inject control characters into downstream consumers or grow
/// storage keys without bound.
fn validate_metric(metric: &str) -> Result<(), &'static str> {
    if metric.is_empty() {
        return Err("metric must be non-empty");
    }
    if metric.len() > MAX_METRIC_LEN {
        return Err("metric name too long");
    }
    if !metric
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("metric may only contain [A-Za-z0-9._-]");
    }
    Ok(())
}

/// True when `metric` belongs to the `<prefix>.` namespace (or equals it).
fn metric_in_namespace(metric: &str, prefix: &str) -> bool {
    metric == prefix
        || metric
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

fn client_error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

pub struct ApiError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(err: E) -> Self {
        Self(err.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        tracing::error!("request failed: {:#}", self.0);
        client_error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_enforcement() {
        assert!(metric_in_namespace("belak.temperature", "belak"));
        assert!(metric_in_namespace("belak", "belak"));
        // A sibling prefix must not be writable, even as a string prefix.
        assert!(!metric_in_namespace("belaktown.temperature", "belak"));
        assert!(!metric_in_namespace("other.temperature", "belak"));
        assert!(!metric_in_namespace("belak", "other"));
    }

    #[test]
    fn metric_validation() {
        assert!(validate_metric("belak.temperature").is_ok());
        assert!(validate_metric("").is_err());
        assert!(validate_metric("has space").is_err());
        assert!(validate_metric("has\nnewline").is_err());
        assert!(validate_metric(&"x".repeat(MAX_METRIC_LEN + 1)).is_err());
    }
}
