#!/usr/bin/env bash
# Tries offline dictation from end to end on a virtual X11 desktop inside Docker, with
# no screen, no microphone and no sign-in:
#   1. the app's own downloader fetches a model from getmirza.ir (about 43 MB);
#   2. a recording is played into a virtual microphone while the app listens;
#   3. the text must land in a focused text field, typed there by the app.
# Run scripts/linux-build.sh first.
#
# Usage: scripts/x11-offline-check.sh [model-id] [file.wav] [words the text must hold]
#   Defaults: the light Persian level, the synthetic recording of the tests, «سلام».
#   The WAV can be any format `paplay` reads.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
image="mirza-desktop-linux-build"
model="${1:-shenava-stream-32m}"
wav="$(realpath "${2:-$root/crates/engine/tests/audio/espeak-fa.wav}")"
expected="${3:-سلام}"
shots="$root/dist-linux/offline-check"
mkdir -p "$shots"

docker run --rm --user "$(id -u):$(id -g)" \
  -e HOME=/cache/home -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target \
  -v mirza-desktop-cache:/cache -v "$root":/work -w /work "$image" \
  cargo build --release -p mirza-desktop-engine --example fetch_model

read -r -d '' steps <<'STEPS' || true
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends xvfb xdotool dbus-x11 xauth xclip zenity openbox \
  pulseaudio pulseaudio-utils libasound2-plugins imagemagick fonts-noto-core >/dev/null 2>&1
export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run XDG_SESSION_TYPE=x11 DISPLAY=:99 LANG=C.UTF-8
mkdir -p "$HOME" "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 1
eval "$(dbus-launch --sh-syntax)"
openbox >/dev/null 2>&1 &
failed=0
check() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: expected [$3], got [$2]"; failed=1; fi; }

# A virtual microphone: what is played into the sink "virt" is heard by the default source.
pulseaudio --start --exit-idle-time=-1 >/dev/null 2>&1
sleep 1
pactl load-module module-null-sink sink_name=virt >/dev/null
pactl set-default-sink virt
pactl set-default-source virt.monitor
printf 'pcm.!default { type pulse }\nctl.!default { type pulse }\n' > "$HOME/.asoundrc"

# The model, with the app's downloader, into the app's own folder; and «آفلاین» chosen.
data="$HOME/.local/share/app.getmirza.desktop"
config="$HOME/.config/app.getmirza.desktop"
mkdir -p "$data/models" "$config"
/cache/target/release/examples/fetch_model "$MODEL" "$data/models" | tail -1
language="$(case "$MODEL" in en-*) echo en;; *) echo fa;; esac)"
printf '{"prefer_offline":true,"language":"%s","models":{"%s":"%s"}}' "$language" "$language" "$MODEL" > "$config/offline.json"

/cache/target/release/mirza-desktop >/dev/null 2>&1 &
app=$!
sleep 6
kill -0 "$app" 2>/dev/null; check "the app is running" "$?" "0"
import -window root /shots/1-window.png 2>/dev/null

# A text field in front; dictate into it. Not signed in.
printf 'old-clip' | xclip -selection clipboard
zenity --entry --text t >/tmp/field.out 2>/dev/null &
sleep 2
window="$(xdotool search --sync --onlyvisible --class zenity | tail -1)"
xdotool windowactivate --sync "$window" 2>/dev/null; xdotool windowfocus "$window"; sleep 0.5
xdotool key ctrl+alt+space
sleep 3
paplay --device=virt /recording.wav
sleep 2
import -window root /shots/2-listening.png 2>/dev/null
xdotool key ctrl+alt+space
sleep 5
import -window root /shots/3-typed.png 2>/dev/null
xdotool key Return; sleep 1

log="$(find "$HOME" -name events.jsonl)"
typed="$(cat /tmp/field.out)"
echo "typed: $typed"
case "$typed" in *"$EXPECTED"*) hit=1;; *) hit=0;; esac
check "the text field holds the dictated words" "$hit" "1"
check "the dictation ran on this machine" "$(grep '"event":"dictation_engine"' "$log" | grep -c '"engine":"offline"')" "1"
check "the model was loaded" "$(grep -c '"event":"offline_engine_loaded"' "$log")" "1"
check "the dictation finished" "$(grep '"event":"dictation_end"' "$log" | grep -c '"end":"finished"')" "1"
check "the text was pasted" "$(grep '"event":"dictation_inserted"' "$log" | grep -c '"how":"paste"')" "1"
check "the log does not hold the text" "$(grep -c -F "$typed" "$log")" "0"
check "the old clipboard is back" "$(xclip -selection clipboard -o)" "old-clip"
grep -E '"event":"(offline_|dictation_)' "$log" | sed 's/"session_id":"[^"]*",\?//'
kill "$app" 2>/dev/null
exit "$failed"
STEPS

docker run --rm -e MODEL="$model" -e EXPECTED="$expected" \
  -v mirza-desktop-cache:/cache:ro -v "$wav":/recording.wav:ro -v "$shots":/shots \
  "$image" bash -c "$steps"
echo "screenshots: $shots"
