FROM node:26-bookworm-slim AS node
RUN npm install --global pnpm@10.8.0

FROM rust:1.100.1-bookworm AS build
COPY --from=node /usr/local/ /usr/local/
WORKDIR /build
COPY web/package.json web/pnpm-lock.yaml web/
RUN pnpm --dir web install --frozen-lockfile
COPY Cargo.toml Cargo.lock build.rs ./
COPY src src
COPY web/index.html web/tsconfig.json web/vite.config.ts web/
COPY web/src web/src
RUN cargo build --release --locked

FROM debian:bookworm-slim
WORKDIR /app
RUN mkdir /app/data && chown 10001:10001 /app/data
COPY --from=build /build/target/release/pbpb /usr/local/bin/pbpb
USER 10001:10001
ENV LISTEN_ADDRESS=0.0.0.0 LISTEN_PORT=10002
EXPOSE 10002
ENTRYPOINT ["/usr/local/bin/pbpb"]
