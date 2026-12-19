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
check_vlan() (
        # The guest is isolated. Only a tagged interface on the far end can echo the datagram.
        peer=waypoint-vlan-peer
        parent=$1
        test_case=$2
        shift 2
        members=("$@")
        ip netns add "$peer"
        server=
        vlan_cleanup() {
            if [[ -n "$server" ]]; then
                kill "$server" 2>/dev/null || true
                wait "$server" || true
            fi
            ip -n "$peer" link del "$parent.300" 2>/dev/null || true
            if [[ "$parent" == wplag ]]; then ip -n "$peer" link del wplag || true; fi
            for member in "${members[@]}"; do
                ip -n "$peer" link set "$member" netns 1 || true
                ip link set "$member" up
            done
            ip netns del "$peer"
        }
        trap vlan_cleanup EXIT
        if [[ "$parent" == wplag ]]; then
            ip -n "$peer" link add wplag address 02:00:00:00:30:01 type bond mode 802.3ad miimon 100 lacp_rate fast
        fi
        for member in "${members[@]}"; do
            ip link set "$member" netns "$peer"
            if [[ "$parent" == wplag ]]; then
                ip -n "$peer" link set "$member" down
                ip -n "$peer" link set "$member" master wplag
            fi
            ip -n "$peer" link set "$member" up
        done
        ip -n "$peer" link set "$parent" up
        ip -n "$peer" link add link "$parent" name "$parent.300" type vlan id 300
        ip -n "$peer" addr add 192.0.2.2/30 dev "$parent.300"
        ip -n "$peer" link set "$parent.300" up
        ip netns exec "$peer" python3 -c '
import socket
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.bind(("192.0.2.2", 34000))
    packet, address = sock.recvfrom(64)
    sock.sendto(packet, address)
' &
        server=$!
        export WAYPOINT_VLAN_PEER="$parent.300"
        run "network::teaming::tests::$test_case"
        wait "$server"
        server=
)
if modprobe 8021q; then
    check_vlan wpq3 real_networkmanager_vlan_lifecycle wpq3
    if [[ "$bonding" == 1 ]]; then
        check_vlan wplag real_networkmanager_lacp_vlan wpq1 wpq2
    fi
else
    echo "SKIPPED: real_networkmanager_vlan_lifecycle (needs kernel 802.1Q)"
fi
run network::teaming::tests::real_networkmanager_profile_lifecycle
if [ "$bonding" = 1 ]; then
    run network::teaming::tests::real_networkmanager_bond_lifecycle
    run network::teaming::tests::real_networkmanager_no_carrier
else
    echo "Kernel bonding is unavailable on $(uname -r); checking create rollback instead."
    echo "SKIPPED: real_networkmanager_bond_lifecycle (needs kernel bonding)"
    run network::teaming::tests::real_networkmanager_create_rolls_back
fi
# Two isolated interfaces with no peers, plus a profile whose interface name
# is already held by a dummy device. NetworkManager must reject that switch.
if modprobe wireguard && modprobe dummy; then
    (
        umask 077
        fixture=$(mktemp -d)
        ip link add wpwg2 type dummy
        vpn_cleanup() {
            for n in 0 1 2; do
                nmcli connection delete "Waypoint lab $n" >/dev/null 2>&1 || true
            done
            ip link del wpwg2 2>/dev/null || true
            rm -rf "$fixture"
        }
        trap vpn_cleanup EXIT
        for n in 0 1 2; do
            nic=wpwg$n
            {
                echo "[Interface]"
                printf 'PrivateKey = '
                head -c 32 /dev/urandom | base64
                echo "Address = 192.0.2.$((n+1))/32"
            } >"$fixture/$nic.conf"
            nmcli connection import type wireguard file "$fixture/$nic.conf"
            rm "$fixture/$nic.conf"
            nmcli connection modify "$nic" connection.id "Waypoint lab $n" \
                connection.autoconnect no ipv4.never-default yes ipv6.method disabled
            if [[ $n != 2 ]]; then nmcli -w 10 connection up "Waypoint lab $n"; fi
        done
        run network::vpn::tests::real_networkmanager_switch_and_recovery
    )
else
    echo "SKIPPED: real_networkmanager_switch_and_recovery (needs kernel wireguard and dummy)"
fi
# This sender runs only on the far end of a pair created above. A stopped
# lldpd installation is optional so the normal check VM needs no LLDP daemon.
if command -v lldpd >/dev/null && ! systemctl is-active --quiet lldpd; then
    (
        sender=
        cable_cleanup() {
            if [[ -n "$sender" ]]; then
                kill "$sender" 2>/dev/null || true
                wait "$sender" || true
            fi
            nmcli connection delete "Waypoint cable fixture" >/dev/null || true
        }
        trap cable_cleanup EXIT
        nmcli connection add type ethernet ifname wpp1 con-name "Waypoint cable fixture" \
            connection.autoconnect no connection.lldp enable ipv4.method disabled ipv6.method disabled
        nmcli connection up "Waypoint cable fixture"
        lldpd -d -I wpq1 -S "Waypoint lab switch" -k &
        sender=$!
        for _ in $(seq 20); do
            kill -0 "$sender"
            nmcli -m tabular -t -f DEVICE device lldp list | grep -qx wpp1 && break
            sleep 1
        done
        run network::lldp::tests::real_networkmanager_cable
    )
else
    echo "SKIPPED: real_networkmanager_cable (requires lldpd installed and stopped on the disposable VM)"
fi
leftover=$(nmcli -t -f NAME connection show | grep -c "^Waypoint" || true)
if [ "$leftover" != 0 ]; then
    echo "Teaming profiles were left behind" >&2
    nmcli connection show
    exit 1
fi
echo "Real NetworkManager teaming check passed"
