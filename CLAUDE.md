# CLAUDE.md

## Build & Test

```bash
cargo build            # build
cargo test             # unit tests
cargo clippy --all-targets   # lint
cargo fmt              # format
```

Quality gates before committing: `cargo fmt` -> `cargo clippy --all-targets` -> `cargo test`.

## What This Is

A Rust/Axum service that polls WeatherFlow Tempest sensor entities from the
Home Assistant REST API, stores samples in a pluggable backend (SQLite or
in-memory), and serves latest values and statistical distributions over a
bearer-token-authenticated HTTP API. Runs in a container (see `Dockerfile`).

## Architecture

- `src/main.rs` — CLI (clap): `serve` (default) and `token create|list|revoke`.
- `src/config.rs` — TOML config (`config.example.toml`); `HA_TOKEN` env fallback.
- `src/storage/mod.rs` — `Storage` trait (observations + tokens) and backend
  factory. New backends implement this trait.
  - `sqlite.rs` — sqlx/SQLite (WAL), schema applied at open.
  - `memory.rs` — in-memory, capped at 100k samples/metric.
- `src/ha.rs` — background poller: `GET /api/states/{entity_id}` per configured
  entity, numeric states stored as observations.
- `src/api.rs` — Axum router, `AppState`, handlers (`/healthz`, `/api/v1/*`).
- `src/auth.rs` — bearer-token middleware; tokens SHA-256-hashed, scopes
  `read`/`write`. Static tokens can come from config.
- `src/stats.rs` — distribution math (percentiles, histogram) and window
  parsing; unit tests live here.

Data model: flat `Observation { metric, value, ts }` — one row per sample.

## Code Standards

- Rust 2021 edition, rustfmt defaults, clippy clean.
- Runtime sqlx queries (no compile-time `DATABASE_URL` requirement).
- Errors: `anyhow` internally, `ApiError` -> JSON `{"error": ...}` at the API
  boundary; never leak internals in 500 bodies.
