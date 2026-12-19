#!/usr/bin/env bash
# Run only in the disposable verification VM or an offline test container.
set -euo pipefail
if [[ "${WAYPOINT_DISPOSABLE_VM:-}" != 1 ]]; then
    echo "This test requires a disposable VM or isolated container." >&2
    exit 2
fi
umask 077
work=$(mktemp -d)
agent=
unifi=
pro=
cleanup() {
    if [[ -n "$pro" ]]; then kill "$pro" 2>/dev/null || true; wait "$pro" || true; fi
    if [[ -n "$unifi" ]]; then kill "$unifi" 2>/dev/null || true; wait "$unifi" || true; fi
    if [[ -n "$agent" ]]; then kill "$agent" 2>/dev/null || true; wait "$agent" || true; fi
    rm -rf "$work"
}
trap cleanup EXIT
export SNMP_PERSISTENT_DIR="$work" MIBS=""
# Supply just one learned address and an unrelated static entry. The bridge
# port is deliberately different from the interface index.
cat >"$work/bridge.sh" <<'BRIDGE'
[[ "$1" = -g ]] || exit 0
case "$2" in
    .1.3.6.1.2.1.17.4.3.1.2.2.0.0.0.0.1) n=18 ;;
    .1.3.6.1.2.1.17.4.3.1.3.2.0.0.0.0.1) n=3 ;;
    .1.3.6.1.2.1.17.4.3.1.2.2.0.0.0.0.2) n=18 ;;
    .1.3.6.1.2.1.17.4.3.1.3.2.0.0.0.0.2) n=5 ;;
    .1.3.6.1.2.1.17.1.4.1.2.18) n=1 ;;
    *) exit 0 ;;
esac
printf '%s\ninteger\n%s\n' "$2" "$n"
BRIDGE
cat >"$work/agent.conf" <<CONF
pass .1.3.6.1.2.1.17 /bin/bash "$work/bridge.sh"
agentaddress udp:127.0.0.1:1161
createUser waypoint SHA-256 "test-only-auth-18" AES "test-only-priv-29"
rouser waypoint priv .1
createUser unifi SHA "unifi-fixture-92" AES "unifi-fixture-92"
rouser unifi priv .1
CONF
snmpd -f -Lo -C -c "$work/agent.conf" -p "$work/agent.pid" >"$work/agent.log" 2>&1 &
agent=$!
for _ in $(seq 100); do
    if ! kill -0 "$agent" 2>/dev/null; then
        echo "The temporary loopback SNMP agent could not start." >&2
        exit 1
    fi
    if [[ -s "$work/agent.pid" ]]; then break; fi
    sleep 0.1
done
test -s "$work/agent.pid"
# A second, loopback-only agent serves 48 copper, four uplink and two
# logical interfaces with independent SNMP and bridge identifiers.
fixture=$(cd "$(dirname "$0")" && pwd)/unifi-agent.py
test -r "$fixture"
cp "$fixture" "$work/ports.py"
mkdir "$work/unifi"
cat >"$work/unifi.conf" <<CONF
agentaddress udp:127.0.0.1:2161
createUser unifi SHA "unifi-fixture-92" AES "unifi-fixture-92"
rouser unifi priv .1
sysName Studio-48
sysLocation Lab 2
sysDescr UniFi-style 48 PoE test switch
pass_persist .1.2.840.10006.300.43 /usr/bin/python3 $work/ports.py
CONF
for tree in 2.2.1 31.1.1.1 17 10.7.2.1 105; do
    echo "pass_persist .1.3.6.1.2.1.$tree /usr/bin/python3 $work/ports.py" >>"$work/unifi.conf"
done
SNMP_PERSISTENT_DIR="$work/unifi" snmpd -f -Lo -C -I -ifTable,ifXTable,dot3StatsTable \
    -c "$work/unifi.conf" -p "$work/unifi.pid" >"$work/unifi.log" 2>&1 &
unifi=$!
for _ in $(seq 100); do
    if ! kill -0 "$unifi" 2>/dev/null; then
        echo "The synthetic switch could not start." >&2
        exit 1
    fi
    if [[ -s "$work/unifi.pid" ]]; then break; fi
    sleep 0.1
done
test -s "$work/unifi.pid"
mkdir "$work/pro"
sed -e 's/2161/3161/' -e 's/Studio-48/Pro-48-PoE/' -e 's/ports.py$/ports.py pro48/' \
    "$work/unifi.conf" >"$work/pro.conf"
for tree in 1.3.6.1.2.1.31.1.2.1.3 1.3.6.1.4.1.4413; do
    echo "pass_persist .$tree /usr/bin/python3 $work/ports.py pro48" >>"$work/pro.conf"
done
SNMP_PERSISTENT_DIR="$work/pro" snmpd -f -Lo -C -I -ifTable,ifXTable,ifStackTable,dot3StatsTable \
    -c "$work/pro.conf" -p "$work/pro.pid" >"$work/pro.log" 2>&1 &
pro=$!
for _ in $(seq 100); do
    kill -0 "$pro" 2>/dev/null || { echo "The Pro 48 test agent could not start." >&2; exit 1; }
    if [[ -s "$work/pro.pid" ]]; then break; fi
    sleep 0.1
done
test -s "$work/pro.pid"
export WAYPOINT_SNMP_TEST=loopback
test_name=real_snmpv3_
if [[ "${1:-}" = desktop ]]; then
    bash smoke.sh
elif [[ $# == 1 ]]; then
    "$1" --ignored --test-threads=1 "$test_name"
else
    cargo test --locked --bin waypoint "$test_name" -- --ignored --test-threads=1
fi
