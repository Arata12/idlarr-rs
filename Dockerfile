# syntax=docker/dockerfile:1
# Match glibc versions across both stages.
FROM rust:1-slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --locked --release \
    && cargo clean --release -p idlarr \
    && rm -rf src
COPY idlarr.user.js ./
COPY src ./src
COPY templates ./templates
RUN cargo build --locked --release && cp target/release/idlarr /idlarr

FROM debian:bookworm-slim
ARG PUID=1001
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid "${PUID}" --no-create-home idlarr \
    && mkdir /data /config && chown idlarr /data /config
COPY --from=builder /idlarr /usr/local/bin/idlarr
ARG IDLARR_VERSION=dev
ENV IDLARR_VERSION=${IDLARR_VERSION} PORT=8080 IDLARR_DB=/data/idlarr.db IDLARR_CONFIG=/config/trackers.yml
USER idlarr
EXPOSE 8080
HEALTHCHECK --interval=60s --timeout=5s --start-period=10s CMD ["idlarr","healthcheck"]
CMD ["idlarr"]
