#!/usr/bin/env bash
# Use an isolated network namespace. The simulated server is only a sleep process.
set -euo pipefail
if [[ "${WAYPOINT_DISPOSABLE_VM:-}" != 1 || "$(ip -o link show | awk -F': ' '{print $2}')" != lo ]]; then
    echo "Run in a disposable namespace with loopback only." >&2
    exit 2
fi
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
umask 077
work=$(mktemp -d)
agent=
cleanup() {
    if [[ -n "$agent" ]]; then
        kill -- "-$agent" 2>/dev/null || true
        wait "$agent" || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT
if [[ $# == 2 ]]; then
    cp "$1" "$work/waypoint-tests"
    cp "$2" "$work/waypoint-ipmi"
elif [[ $# == 0 ]]; then
    cd "$root"
    cargo test --locked --bin waypoint --no-run --message-format=json-render-diagnostics >"$work/build.jsonl"
    python3 - "$work" <<'PY'
import json, pathlib, shutil, sys
work = pathlib.Path(sys.argv[1])
with (work / "build.jsonl").open() as lines:
    [test] = [m["executable"] for m in map(json.loads, lines)
              if m.get("executable") and m["profile"]["test"] and m["target"]["name"] == "waypoint"]
shutil.copy2(test, work / "waypoint-tests")
PY
    (cd tools/waypoint-ipmi && CGO_ENABLED=0 go build -mod=readonly -o "$work/waypoint-ipmi" .)
else
    echo "Usage: ipmi-check.sh [test-binary ipmi-component]" >&2
    exit 2
fi
ip link show lo | grep -q '<[^>]*UP' || ip link set lo up
cd "$work"
mkdir state
cat >lan.conf <<'CONF'
name "Waypoint"
set_working_mc 0x20
startlan 1
addr 127.0.0.1 1623
priv_limit admin
allowed_auths_user md5
allowed_auths_operator md5
allowed_auths_admin md5
guid 00112233445566778899aabbccddeeff
endlan
user 2 true "tech" "example-lab-only" operator 5
serial 15 127.0.0.1 9002 codec VM
startcmd "/bin/sleep 120"
startnow true
poweroff_wait 1
kill_wait 1
CONF
python3 "$root/scripts/ipmi-fixture.py" > bmc.emu
setsid ipmi_sim -n -c lan.conf -f bmc.emu -s "$work/state" >sim.log 2>&1 &
agent=$!
sleep 1
if ! kill -0 "$agent" 2>/dev/null; then
    cat sim.log >&2
    exit 1
fi
WAYPOINT_IPMI_TEST=loopback ./waypoint-tests --ignored --test-threads=1 read_simulated_ipmi_controller
