#!/usr/bin/env bash
# Tests, lints and builds the Linux app inside Docker, as the calling user.
# Usage: scripts/linux-build.sh [check|bundle]
#   check  (default) cargo test, cargo clippy, frontend tests and a release build of the binary
#   bundle the same, then the installers (deb, rpm, AppImage) into dist-linux/
set -euo pipefail

mode="${1:-check}"
root="$(cd "$(dirname "$0")/.." && pwd)"
image="mirza-desktop-linux-build"

docker build -q -t "$image" -f "$root/docker/linux-build.Dockerfile" "$root/docker" >/dev/null

# Build outputs and caches stay in a Docker volume, not in the checkout.
docker volume create mirza-desktop-cache >/dev/null
docker run --rm -v mirza-desktop-cache:/cache "$image" chown "$(id -u):$(id -g)" /cache

read -r -d '' steps <<'STEPS' || true
set -euo pipefail
mkdir -p "$HOME"
bun install --frozen-lockfile
bun test
bun run build
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
if [ "$MODE" = "bundle" ]; then
  # AppImage tools need FUSE, which a container does not have: unpack and run instead.
  APPIMAGE_EXTRACT_AND_RUN=1 bun tauri build
  rm -rf /work/dist-linux && mkdir -p /work/dist-linux
  find "$CARGO_TARGET_DIR/release/bundle" -maxdepth 2 -type f \( -name '*.deb' -o -name '*.rpm' -o -name '*.AppImage' \) -exec cp {} /work/dist-linux/ \;
  ls -la /work/dist-linux
else
  # Through the Tauri CLI, so the window files are built into the binary.
  bun tauri build --no-bundle
  ls -la "$CARGO_TARGET_DIR/release/mirza-desktop"
fi
STEPS

docker run --rm \
  --user "$(id -u):$(id -g)" \
  -e HOME=/cache/home \
  -e CARGO_HOME=/cache/cargo \
  -e CARGO_TARGET_DIR=/cache/target \
  -e MODE="$mode" \
  -v mirza-desktop-cache:/cache \
  -v "$root":/work \
  -w /work \
  "$image" bash -c "$steps"
