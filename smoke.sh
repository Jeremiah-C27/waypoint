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
    read -r x y < <(python3 - <<'PY'
from PIL import Image
im = Image.open("/tmp/waypoint-ui.png").convert("RGB")
pts = [(x,y) for y in range(0,im.height,2) for x in range(im.width-30)
       if all(all(abs(a-b)<8 for a,b in zip(im.getpixel((x+dx,y)),(104,232,194))) for dx in (0,10,20,30))]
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
import -window "$window" /tmp/waypoint-ui.png
python3 - <<'PY'
from pathlib import Path
import os,sqlite3
db, = Path(os.environ['XDG_DATA_HOME']).rglob('profiles.sqlite3')
with sqlite3.connect(db) as conn:
    assert conn.execute("SELECT count(*) FROM sites").fetchone()==(1,)
PY
kill -0 "$pid"
