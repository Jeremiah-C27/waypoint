set -euo pipefail
trap 'echo "Desktop smoke failed on line $LINENO"' ERR
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME/waypoint" /tmp/shots
eval "$(head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets)"
cargo test --locked native_roundtrip -- --ignored
source network-smoke.sh
printf 'public_ip=false\ncheck_interval=30\n' >"$XDG_CONFIG_HOME/waypoint/settings.conf"
on="$XDG_RUNTIME_DIR/nm/00000000-0000-0000-0000-000000000001"
shot() {
    xdotool mousemove --window "$window" 5 5
    sleep 1
    import -window "$window" "/tmp/shots/$1.png"
}
key() {
    xdotool windowfocus --sync "$window" key --clearmodifiers "$@"
    sleep 0.6
}
palette() {
    key ctrl+k
    xdotool type --delay 40 "$1"
    sleep 0.8
    key Return
}
wait_for() {
    for _ in $(seq 60); do
        if eval "$1"; then return 0; fi
        sleep 0.25
    done
    echo "Timed out waiting for: $1"
    return 1
}
visible() {
    xdotool search --onlyvisible --name '^Waypoint$' >/dev/null 2>&1
}
python3 smoke-session.py "$XDG_RUNTIME_DIR" &
session=$!
wait_for 'test -f "$XDG_RUNTIME_DIR/ready"'
target/debug/waypoint --dev-vault &
pid=$!
trap 'kill "$pid" "$session" 2>/dev/null || true; wait "$pid" || true' EXIT
window=$(timeout 25 xdotool search --sync --onlyvisible --name '^Waypoint$' | head -1)
sleep 3
shot welcome
key Escape
grep -q '^onboarded=true' "$XDG_CONFIG_HOME/waypoint/settings.conf"
wait_for 'test -s "$XDG_RUNTIME_DIR/tray-items"'
key ctrl+w
wait_for '! visible'
kill -0 "$pid"
item=$(head -1 "$XDG_RUNTIME_DIR/tray-items")
dbus-send --session --type=method_call --dest="$item" /StatusNotifierItem org.kde.StatusNotifierItem.Activate int32:0 int32:0
wait_for visible
sleep 1
tray_click() {
    python3 - "$item" "$1" <<'PY'
import sys, dbus
bus = dbus.SessionBus()
menu = bus.get_object(sys.argv[1], "/MenuBar")
_, layout = menu.GetLayout(0, -1, [], dbus_interface="com.canonical.dbusmenu")
def find(node):
    ident, props, children = node
    if props.get("label") == sys.argv[2]:
        return ident
    for c in children:
        found = find(c)
        if found is not None:
            return found
ident = find(layout)
assert ident is not None, "tray item not found"
menu.Event(ident, "clicked", dbus.Int32(0, variant_level=1), dbus.UInt32(0), dbus_interface="com.canonical.dbusmenu")
PY
}
wait_for 'grep -q Amsterdam <(python3 -c "import dbus; print(dbus.SessionBus().get_object(\"$item\", \"/MenuBar\").GetLayout(0, -1, [], dbus_interface=\"com.canonical.dbusmenu\"))")'
tray_click Amsterdam
wait_for 'test -f "$on"'
tray_checked() {
    python3 - "$item" "$1" <<'PY'
import sys, dbus
menu = dbus.SessionBus().get_object(sys.argv[1], "/MenuBar")
_, layout = menu.GetLayout(0, -1, [], dbus_interface="com.canonical.dbusmenu")
def find(node):
    ident, props, children = node
    if props.get("label") == sys.argv[2]:
        return props.get("toggle-state") == 1
    return any(find(c) for c in children)
sys.exit(0 if find(layout) else 1)
PY
}
wait_for 'tray_checked Amsterdam'
tray_click Amsterdam
wait_for 'test ! -f "$on"'
sleep 1
sleep 6
shot home
key ctrl+k
xdotool type --delay 40 "amst"
sleep 0.8
shot palette
key Return
wait_for 'test -f "$on"'
sleep 1.5
shot connected
key ctrl+z
wait_for 'test ! -f "$on"'
key ctrl+2
key j
key space
wait_for 'test -f "$on"'
sleep 1.5
shot vpns
key Return
sleep 1.5
shot vpn
key space
wait_for 'test ! -f "$on"'
key Escape
london="$XDG_RUNTIME_DIR/nm/00000000-0000-0000-0000-000000000002"
palette "connect london"
wait_for 'test -f "$london"'
sleep 1
palette "switch to amst"
wait_for 'test -f "$on" && test ! -f "$london"'
sleep 1
shot switched
key ctrl+z
wait_for 'test ! -f "$on" && test -f "$london"'
sleep 1
key ctrl+shift+d
wait_for 'test ! -f "$london"'
key ctrl+4
sleep 1
shot diagnostics
key ctrl+5
sleep 1
shot settings
key question
sleep 1
shot shortcuts
key Escape
teams() {
    python3 - "$1" <<'PY'
import json, os, sys
path = os.path.join(os.environ["XDG_RUNTIME_DIR"], "nm", "teams.json")
teams = json.load(open(path)) if os.path.exists(path) else []
bonds = [t for t in teams if t["type"] == "bond"]
ports = [t for t in teams if t["type"] != "bond"]
checks = {
    "created": len(bonds) == 1 and bonds[0]["active"] and sorted(p["ifname"] for p in ports) == ["eth1", "eth2"]
        and all(p["active"] and p["master"] == bonds[0]["uuid"] for p in ports)
        and bonds[0]["options"].startswith("mode=balance-alb,"),
    "lacp": len(bonds) == 1 and bonds[0]["options"].startswith("mode=802.3ad,") and "lacp_rate=slow" in bonds[0]["options"],
    "gone": not teams,
}
sys.exit(0 if checks[sys.argv[1]] else 1)
PY
}
key ctrl+3
sleep 1.5
shot teaming-empty
key ctrl+n
sleep 1
key alt+2
key alt+3
sleep 0.5
shot team-new
key ctrl+Return
wait_for 'teams created'
sleep 2
shot teaming
key j
key e
sleep 1
key alt+Up
sleep 0.3
shot team-edit
key ctrl+Return
wait_for 'teams lacp'
sleep 2
key Delete
sleep 0.5
shot team-delete
key Return
wait_for 'teams gone'
sleep 1
touch "$XDG_RUNTIME_DIR/nm/fail"
key ctrl+2
key ctrl+r
sleep 3
shot stale
rm "$XDG_RUNTIME_DIR/nm/fail"
palette "connect amst"
wait_for 'test -f "$on"'
sleep 2
if grep -q "VPN disconnected" "$XDG_RUNTIME_DIR/notifications" 2>/dev/null; then
    echo "Unexpected drop alert for a requested change"
    exit 1
fi
rm "$on"
wait_for 'grep -q "VPN disconnected" "$XDG_RUNTIME_DIR/notifications"'
sleep 1
shot dropped
key ctrl+1
xdotool windowsize "$window" 760 540
sleep 1.5
shot compact
xdotool windowsize "$window" 1180 780
sleep 1
palette "vault sandbox"
sleep 1
key Return
sleep 3
key ctrl+n
key ctrl+n
key ctrl+f
xdotool type --delay 40 "Studio"
sleep 1
shot vault
python3 - <<'PY'
from pathlib import Path
import os, sqlite3
db, = Path(os.environ['XDG_DATA_HOME']).rglob('profiles.sqlite3')
with sqlite3.connect(db) as conn:
    assert conn.execute("SELECT count(*) FROM sites").fetchone() == (2,)
PY
key Escape
key Escape
sleep 0.5
shot vault-locked
key ctrl+1
kill -0 "$pid"
key ctrl+q
for _ in $(seq 40); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.25
done
if kill -0 "$pid" 2>/dev/null; then
    echo "Ctrl+Q did not quit"
    exit 1
fi
trap - EXIT
wait "$pid"
kill "$session" 2>/dev/null || true
echo "Desktop smoke passed"
