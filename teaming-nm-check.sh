set -euo pipefail
mkdir -p /etc/NetworkManager/conf.d /etc/udev/rules.d
cat >/etc/NetworkManager/conf.d/90-waypoint-check.conf <<'CONF'
[main]
dns=none
rc-manager=unmanaged
no-auto-default=*

[keyfile]
unmanaged-devices=*,except:interface-name:wpp*,except:interface-name:wpbond*
CONF
echo 'SUBSYSTEM=="net", ENV{INTERFACE}=="wpp*", ENV{NM_UNMANAGED}="0"' >/etc/udev/rules.d/99-waypoint-check.rules
udevadm control --reload || true
DEBIAN_FRONTEND=noninteractive apt-get install -qy --no-install-recommends network-manager
modprobe bonding || true
systemctl restart NetworkManager
nmcli --version
for i in 1 2 3; do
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
WAYPOINT_NM_TEAM_DEVICES=wpp1,wpp2,wpp3 cargo test --locked --bin waypoint real_networkmanager -- --ignored --nocapture
nmcli -t -f UUID,TYPE,ACTIVE,DEVICE,NAME connection show
echo "Real NetworkManager teaming check passed"
