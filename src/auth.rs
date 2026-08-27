use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::api::AppState;

pub const SCOPE_READ: &str = "read";
pub const SCOPE_WRITE: &str = "write";

pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("twa_{}", hex::encode(bytes))
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub async fn require_read(State(state): State<AppState>, request: Request, next: Next) -> Response {
    authorize(state, request, next, SCOPE_READ).await
}

pub async fn require_write(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    authorize(state, request, next, SCOPE_WRITE).await
}

async fn authorize(state: AppState, request: Request, next: Next, scope: &str) -> Response {
    let Some(token) = bearer_token(&request) else {
        return error(StatusCode::UNAUTHORIZED, "missing bearer token");
    };
    let hash = hash_token(token);

    let scopes = if let Some(static_token) = state
        .config
        .auth
        .static_tokens
        .iter()
        .find(|t| t.token_sha256.eq_ignore_ascii_case(&hash))
    {
        Some(static_token.scopes.clone())
    } else {
        match state.storage.lookup_token(&hash).await {
            Ok(info) => info.map(|i| i.scopes),
            Err(err) => {
                tracing::error!("token lookup failed: {err:#}");
                return error(StatusCode::INTERNAL_SERVER_ERROR, "token lookup failed");
            }
        }
    };

    match scopes {
        Some(scopes) if scopes.iter().any(|s| s == scope) => next.run(request).await,
        Some(_) => error(
            StatusCode::FORBIDDEN,
            &format!("token lacks required scope: {scope}"),
        ),
        None => error(StatusCode::UNAUTHORIZED, "unknown token"),
    }
}

fn bearer_token(request: &Request) -> Option<&str> {
    request
        .headers()
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "error": message }))).into_response()
}
