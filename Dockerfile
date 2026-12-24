# The web UI, as plain files.
FROM node:22-trixie-slim AS web
WORKDIR /src/web
ENV NEXT_TELEMETRY_DISABLED=1
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web ./
RUN npm run build

FROM rust:1-slim-trixie AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY vendor vendor
COPY crates crates
# The MCP server hands these to agents.
COPY AGENTS.md CONTRIBUTING.md ./
COPY docs docs
# The caches make the next build faster. They are not part of the image, so the
# result is copied out of them.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p mocknet-server \
    && cp target/release/mocknet-server /usr/local/bin/

FROM debian:trixie-slim
# `ip` is for IP mode, see compose.ip-mode.yaml.
RUN apt-get update \
    && apt-get install -y --no-install-recommends iproute2 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --home-dir /data --create-home mocknet
COPY --from=server /usr/local/bin/mocknet-server /usr/local/bin/
COPY --from=web /src/web/out /usr/share/mocknet/web
COPY profiles /usr/share/mocknet/profiles
COPY docker/*.yaml /etc/mocknet/
COPY LICENSE /usr/share/doc/mocknet/
COPY vendor/russh/LICENSE /usr/share/doc/mocknet/LICENSE-russh
LABEL org.opencontainers.image.source=https://github.com/tylersiemers/mocknet \
      org.opencontainers.image.description="Simulates up to 10,000 network devices over SSH" \
      org.opencontainers.image.licenses=MIT
USER mocknet
VOLUME /data
EXPOSE 8080
CMD ["mocknet-server", "/etc/mocknet/mocknet.yaml"]
