set -euo pipefail
if [ "${WAYPOINT_DISPOSABLE_VM:-}" != 1 ]; then
    echo "Refusing to reconfigure NetworkManager: set WAYPOINT_DISPOSABLE_VM=1 on a disposable VM." >&2
    exit 2
fi
if command -v nmcli >/dev/null 2>&1 || systemctl is-active --quiet NetworkManager 2>/dev/null; then
    echo "Refusing to run: NetworkManager is already installed on this host." >&2
    exit 2
fi
conf=/etc/NetworkManager/conf.d/90-waypoint-check.conf
rule=/etc/udev/rules.d/99-waypoint-check.rules
cleanup() {
    status=$?
    if [ "$status" != 0 ]; then
        journalctl -u NetworkManager --no-pager -n 150 || true
        nmcli -f GENERAL,BOND,CONNECTIONS device show wpbond0 || true
    fi
    for i in 1 2 3; do ip link del "wpp$i" 2>/dev/null || true; done
    ip link del wpbond0 2>/dev/null || true
    rm -f "$conf" "$rule"
    for f in /etc/netplan/90-NM-*.yaml; do
        [ -e "$f" ] && ! grep -qxF "$f" "$netplan_before" && rm -f "$f"
    done
    systemctl stop NetworkManager 2>/dev/null || true
}
netplan_before=$(mktemp)
ls /etc/netplan/90-NM-*.yaml >"$netplan_before" 2>/dev/null || true
trap cleanup EXIT
mkdir -p "$(dirname "$conf")" "$(dirname "$rule")"
existing=$(ip -o link show | awk -F': ' '{print $2}' | cut -d@ -f1 | sed 's/^/interface-name:/' | paste -sd';')
cat >"$conf" <<CONF
[main]
dns=none
rc-manager=unmanaged
no-auto-default=*

[keyfile]
unmanaged-devices=$existing;interface-name:wpq*
CONF
cat "$conf"
echo 'SUBSYSTEM=="net", ENV{INTERFACE}=="wpp*", ENV{NM_UNMANAGED}="0"' >"$rule"
udevadm control --reload || true
DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends network-manager
bonding=1
modprobe bonding || bonding=0
systemctl restart NetworkManager
nmcli --version
for i in 1 2 3; do
    ip link del "wpp$i" 2>/dev/null || true
    ip link add "wpp$i" type veth peer name "wpq$i"
    ip link set "wpq$i" up
done
udevadm settle || true
for i in 1 2 3; do
    for _ in $(seq 40); do
        nmcli -t -f DEVICE device status | grep -qx "wpp$i" && break
        sleep 0.5
    done
    nmcli device set "wpp$i" managed yes
done
sleep 2
nmcli -t -f DEVICE,TYPE,STATE,CONNECTION device status
export WAYPOINT_NM_TEAM_DEVICES=wpp1,wpp2,wpp3
run() { cargo test --locked --bin waypoint "$1" -- --ignored --exact --nocapture; }
run network::teaming::tests::real_networkmanager_profile_lifecycle
if [ "$bonding" = 1 ]; then
    run network::teaming::tests::real_networkmanager_bond_lifecycle
else
    echo "Kernel bonding is unavailable on $(uname -r); checking create rollback instead."
    echo "SKIPPED: real_networkmanager_bond_lifecycle (needs kernel bonding)"
    run network::teaming::tests::real_networkmanager_create_rolls_back
fi
leftover=$(nmcli -t -f NAME connection show | grep -c "^Waypoint" || true)
if [ "$leftover" != 0 ]; then
    echo "Teaming profiles were left behind" >&2
    nmcli connection show
    exit 1
fi
echo "Real NetworkManager teaming check passed"
