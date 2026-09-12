# Build stage
FROM rust:1-slim-bookworm@sha256:ebd900bae66fd508b466cef82d64a83a5fb34682e4c8b2797a42908bddc95a57 AS builder
WORKDIR /app

# Cache dependencies separately from source changes.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs \
    && cargo build --release --locked \
    && rm -rf src target/release/tempest-aggregator target/release/deps/tempest_aggregator*

COPY src ./src
RUN cargo build --release --locked

# Runtime stage
FROM debian:bookworm-slim@sha256:88200866dfff7ea7f5cbcb6ec7c8a701889efe6fe859fe64d6990e4b07ea4171
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/tempest-aggregator /usr/local/bin/tempest-aggregator

# Run as an unprivileged user. /config holds the Home Assistant token and /data
# holds the token-hash database, so the service should not run as root.
RUN useradd --system --uid 10001 --user-group --no-create-home app \
    && mkdir -p /data \
    && chown app:app /data

# Mount your config at /config/config.toml (read-only). The storage default is
# /data/tempest.db; WORKDIR /data also keeps any relative path inside the volume.
ENV TWA_CONFIG=/config/config.toml
WORKDIR /data
VOLUME ["/config", "/data"]
EXPOSE 8080
USER 10001:10001

ENTRYPOINT ["tempest-aggregator"]
CMD ["serve"]
