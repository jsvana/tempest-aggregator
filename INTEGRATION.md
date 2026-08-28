# House weather integration

The aggregator lives at **`http://tempest.westpeninsulashould.works:8095`**
and collects weather from everyone's houses. The seabird `!tempest` command
prints the latest line for every house reporting.

You need the API token you were given. Keep it secret — and note the API is
plain HTTP, so don't reuse a token value you care about elsewhere.

## Pushing your house's weather

One request, as often as you like (once a minute is plenty):

```bash
curl -X POST \
  -H "Authorization: Bearer twa_YOUR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '[
    {"metric": "yourname.temperature", "value": 72.5},
    {"metric": "yourname.humidity",    "value": 61},
    {"metric": "yourname.wind_speed",  "value": 4.2},
    {"metric": "yourname.wind_gust",   "value": 9.1},
    {"metric": "yourname.wind_direction", "value": 270},
    {"metric": "yourname.rain_rate",   "value": 0.0},
    {"metric": "yourname.uv_index",    "value": 3.2},
    {"metric": "yourname.pressure",    "value": 29.92}
  ]' \
  http://tempest.westpeninsulashould.works:8095/api/v1/observations
```

Rules:

- **Metric names are `<house>.<metric>`** — the prefix is your house name and
  is how the bot groups output. Use the same prefix consistently.
- **Units are imperial**: °F, mph, degrees (wind), in/h (rain rate), inHg
  (pressure). The bot renders these suffixes blindly.
- Every metric is optional; send what you have. The bot formats
  `temperature`, `feels_like`, `humidity`, `wind_speed` (or
  `wind_speed_average`), `wind_gust`, `wind_direction`, `rain_rate`,
  `uv_index`, and `pressure`. Anything else (e.g. `yourname.battery`) is
  stored and queryable but not shown in chat.
- Timestamps default to server time on arrival; you can backfill with an
  optional `"ts"` field (unix seconds).
- The response is `{"inserted": N}` on success; `401`/`403` mean a bad or
  read-only token.

## Reading

```bash
# Latest value per metric, all houses
curl -H "Authorization: Bearer twa_YOUR_TOKEN" \
  http://tempest.westpeninsulashould.works:8095/api/v1/latest

# All known metric names
curl -H "Authorization: Bearer twa_YOUR_TOKEN" \
  http://tempest.westpeninsulashould.works:8095/api/v1/metrics

# Distribution over a window: count/min/max/mean/stddev, p50/p90/p95/p99,
# histogram. Window suffixes: s, m, h, d, w. Buckets 1-500 (default 20).
curl -H "Authorization: Bearer twa_YOUR_TOKEN" \
  "http://tempest.westpeninsulashould.works:8095/api/v1/distributions/jsvana.temperature?window=24h&buckets=20"
```

## Chat

`!tempest` in any seabird channel prints one line per house:

```
jsvana: 🌡️ 77.0°F 💧 66% 🌬️ 3.0 mph (gust 5.2, N) ☀️ UV 2.5 29.93 inHg — 42s ago
```

The age at the end is the freshest sample for that house, so you can tell at
a glance whose feed has gone stale.
