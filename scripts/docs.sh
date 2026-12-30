#!/usr/bin/env bash
# Builds the user guide for /doc (DOC001, design/documentation.md): docs/ with Jekyll and
# Just the Docs, the gems of doc-build/Gemfile.lock, in a Ruby container.
# Usage: scripts/docs.sh [OUT]   (default public/doc: `cargo leptos build` and `watch` copy
# it to target/site/doc, where the server finds it; git-ignored)
# The image build (Containerfile) runs the same steps without podman.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/public/doc}"
IMAGE="docker.io/library/ruby:3.4-bookworm"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml" | head -1)"
mkdir -p "$OUT"
podman run --rm -v "$ROOT:/src:ro,Z" -v "$OUT:/out:Z" -e "VERSION=$VERSION" \
  "$IMAGE" \
  /src/doc-build/build.sh /src /out
