# Build stage
FROM rust:1-slim-bookworm AS builder
WORKDIR /app

# Cache dependencies separately from source changes.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs \
    && cargo build --release \
    && rm -rf src target/release/tempest-aggregator target/release/deps/tempest_aggregator*

COPY src ./src
RUN cargo build --release

# Runtime stage
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/tempest-aggregator /usr/local/bin/tempest-aggregator

# Mount your config at /config/config.toml and point storage.path at /data.
ENV TWA_CONFIG=/config/config.toml
VOLUME ["/config", "/data"]
EXPOSE 8080

ENTRYPOINT ["tempest-aggregator"]
CMD ["serve"]
