use anyhow::{Context, Result};
use async_trait::async_trait;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use sqlx::Row;

use crate::models::{Observation, TokenInfo};

use super::Storage;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS observations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    metric TEXT NOT NULL,
    value REAL NOT NULL,
    ts INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_observations_metric_ts ON observations(metric, ts);
CREATE TABLE IF NOT EXISTS tokens (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    token_hash TEXT NOT NULL UNIQUE,
    scopes TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    prefix TEXT
);
"#;

pub struct SqliteStorage {
    pool: SqlitePool,
}

impl SqliteStorage {
    pub async fn open(path: &str) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .with_context(|| format!("opening sqlite database at {path}"))?;
        sqlx::raw_sql(SCHEMA)
            .execute(&pool)
            .await
            .context("applying sqlite schema")?;
        migrate(&pool).await.context("migrating sqlite schema")?;
        Ok(Self { pool })
    }
}

/// Additive migrations for databases created before a column existed.
/// `CREATE TABLE IF NOT EXISTS` never alters an existing table, so new columns
/// have to be added explicitly and idempotently.
async fn migrate(pool: &SqlitePool) -> Result<()> {
    let has_prefix = sqlx::query("SELECT 1 FROM pragma_table_info('tokens') WHERE name = 'prefix'")
        .fetch_optional(pool)
        .await?
        .is_some();
    if !has_prefix {
        sqlx::query("ALTER TABLE tokens ADD COLUMN prefix TEXT")
            .execute(pool)
            .await?;
    }
    Ok(())
}

#[async_trait]
impl Storage for SqliteStorage {
    async fn insert_observations(&self, observations: &[Observation]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        for obs in observations {
            sqlx::query("INSERT INTO observations (metric, value, ts) VALUES (?, ?, ?)")
                .bind(&obs.metric)
                .bind(obs.value)
                .bind(obs.ts)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn latest(&self) -> Result<Vec<Observation>> {
        // Pick exactly one row per metric via the unique id, breaking ts ties by
        // most-recent insert (id DESC). A bare-column GROUP BY would otherwise
        // return `value` from an arbitrary row of the tied group.
        let rows = sqlx::query(
            r#"
            SELECT o.metric, o.value, o.ts
            FROM observations o
            WHERE o.id = (
                SELECT i.id FROM observations i
                WHERE i.metric = o.metric
                ORDER BY i.ts DESC, i.id DESC
                LIMIT 1
            )
            ORDER BY o.metric
            "#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| Observation {
                metric: row.get("metric"),
                value: row.get("value"),
                ts: row.get("ts"),
            })
            .collect())
    }

    async fn samples(&self, metric: &str, since: i64, until: i64) -> Result<Vec<f64>> {
        let rows = sqlx::query(
            "SELECT value FROM observations WHERE metric = ? AND ts >= ? AND ts < ? ORDER BY ts",
        )
        .bind(metric)
        .bind(since)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| row.get("value")).collect())
    }

    async fn metrics(&self) -> Result<Vec<String>> {
        let rows = sqlx::query("SELECT DISTINCT metric FROM observations ORDER BY metric")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.into_iter().map(|row| row.get("metric")).collect())
    }

    async fn create_token(
        &self,
        name: &str,
        token_hash: &str,
        scopes: &[String],
        created_at: i64,
        prefix: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO tokens (name, token_hash, scopes, created_at, prefix) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(name)
        .bind(token_hash)
        .bind(scopes.join(","))
        .bind(created_at)
        .bind(prefix)
        .execute(&self.pool)
        .await
        .with_context(|| format!("creating token {name} (name must be unique)"))?;
        Ok(())
    }

    async fn lookup_token(&self, token_hash: &str) -> Result<Option<TokenInfo>> {
        let row =
            sqlx::query("SELECT name, scopes, created_at, prefix FROM tokens WHERE token_hash = ?")
                .bind(token_hash)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|row| TokenInfo {
            name: row.get("name"),
            scopes: parse_scopes(row.get("scopes")),
            created_at: row.get("created_at"),
            prefix: row.get("prefix"),
        }))
    }

    async fn list_tokens(&self) -> Result<Vec<TokenInfo>> {
        let rows = sqlx::query("SELECT name, scopes, created_at, prefix FROM tokens ORDER BY name")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| TokenInfo {
                name: row.get("name"),
                scopes: parse_scopes(row.get("scopes")),
                created_at: row.get("created_at"),
                prefix: row.get("prefix"),
            })
            .collect())
    }

    async fn revoke_token(&self, name: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM tokens WHERE name = ?")
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

fn parse_scopes(raw: String) -> Vec<String> {
    raw.split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}
