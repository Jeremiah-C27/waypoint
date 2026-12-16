set -euo pipefail
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"
eval "$(head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets)"
cargo test --locked native_roundtrip -- --ignored
target/debug/waypoint &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT
window=$(timeout 25 xdotool search --sync --onlyvisible --name '^Waypoint$' | head -1)
sleep 2
click_primary() {
    import -window "$window" /tmp/waypoint-ui.png
    read -r x y < <(python3 - "${1:-0}" <<'PY'
from PIL import Image
import sys
im = Image.open("/tmp/waypoint-ui.png").convert("RGB")
pts = [(x,y) for y in range(0,im.height,2) for x in range(int(sys.argv[1]),im.width-30)
       if all(all(abs(a-b)<8 for a,b in zip(im.getpixel((x+dx,y)),(109,104,220))) for dx in (0,10,20,30))]
assert pts, 'No primary button found'
x,y = min(pts,key=lambda p:(p[1],p[0]))
print(x+15,y+12)
PY
)
    xdotool mousemove --window "$window" "$x" "$y" click 1
    sleep 1
}
click_primary
click_primary
xdotool windowfocus "$window" key ctrl+n
sleep 1
xdotool key Escape
sleep 1
click_primary
xdotool key ctrl+k
sleep 1
xdotool type "Studio"
sleep 1
click_primary 240
xdotool mousemove --window "$window" 10 10
sleep 1
import -window "$window" /tmp/waypoint-ui.png
python3 - <<'PY'
from pathlib import Path
import os,sqlite3
db, = Path(os.environ['XDG_DATA_HOME']).rglob('profiles.sqlite3')
with sqlite3.connect(db) as conn:
    assert conn.execute("SELECT count(*) FROM sites").fetchone()==(2,)
PY
kill -0 "$pid"
