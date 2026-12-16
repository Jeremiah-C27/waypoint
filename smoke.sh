set -euo pipefail
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"
eval "$(head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets)"
cargo test --locked native_roundtrip -- --ignored
target/debug/waypoint &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT
window=$(timeout 25 xdotool search --sync --onlyvisible --name '^Waypoint$' | head -1)
sleep 2
xdotool mousemove --window "$window" 450 240 click 1
sleep 1
xdotool mousemove --window "$window" 100 119 click 1
sleep 1
import -window "$window" /tmp/waypoint-ui.png
test -s "$XDG_DATA_HOME/waypoint/profiles.sqlite3"
kill -0 "$pid"
