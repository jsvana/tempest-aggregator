use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub metric: String,
    pub value: f64,
    /// Unix seconds, UTC.
    pub ts: i64,
}

#[derive(Debug, Clone)]
pub struct TokenInfo {
    pub name: String,
    pub scopes: Vec<String>,
    pub created_at: i64,
}
