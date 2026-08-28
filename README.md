# tempest-aggregator

Aggregates weather data from any number of houses. Clients push observations
to a token-authenticated HTTP API (see [INTEGRATION.md](INTEGRATION.md) for
how to start publishing, including a Home Assistant automation recipe);
storage is pluggable, and the API exposes latest values and statistical
distributions per metric. An optional built-in poller can pull Home Assistant
entities instead of being pushed to.

## Quick start

```bash
cp config.example.toml config.toml   # edit HA url, token, entity ids
cargo run -- token create --name me --scopes read,write
cargo run -- serve
```

```bash
curl -H "Authorization: Bearer twa_..." http://localhost:8080/api/v1/latest
```

## Configuration

See `config.example.toml` for the full annotated config. Highlights:

- `storage.backend` — `sqlite` (persistent, default) or `memory` (ephemeral).
  Storage is behind a small `Storage` trait (`src/storage/mod.rs`), so adding
  Postgres/InfluxDB/VictoriaMetrics later is a matter of implementing one
  trait.
- `home_assistant` — optional pull mode: base URL, long-lived access token
  (or the `HA_TOKEN` env var), poll interval, and a list of
  `entity_id -> metric` mappings. Omit the whole section to run as a pure
  push-based API (clients write via `POST /api/v1/observations` — the
  reference deployment works this way, with Home Assistant pushing via a
  `rest_command` automation; see [INTEGRATION.md](INTEGRATION.md)).
- The config path defaults to `./config.toml`; override with `--config` or the
  `TWA_CONFIG` env var.

## Authentication

All `/api/v1` endpoints require a bearer token. Tokens are random,
SHA-256-hashed at rest, and carry `read` and/or `write` scopes:

```bash
tempest-aggregator token create --name grafana --scopes read
tempest-aggregator token create --name ingest --scopes read,write
tempest-aggregator token list
tempest-aggregator token revoke --name ingest
```

The token value is printed once at creation and cannot be recovered. With the
memory backend, tokens don't survive restarts — use `[[auth.static_tokens]]`
in the config (SHA-256 hex of the raw token) instead.

## API

| Method | Path | Scope | Description |
|--------|------|-------|-------------|
| GET | `/healthz` | none | Liveness check |
| GET | `/api/v1/latest` | read | Latest value per metric, with timestamp and age |
| GET | `/api/v1/metrics` | read | Known metric names |
| GET | `/api/v1/distributions/{metric}?window=24h&buckets=20` | read | min/max/mean/stddev, p50/p90/p95/p99, histogram |
| POST | `/api/v1/observations` | write | Ingest observations: `[{"metric": "temperature", "value": 21.5, "ts": 1787845024}]` (`ts` optional) |

Window suffixes: `s`, `m`, `h`, `d`, `w` (e.g. `90s`, `15m`, `24h`, `7d`).

## Docker

```bash
docker build -t tempest-aggregator .
mkdir -p config data
cp config.example.toml config/config.toml   # set storage.path = "/data/tempest.db"
docker run -d --name tempest-aggregator \
  -p 8080:8080 \
  -v "$PWD/config:/config:ro" \
  -v "$PWD/data:/data" \
  -e HA_TOKEN=... \
  tempest-aggregator

# Token management against the same volume:
docker exec tempest-aggregator tempest-aggregator token create --name me --scopes read
```

## Grafana

Grafana is a visualization layer, not a storage engine; two ways to hook it up:

1. **SQLite datasource** (`frser-sqlite-datasource` plugin) pointed at the
   database file — full SQL over the `observations(metric, value, ts)` table.
2. **Infinity/JSON API datasource** pointed at this API with a read token in
   the `Authorization` header — good for `/latest` and `/distributions`.
