#!/usr/bin/env bash
# Tries the built Linux app on a virtual X11 desktop inside Docker (no screen needed):
#   1. the app starts, and the global shortcut and `--toggle` both reach it;
#   2. text is pasted into a focused text field and the old clipboard comes back,
#      also under a Persian keyboard layout and with Alt still held;
#   3. with Wayland session variables the text is only copied.
# Run scripts/linux-build.sh first. It cannot try the microphone.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
image="mirza-desktop-linux-build"

docker run --rm --user "$(id -u):$(id -g)" \
  -e HOME=/cache/home -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target \
  -v mirza-desktop-cache:/cache -v "$root":/work -w /work "$image" \
  cargo build --release -p mirza-desktop --example paste_check

read -r -d '' steps <<'STEPS' || true
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends xvfb xdotool dbus-x11 xauth x11-xkb-utils xclip zenity openbox >/dev/null 2>&1
export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run XDG_SESSION_TYPE=x11 DISPLAY=:99 LANG=C.UTF-8
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 1
eval "$(dbus-launch --sh-syntax)"
openbox >/dev/null 2>&1 &
sleep 1
failed=0
check() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: expected [$3], got [$2]"; failed=1; fi; }

# 1. Start, shortcut, second launch.
/cache/target/release/mirza-desktop >/dev/null 2>&1 &
app=$!
sleep 6
kill -0 "$app" 2>/dev/null; check "the app is running" "$?" "0"
xdotool key ctrl+alt+space; sleep 2
/cache/target/release/mirza-desktop --toggle >/dev/null 2>&1; sleep 2
log="$(find "$HOME" -name events.jsonl)"
check "the log has the start event" "$(grep -c '"event":"app_start"' "$log")" "1"
# Not signed in, so each toggle is refused: one from the shortcut, one from --toggle.
check "the shortcut and --toggle reached the app" "$(grep -c '"event":"dictation_refused"' "$log")" "2"
kill "$app" 2>/dev/null

# 2. Paste into a focused field.
text='سلام دنیا، test 123'
paste_case() {
  printf 'old-clip' | xclip -selection clipboard
  zenity --entry --text t >/tmp/field.out 2>/dev/null &
  sleep 2
  window="$(xdotool search --sync --onlyvisible --class zenity | tail -1)"
  xdotool windowactivate --sync "$window" 2>/dev/null; xdotool windowfocus "$window"; sleep 0.5
  [ "${2:-}" = "hold-alt" ] && xdotool keydown alt
  out="$(/cache/target/release/examples/paste_check "$text" 0 2>&1 | grep -v dbind)"
  [ "${2:-}" = "hold-alt" ] && xdotool keyup alt
  sleep 0.5; xdotool key Return; sleep 1
  check "$1: the text is in the field" "$(cat /tmp/field.out)" "$text"
  check "$1: the old clipboard is back" "$(echo "$out" | grep -c 'clipboard after: Some("old-clip")')" "1"
}
paste_case "US layout"
setxkbmap ir; paste_case "Persian layout"
setxkbmap us; paste_case "Alt still held" hold-alt

# 3. Wayland: copy only.
out="$(XDG_SESSION_TYPE=wayland /cache/target/release/examples/paste_check "$text" 0 2>&1)"
check "Wayland: the text is only copied" "$(echo "$out" | grep -c 'Copied { paste_failed: false }')" "1"
exit "$failed"
STEPS

docker run --rm -v mirza-desktop-cache:/cache:ro "$image" bash -c "$steps"
