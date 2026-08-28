# House weather integration

The aggregator lives at **`https://tempest.westpeninsulashould.works`**
and collects weather from everyone's houses. The seabird `!tempest` command
prints the latest line for every house reporting.

You need the API token you were given. Keep it secret. Traffic is TLS
(Let's Encrypt), so tokens are encrypted in transit.

## Getting started

1. **Get a write token** from jsvana (a `twa_...` string). Tokens are scoped;
   yours can read and write.
2. **Pick a house name** — a short lowercase prefix like `belak`. It becomes
   part of every metric name and is how the bot labels your line.
3. **Publish on a schedule** using whichever of the recipes below fits your
   setup, and check your line shows up:

```bash
curl -H "Authorization: Bearer twa_YOUR_TOKEN" \
  https://tempest.westpeninsulashould.works/api/v1/latest
```

or just type `!tempest` in chat.

## Recipe: Home Assistant

If your weather station already feeds Home Assistant, add a `rest_command`
plus a one-minute automation. This is how jsvana's house publishes.

In `configuration.yaml` (adjust the entity IDs to yours — Developer Tools →
States — and add or drop metrics freely):

```yaml
rest_command:
  tempest_aggregator_push:
    url: "https://tempest.westpeninsulashould.works/api/v1/observations"
    method: post
    content_type: "application/json"
    headers:
      authorization: "Bearer twa_YOUR_TOKEN"
    payload: >-
      {%- set entities = {
        'temperature': 'sensor.your_station_temperature',
        'humidity': 'sensor.your_station_humidity',
        'pressure': 'sensor.your_station_pressure',
        'wind_speed': 'sensor.your_station_wind_speed',
        'wind_gust': 'sensor.your_station_wind_gust',
        'wind_direction': 'sensor.your_station_wind_direction',
        'rain_rate': 'sensor.your_station_rain_rate',
        'uv_index': 'sensor.your_station_uv_index',
      } -%}
      [{%- for name, entity_id in entities.items() if is_number(states(entity_id)) -%}
      {"metric": "yourname.{{ name }}", "value": {{ states(entity_id) }}}{{ "," if not loop.last }}
      {%- endfor -%}]
```

The `is_number` filter drops `unavailable`/`unknown` sensors instead of
producing broken JSON.

In `automations.yaml` (or via the UI):

```yaml
- id: tempest_aggregator_push
  alias: Push weather to tempest-aggregator
  triggers:
    - trigger: time_pattern
      minutes: /1
  actions:
    - action: rest_command.tempest_aggregator_push
  mode: single
```

Restart Home Assistant once (a brand-new `rest_command:` block only loads at
startup; after that, edits just need a `rest_command` reload).

## Recipe: cron + curl

No Home Assistant needed — anything that can make an HTTP request works.
Wherever your numbers come from (station API, scraping, a sensor script):

```bash
# /etc/cron.d/tempest-push  (or a systemd timer)
* * * * * you /usr/local/bin/push-weather.sh
```

```bash
#!/bin/sh
# push-weather.sh — replace the echo with however you read your station
TEMP=$(echo 72.5)
HUMIDITY=$(echo 61)
curl -s -X POST \
  -H "Authorization: Bearer twa_YOUR_TOKEN" \
  -H "Content-Type: application/json" \
  -d "[{\"metric\":\"yourname.temperature\",\"value\":$TEMP},
       {\"metric\":\"yourname.humidity\",\"value\":$HUMIDITY}]" \
  https://tempest.westpeninsulashould.works/api/v1/observations
```

## The API, in general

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
  https://tempest.westpeninsulashould.works/api/v1/observations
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
  https://tempest.westpeninsulashould.works/api/v1/latest

# All known metric names
curl -H "Authorization: Bearer twa_YOUR_TOKEN" \
  https://tempest.westpeninsulashould.works/api/v1/metrics

# Distribution over a window: count/min/max/mean/stddev, p50/p90/p95/p99,
# histogram. Window suffixes: s, m, h, d, w. Buckets 1-500 (default 20).
curl -H "Authorization: Bearer twa_YOUR_TOKEN" \
  "https://tempest.westpeninsulashould.works/api/v1/distributions/jsvana.temperature?window=24h&buckets=20"
```

## Chat

`!tempest` in any seabird channel prints one line per house:

```
jsvana: Currently 62.1°F, Feels Like 62.0°F. High 79.8°F, Low 62.1°F. Humidity 85%.
```

High/Low are over the last 24 hours. A house whose freshest sample is older
than 15 minutes gets a "Last report X ago" note so stale feeds are obvious.
