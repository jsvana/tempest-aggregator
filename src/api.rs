use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{middleware, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::auth;
use crate::config::Config;
use crate::models::Observation;
use crate::stats;
use crate::storage::Storage;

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

    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", read_routes.merge(write_routes))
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
                    age_secs: now - obs.ts,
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
    Json(body): Json<Vec<ObservationIn>>,
) -> Result<Response, ApiError> {
    let now = Utc::now().timestamp();
    let mut observations = Vec::with_capacity(body.len());
    for obs in body {
        if obs.metric.is_empty() {
            return Ok(client_error(
                StatusCode::BAD_REQUEST,
                "metric must be non-empty",
            ));
        }
        if !obs.value.is_finite() {
            return Ok(client_error(
                StatusCode::BAD_REQUEST,
                "value must be finite",
            ));
        }
        observations.push(Observation {
            metric: obs.metric,
            value: obs.value,
            ts: obs.ts.unwrap_or(now),
        });
    }
    state.storage.insert_observations(&observations).await?;
    Ok(Json(serde_json::json!({ "inserted": observations.len() })).into_response())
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
