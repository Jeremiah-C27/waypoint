set -euo pipefail
trap 'echo "Desktop smoke failed on line $LINENO"' ERR
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME/waypoint" /tmp/shots
eval "$(head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --unlock --components=secrets)"
cargo test --locked native_roundtrip -- --ignored
cargo test --locked --bin waypoint keyring_roundtrip -- --ignored --test-threads=1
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
# Welcome must not dispatch the first network action through the palette.
key ctrl+k
key Return
test ! -f "$on"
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
london="$XDG_RUNTIME_DIR/nm/00000000-0000-0000-0000-000000000002"
# Select Connect London. An external change puts Portland at the top of the
# palette and adds extra actions before Enter. Selection must follow the command.
portland="$XDG_RUNTIME_DIR/nm/00000000-0000-0000-0000-000000000003"
# The first entry is the recent Hide to tray action.
key ctrl+k
key Down
key Down
key Down
touch "$portland"
wait_for 'tray_checked Portland'
sleep 0.5
key Return
wait_for 'test -f "$london" || test -f "$on"'
test -f "$london" && test -f "$portland" && test ! -f "$on" || { echo "Palette selected the wrong profile"; exit 1; }
wait_for 'tray_checked London'
key ctrl+shift+d
wait_for 'test ! -f "$portland" && test ! -f "$london"'
sleep 1
key ctrl+k
xdotool type --delay 40 "amst"
sleep 0.8
shot palette
key Return
wait_for 'test -f "$on"'
sleep 1.5
shot connected
key ctrl+shift+z
key ctrl+alt+z
test -f "$on"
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
# A connected VPN sorts to the top. Space must still act on the same UUID.
key ctrl+1
key ctrl+2
key j
key j
key space
wait_for 'test -f "$london" && test ! -f "$on"'
sleep 1
key space
wait_for 'test ! -f "$london" && test ! -f "$on"'
key ctrl+6
shot accounts
personal="Personal · home.test · 1a2b"
office="Office · work.test · 3c4d"
wait_for 'tray_checked "$personal"'
key ctrl+w
wait_for '! visible'
tray_click "$office"
wait_for visible
shot confirm-account
key Escape
test ! -e "$XDG_RUNTIME_DIR/tail-account"
tray_click "$office"
sleep 1
key Return
wait_for 'tray_checked "$office"'
grep -qx 3c4d "$XDG_RUNTIME_DIR/tail-account"
palette "switch tailscale to personal"
sleep 1
key Return
wait_for 'tray_checked "$personal"'
grep -qx 1a2b "$XDG_RUNTIME_DIR/tail-account"
key ctrl+4
sleep 1
shot diagnostics
# Use a single loopback listener. Check the form, saved target and tray action.
python3 - "$XDG_RUNTIME_DIR" <<'PY' &
import socket, sys
from pathlib import Path
state = Path(sys.argv[1])
with socket.socket() as listener:
    listener.settimeout(55)
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    (state / "dest-port").write_text(str(listener.getsockname()[1]))
    for i in (1, 2):
        connection, _ = listener.accept()
        connection.close()
        (state / f"attempt-{i}").touch()
PY
listener=$!
wait_for 'test -s "$XDG_RUNTIME_DIR/dest-port"'
port=$(cat "$XDG_RUNTIME_DIR/dest-port")
key ctrl+8
xdotool type --delay 36 "127.0.0.1"
key Tab
key ctrl+a
xdotool type --delay 36 "$port"
key Return
wait_for 'test -e "$XDG_RUNTIME_DIR/attempt-1"'
sleep 1
key ctrl+s
targets="$XDG_CONFIG_HOME/waypoint/destinations.json"
check_targets() {
    python3 - "$targets" "$port" "$1" <<'PY'
import json, sys
try:
    with open(sys.argv[1]) as saved:
        targets = json.load(saved)
except (OSError, ValueError):
    sys.exit(1)
target = {"host": "127.0.0.1", "port": int(sys.argv[2]), "device": None, "profile": None}
sys.exit(targets != [target] * int(sys.argv[3]))
PY
}
wait_for 'check_targets 1'
shot destination
tray_click "127.0.0.1 · TCP $port"
wait_for 'test -e "$XDG_RUNTIME_DIR/attempt-2"'
wait "$listener"
sleep 1
# Saving twice keeps the destination. Only Remove saved deletes it.
key ctrl+s
check_targets 1
xdotool mousemove --window "$window" 490 333 click 1
wait_for 'check_targets 0'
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
key ctrl+0
sleep 1
shot teleport
key ctrl+7
sleep 1
shot cables
palette "snmpv3"
shot switch-monitor
if [[ "${WAYPOINT_SNMP_TEST:-}" = loopback ]]; then
    xdotool type --delay 35 '127.0.0.1'
    key Tab
    key ctrl+a
    xdotool type --delay 35 '1161'
    key Tab
    xdotool type --delay 35 'waypoint'
    key Tab
    printf %s 'test-only-auth-18' | xdotool type --file -
    key Tab
    printf %s 'test-only-priv-29' | xdotool type --file -
    key Tab
    xdotool type --delay 35 '1'
    # Verify the explicit keyring opt-in only succeeds after a real IF-MIB read.
    switch_login_saved() {
        python3 - <<'PY'
import dbus, sys
service = dbus.SessionBus().get_object("org.freedesktop.secrets", "/org/freedesktop/secrets")
unlocked, locked = service.SearchItems(
    dbus.Dictionary({"service":"com.astra.waypoint.snmp.v1"}, signature="ss"),
    dbus_interface="org.freedesktop.Secret.Service",
)
sys.exit(0 if len(unlocked) == 1 and not locked else 1)
PY
    }
    key Tab
    key Tab
    key space
    key shift+Tab
    key shift+Tab
    shot switch-login
    if switch_login_saved; then
        echo "Saved a login before reading the switch"
        exit 1
    fi
    key Tab
    key space
    sleep 2
    shot switch-picker
    key ctrl+Return
    wait_for switch_login_saved
    shot switch-online
    sleep 16
    shot switch-traffic
    key ctrl+r
    sleep 2
    shot switch-graph
    if grep -rqE 'test-only-(auth|priv)-' "$XDG_CONFIG_HOME/waypoint"; then
        echo "Found a switch passphrase in ordinary application settings"
        exit 1
    fi
fi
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
key ctrl+r
sleep 1
palette "connect amst"
wait_for 'test -f "$on"'
sleep 2
if grep -q "VPN disconnected" "$XDG_RUNTIME_DIR/notifications" 2>/dev/null; then
    echo "Unexpected drop alert for a requested change"
    exit 1
fi
rm "$on"
wait_for 'grep -q "VPN disconnected" "$XDG_RUNTIME_DIR/notifications" 2>/dev/null'
sleep 1
shot dropped
key ctrl+1
xdotool windowsize "$window" 760 540
sleep 1.5
shot compact
key question
shot compact-shortcuts
key Escape
xdotool windowsize "$window" 1180 780
sleep 1
# Secret Service may still be unlocking while the window is responsive.
# Wait for the initial schema commit and verify each keyboard action.
vault_count() {
    python3 - "$1" <<'PYSQL'
from pathlib import Path
import os, sqlite3, sys
files = list(Path(os.environ["XDG_DATA_HOME"]).rglob("profiles.sqlite3"))
if len(files) != 1:
    sys.exit(1)
try:
    with sqlite3.connect(files[0].as_uri() + "?mode=ro", uri=True, timeout=0.2) as db:
        count, = db.execute("SELECT count(*) FROM sites").fetchone()
except sqlite3.OperationalError:
    sys.exit(1)
sys.exit(0 if count == int(sys.argv[1]) else 1)
PYSQL
}
palette "vault sandbox"
sleep 1
key Return
wait_for 'vault_count 0'
shot vault-ready
key ctrl+n
wait_for 'vault_count 1'
key ctrl+n
wait_for 'vault_count 2'
key ctrl+f
xdotool type --delay 40 "Studio"
sleep 1
shot vault
vault_count 2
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
