# syntax=docker/dockerfile:1
#
# The web version of Meron, built from the Meron source passed as the `meron`
# build context: a git URL pinned to meron.rev, or a local checkout (see
# demo/README.md).

FROM rust:1-bookworm AS core
RUN apt-get update && apt-get install -y --no-install-recommends libdbus-1-dev pkg-config perl \
	protobuf-compiler libprotobuf-dev \
	&& rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY --from=meron . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
	--mount=type=cache,target=/src/meron-core/target \
	cargo build --release --locked --manifest-path meron-core/Cargo.toml \
	&& cp meron-core/target/release/meron-core /meron-core

FROM oven/bun:1 AS frontend
WORKDIR /src
COPY --from=meron . .
RUN cd desktop/frontend && bun install --frozen-lockfile && bun run build

FROM golang:1.26-bookworm AS web
WORKDIR /src
COPY --from=meron . .
COPY --from=frontend /src/desktop/frontend/dist desktop/frontend/dist
RUN --mount=type=cache,target=/go/pkg/mod \
	cd web && CGO_ENABLED=0 go build -tags server,production -o /meron-web .

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends libdbus-1-3 python3 ca-certificates \
	&& rm -rf /var/lib/apt/lists/* \
	&& useradd --create-home --uid 1000 meron
# meron-web finds the core beside itself.
COPY --from=core /meron-core /opt/meron/meron-core
COPY --from=web /meron-web /opt/meron/meron-web
COPY seed.py avatars.py /opt/meron/
USER meron
WORKDIR /home/meron
ENV WAILS_SERVER_HOST=0.0.0.0 WAILS_SERVER_PORT=8080
EXPOSE 8080
ENTRYPOINT ["python3", "/opt/meron/seed.py"]
