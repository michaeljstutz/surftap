# syntax=docker/dockerfile:1.7

# Keep the Rust tag in step with `rust` in mise.toml and `rust-version` in
# hub/Cargo.toml.
FROM rust:1.100.1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS builder
WORKDIR /build/hub

COPY hub/Cargo.toml hub/Cargo.lock ./
COPY hub/crates ./crates
RUN --mount=type=cache,target=/build/hub/target \
    --mount=type=cache,target=/usr/local/cargo/registry \
    cargo build --release --locked --bin surftap \
    && cp target/release/surftap /usr/local/bin/surftap

FROM debian:bookworm-slim@sha256:88200866dfff7ea7f5cbcb6ec7c8a701889efe6fe859fe64d6990e4b07ea4171 AS runtime
# Debian point releases can retire exact package versions; keep the base image
# digest-pinned and let security updates resolve from the current bookworm repo.
# hadolint ignore=DL3008
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin surftap \
    && mkdir -p /data \
    && chown surftap:surftap /data \
    && chmod 700 /data

COPY --from=builder /usr/local/bin/surftap /usr/local/bin/surftap
COPY LICENSE /usr/share/doc/surftap/LICENSE

WORKDIR /data
USER surftap

ENV SURFTAP_BIND=0.0.0.0:47831
ENV SURFTAP_DATA_DIR=/data
EXPOSE 47831

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD curl --fail --silent --show-error http://127.0.0.1:47831/healthz || exit 1

ENTRYPOINT ["/usr/local/bin/surftap"]
CMD ["serve"]
