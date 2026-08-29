use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::api::AppState;
use crate::models::TokenInfo;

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

async fn authorize(state: AppState, mut request: Request, next: Next, scope: &str) -> Response {
    let Some(token) = bearer_token(&request) else {
        return error(StatusCode::UNAUTHORIZED, "missing bearer token");
    };
    let hash = hash_token(token);

    let info = if let Some(static_token) = state
        .config
        .auth
        .static_tokens
        .iter()
        .find(|t| t.token_sha256.eq_ignore_ascii_case(&hash))
    {
        Some(TokenInfo {
            name: static_token
                .prefix
                .clone()
                .map(|p| format!("static:{p}"))
                .unwrap_or_else(|| "static".to_string()),
            scopes: static_token.scopes.clone(),
            created_at: 0,
            prefix: static_token.prefix.clone(),
        })
    } else {
        match state.storage.lookup_token(&hash).await {
            Ok(info) => info,
            Err(err) => {
                tracing::error!("token lookup failed: {err:#}");
                return error(StatusCode::INTERNAL_SERVER_ERROR, "token lookup failed");
            }
        }
    };

    match info {
        Some(info) if info.scopes.iter().any(|s| s == scope) => {
            // Make the authenticated identity available to handlers (e.g. for
            // per-namespace write authorization and attribution).
            request.extensions_mut().insert(info);
            next.run(request).await
        }
        Some(_) => error(
            StatusCode::FORBIDDEN,
            &format!("token lacks required scope: {scope}"),
        ),
        None => {
            tracing::warn!("authentication failed: unknown token");
            error(StatusCode::UNAUTHORIZED, "unknown token")
        }
    }
}

fn bearer_token(request: &Request) -> Option<&str> {
    let header = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    // RFC 9110 §11.1: the auth scheme is case-insensitive.
    let (scheme, credential) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let credential = credential.trim();
    (!credential.is_empty()).then_some(credential)
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "error": message }))).into_response()
}
