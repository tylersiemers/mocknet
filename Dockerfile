# The web UI, as plain files.
FROM node:22-trixie-slim AS web
WORKDIR /src/web
ENV NEXT_TELEMETRY_DISABLED=1
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web ./
RUN npm run build

# MockNet's crates without their code, which leaves only their dependencies.
FROM rust:1-slim-trixie AS manifests
WORKDIR /src
COPY crates crates
RUN find crates -type f ! -name Cargo.toml ! -path '*/src/lib.rs' ! -path '*/src/main.rs' -delete \
    && for file in crates/*/src/lib.rs; do : > "$file"; done \
    && for file in crates/*/src/main.rs; do echo 'fn main() {}' > "$file"; done

FROM rust:1-slim-trixie AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY vendor vendor
# Compiling the dependencies takes most of the time. This layer is only built
# again when they change.
COPY --from=manifests /src/crates crates
RUN cargo build --release --locked -p mocknet-server
COPY crates crates
# The MCP server hands these to agents.
COPY AGENTS.md CONTRIBUTING.md ./
COPY docs docs
# Cargo goes by the time of a change, and the code can be older than the layer
# above.
RUN find crates -name '*.rs' -exec touch {} + \
    && cargo build --release --locked -p mocknet-server \
    && cp target/release/mocknet-server /usr/local/bin/ \
    && rm -r target # keeps this layer small, which saves time when it is cached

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
