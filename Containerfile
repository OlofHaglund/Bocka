# Self-hosted image (DP001, design/deployment.md). Build from the project root:
#   podman build -f Containerfile -t bocka:dev .
# Secrets are never part of the image and never build arguments. The release workflow (PB001,
# design/release.md) builds this file and adds the OCI labels.

# ---- Build stage: server binary and site (WebAssembly + CSS) ----
FROM docker.io/library/rust:1-bookworm AS build
WORKDIR /src
# rust-toolchain.toml selects the stable channel and the wasm32 target; the
# explicit target add keeps the build working if the file changes.
RUN rustup target add wasm32-unknown-unknown \
    && cargo install --locked cargo-leptos --version 0.3.11
COPY . .
# Cache mounts keep the crate downloads and compiled dependencies between
# builds; the artifacts are copied out because the target mount is not kept.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/root/.cache/cargo-leptos \
    --mount=type=cache,target=/src/target \
    cargo leptos build --release \
    && mkdir -p /out \
    && cp target/release/bocka /out/bocka \
    && cp -r target/site /out/site \
    && mkdir /out/data

# ---- Guide stage: docs/ for /doc with Jekyll and Just the Docs (DOC001) ----
# The gems are installed from doc-build/Gemfile.lock, with their checksums, before the
# rest is copied, so the layer is reused until the lock file changes.
FROM docker.io/library/ruby:3.4-bookworm AS docs
WORKDIR /src
COPY doc-build/Gemfile doc-build/Gemfile.lock doc-build/
RUN BUNDLE_GEMFILE=/src/doc-build/Gemfile BUNDLE_FROZEN=true bundle install --quiet
COPY Cargo.toml ./
COPY doc-build doc-build
COPY docs docs
RUN mkdir -p /out/doc \
    && VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)" \
       doc-build/build.sh /src /out/doc

# ---- Runtime stage: distroless, binary and site only (PB001) ----
# glibc and CA certificates, no shell and no package manager. The build stage is
# Debian 12 (bookworm), so the binary's glibc matches cc-debian12. The base image's
# PATH contains /usr/local/bin, so `podman exec <ctr> bocka reset-password` works.
FROM gcr.io/distroless/cc-debian12
COPY --from=build /out/bocka /usr/local/bin/bocka
COPY --from=build /out/site /app/site
COPY --from=docs /out/doc /app/site/doc
# The place for the volume with the data file. A new volume gets the owner of this folder.
# DATA_FILE is not set here: without a volume the data would vanish with the container.
COPY --from=build --chown=10001:10001 /out/data /data
ENV LEPTOS_SITE_ROOT=/app/site \
    LEPTOS_SITE_ADDR=0.0.0.0:3000
# Numeric user and group: the base has no passwd entry for them, which the app
# does not need.
LABEL org.opencontainers.image.licenses="GPL-3.0-only"
USER 10001:10001
EXPOSE 3000
CMD ["bocka"]
