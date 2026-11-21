#!/usr/bin/env bash
# Tests and builds the Windows app on Linux, inside Docker, as the calling user.
# The tests run as Windows programs under Wine. The installer is NSIS (setup .exe);
# the MSI needs WiX, which runs only on Windows.
# Usage: scripts/windows-build.sh [check|bundle]
#   check  (default) frontend tests, cargo test, cargo clippy, a release build of the .exe
#   bundle the same, then the installer into dist-windows/
set -euo pipefail

mode="${1:-check}"
root="$(cd "$(dirname "$0")/.." && pwd)"
image="mirza-desktop-windows-build"

docker build -q -t "$image" -f "$root/docker/windows-build.Dockerfile" "$root/docker" >/dev/null

docker volume create mirza-desktop-win-cache >/dev/null
docker run --rm -v mirza-desktop-win-cache:/cache "$image" chown "$(id -u):$(id -g)" /cache

read -r -d '' steps <<'STEPS' || true
set -euo pipefail
mkdir -p "$HOME"
export XWIN_ACCEPT_LICENSE=1 XWIN_CACHE_DIR=/cache/xwin WINEPREFIX=/cache/wine WINEDEBUG=-all
target=x86_64-pc-windows-msvc
# Downloads the Microsoft SDK once; then the name onnxruntime asks for (PathCch.lib),
# because the SDK files are lower case here and Linux names are case sensitive.
cargo xwin env --target "$target" >/dev/null
um="$XWIN_CACHE_DIR/xwin/sdk/lib/um/x86_64"
[ -e "$um/PathCch.lib" ] || ln -s pathcch.lib "$um/PathCch.lib"
bun install --frozen-lockfile
bun test
bun run build
cargo xwin test --workspace --target "$target"
# The engine with the real models (downloaded once into the cache), as the Windows program.
MIRZA_TEST_MODELS=/cache/test-models cargo xwin test -p mirza-desktop-engine --target "$target" --test real_model -- --ignored --nocapture
cargo xwin clippy --workspace --all-targets --target "$target" -- -D warnings
if [ "$MODE" = "bundle" ]; then
  bun tauri build --runner cargo-xwin --target "$target" --bundles nsis
  rm -rf /work/dist-windows && mkdir -p /work/dist-windows
  cp "$CARGO_TARGET_DIR/$target/release/bundle/nsis/"*.exe /work/dist-windows/
  ls -la /work/dist-windows
else
  bun tauri build --runner cargo-xwin --target "$target" --no-bundle
  ls -la "$CARGO_TARGET_DIR/$target/release/mirza-desktop.exe"
fi
STEPS

docker run --rm \
  --user "$(id -u):$(id -g)" \
  -e HOME=/cache/home \
  -e CARGO_HOME=/cache/cargo \
  -e CARGO_TARGET_DIR=/cache/target \
  -e MODE="$mode" \
  -v mirza-desktop-win-cache:/cache \
  -v "$root":/work \
  -w /work \
  "$image" bash -c "$steps"
