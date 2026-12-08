# syntax=docker/dockerfile:1

# FaceRecog container image: Rust monolith serving the built React SPA.
# CPU-only linux/amd64 (NFR-007). Migrations are embedded in the binary.

# --- SPA build ---------------------------------------------------------------
FROM node:26-trixie-slim AS web
WORKDIR /src/web
RUN npm install --global pnpm@11.24.0
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

# --- Rust build --------------------------------------------------------------
FROM rust:1.100-slim-trixie AS server
RUN apt-get update \
    && apt-get install -y --no-install-recommends g++ \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# Build dependencies first against stub sources so they cache across edits.
COPY Cargo.toml Cargo.lock build.rs ./
RUN mkdir -p src benches \
    && echo 'fn main() {}' > src/main.rs \
    && touch src/lib.rs benches/kiosk_latency.rs \
    && cargo build --release --locked \
    && rm -rf src benches
COPY src ./src
COPY benches ./benches
COPY migrations ./migrations
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

# --- Runtime -----------------------------------------------------------------
FROM debian:trixie-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends libstdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /app --shell /usr/sbin/nologin facerecog
WORKDIR /app
COPY --from=server /src/target/release/facerecog /usr/local/bin/facerecog
COPY --from=web /src/web/dist ./web/dist
ENV BIND_ADDR=0.0.0.0:8080 \
    WEB_DIST_DIR=/app/web/dist \
    RUN_MIGRATIONS=true
USER facerecog
EXPOSE 8080
ENTRYPOINT ["facerecog"]
CMD ["serve"]
