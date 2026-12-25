# syntax=docker/dockerfile:1.7

FROM rust:1.98-bookworm@sha256:9a73a5088750b4c95158ab26629c854c3d6fc4b173cb7bc8079ad252d8ed7bfa AS builder
WORKDIR /build

COPY hub/Cargo.toml hub/Cargo.lock ./hub/
COPY hub/src ./hub/src
COPY protocol ./protocol

WORKDIR /build/hub
RUN --mount=type=cache,target=/build/hub/target \
    --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --release --locked \
    && cp target/release/surftap /usr/local/bin/surftap

FROM debian:bookworm-slim@sha256:88200866dfff7ea7f5cbcb6ec7c8a701889efe6fe859fe64d6990e4b07ea4171 AS runtime
# hadolint ignore=DL3008
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin surftap \
    && mkdir -p /data \
    && chown surftap:surftap /data

COPY --from=builder /usr/local/bin/surftap /usr/local/bin/surftap

WORKDIR /data
USER surftap

ENV SURFTAP_BIND=0.0.0.0:47831
ENV SURFTAP_DATA_DIR=/data
EXPOSE 47831

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD curl --fail --silent --show-error http://127.0.0.1:47831/healthz || exit 1

ENTRYPOINT ["/usr/local/bin/surftap"]
CMD ["serve"]
