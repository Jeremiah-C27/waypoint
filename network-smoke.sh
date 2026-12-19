set -euo pipefail
mkdir -p "$XDG_RUNTIME_DIR/mock" "$XDG_RUNTIME_DIR/nm"
cat >"$XDG_RUNTIME_DIR/mock/nmcli" <<'MOCK'
#!/usr/bin/env python3
import os, sys
state = os.path.join(os.environ["XDG_RUNTIME_DIR"], "nm")
profiles = [
    ("00000000-0000-0000-0000-000000000001", "wireguard", "Amsterdam"),
    ("00000000-0000-0000-0000-000000000002", "vpn", "London"),
    ("00000000-0000-0000-0000-000000000003", "wireguard", "Portland"),
]
args = sys.argv[1:]
fields = None
i = 0
rest = []
while i < len(args):
    a = args[i]
    if a in ("-w", "--wait", "-e", "--escape","-m","--mode"):
        i += 2
        continue
    if a in ("-f", "--fields", "-g", "--get-values"):
        fields = args[i + 1].split(",")
        i += 2
        continue
    if a.startswith("-"):
        i += 1
        continue
    rest.append(a)
    i += 1
def active(u):
    return os.path.exists(os.path.join(state, u))
def auto(u):
    return not os.path.exists(os.path.join(state, u + ".noauto"))
def value(p, f):
    u, t, n = p
    return {
        "UUID": u, "TYPE": t, "NAME": n, "AUTOCONNECT": "yes" if auto(u) else "no",
        "DEVICE": ("wg-" + n.lower()[:6]) if active(u) else "", "ACTIVE": "yes" if active(u) else "no",
        "STATE": "activated" if active(u) else "",
    }.get(f, "")
if os.path.exists(os.path.join(state, "fail")):
    sys.stderr.write("Error: NetworkManager is not running.\n")
    sys.exit(8)
import json, uuid as uuidlib
teams_path = os.path.join(state, "teams.json")
try:
    teams = json.load(open(teams_path))
except FileNotFoundError:
    teams = []
def save():
    # The dashboard polls while the editor saves a team. Publish a complete snapshot.
    pending = f"{teams_path}.{os.getpid()}"
    with open(pending, "w") as output:
        json.dump(teams, output)
    os.replace(pending, teams_path)
def team(u):
    return next((c for c in teams if c["uuid"] == u), None)
def bond_of(c):
    return next((b for b in teams if b["type"] == "bond" and c.get("master") in (b["uuid"], b["ifname"], b["name"])), None)
def team_value(c, f):
    return {
        "UUID": c["uuid"], "TYPE": c["type"], "NAME": c["name"], "AUTOCONNECT": "yes",
        "DEVICE": c["ifname"] if c["active"] else "", "ACTIVE": "yes" if c["active"] else "no",
    }.get(f, "")
def pairs(items):
    return dict(zip(items[0::2], items[1::2]))
nics = ["eth0", "eth1", "eth2", "eth3"]
if rest == ["device","lldp","list"]:
    print(r"eth0:00\:11\:22\:33\:44\:55:Gi1/0/12:Office 12:access-01")
    print(r"eth1:00\:11\:22\:33\:44\:55:Gi1/0/13:Desk\: west:access-01")
    print(r"eth2:00\:11\:22\:33\:44\:66:Gi1/0/14:Desk\: east:access-02")
    sys.exit(0)
if rest[:2] in (["device", "status"], ["dev", "status"]):
    for d in nics:
        port = next((c for c in teams if c["type"] != "bond" and c["ifname"] == d and c["active"]), None)
        if port:
            row = (d, "ethernet", "connected", port["name"])
        elif d == "eth0":
            row = (d, "ethernet", "connected", "Wired connection 1")
        else:
            row = (d, "ethernet", "disconnected", "")
        print(":".join(x.replace(":", "\\:") for x in row))
    for b in teams:
        if b["type"] == "bond" and b["active"]:
            print(":".join((b["ifname"], "bond", "connected", b["name"])))
    sys.exit(0)
if rest[:2] in (["device", "connect"], ["dev", "connect"]):
    sys.exit(0)
if rest[:1] in (["connection"], ["con"], ["c"]):
    sub = rest[1:]
    target = sub[2] if len(sub) > 2 and sub[1] == "uuid" else None
    c = team(target) if target else None
    if sub[:1] == ["show"] and c:
        lines = ["connection.id:" + c["name"], "connection.uuid:" + c["uuid"], "connection.type:" + c["type"],
                 "connection.interface-name:" + c["ifname"], "connection.master:" + c.get("master", ""),
                 "connection.slave-type:" + ("bond" if c.get("master") else "")]
        if c["type"] == "bond":
            lines += ["bond.options:" + c["options"]] + ["%s:%s" % (k, c.get(k, "")) for k in ("ipv4.method", "ipv4.addresses", "ipv4.gateway", "ipv4.dns")]
        print("\n".join(lines))
        sys.exit(0)
    if sub[:1] == ["show"] and not target and "--active" not in sub:
        for c in teams:
            print(":".join(team_value(c, f) for f in (fields or ["NAME", "UUID", "TYPE", "DEVICE"])))
    if sub[:1] == ["add"]:
        kv = pairs(sub[1:])
        kind = "bond" if kv.get("type") == "bond" else "802-3-ethernet"
        if kind == "bond" and any(t["ifname"] == kv["ifname"] for t in teams if t["type"] == "bond"):
            sys.stderr.write("Error: interface already in use.\n")
            sys.exit(4)
        c = {"uuid": str(uuidlib.uuid4()), "type": kind, "name": kv["con-name"], "ifname": kv["ifname"],
             "active": False, "options": kv.get("bond.options", ""), "master": kv.get("master", "")}
        for k in ("ipv4.method", "ipv4.addresses", "ipv4.gateway", "ipv4.dns"):
            if k in kv:
                c[k] = kv[k]
        teams.append(c)
        save()
        print("Connection '%s' (%s) successfully added." % (c["name"], c["uuid"]))
        sys.exit(0)
    if sub[:1] == ["up"] and team(sub[-1]):
        c = team(sub[-1])
        c["active"] = True
        if c["type"] != "bond" and bond_of(c):
            bond_of(c)["active"] = True
        save()
        print("Connection successfully activated")
        sys.exit(0)
    if sub[:1] in (["modify"], ["mod"]) and c:
        kv = pairs(sub[3:])
        if "bond.options" in kv:
            c["options"] = kv["bond.options"]
        for k in ("ipv4.method", "ipv4.addresses", "ipv4.gateway", "ipv4.dns"):
            if k in kv:
                c[k] = kv[k]
        save()
        sys.exit(0)
    if sub[:1] in (["delete"], ["del"]):
        if not c:
            sys.stderr.write("Error: unknown connection.\n")
            sys.exit(10)
        teams.remove(c)
        save()
        print("Connection '%s' (%s) successfully deleted." % (c["name"], c["uuid"]))
        sys.exit(0)
if rest[:1] in (["connection"], ["con"], ["c"]):
    sub = rest[1:]
    if sub[:1] == ["show"]:
        target = [s for s in sub[1:] if s not in ("uuid", "id", "--active", "--show-secrets")]
        if target:
            p = next((p for p in profiles if p[0] == target[0]), None)
            if p is None:
                sys.stderr.write("Error: no such connection profile.\n")
                sys.exit(10)
            if not active(p[0]):
                print("connection.uuid:" + p[0])
                print("connection.autoconnect:" + ("yes" if auto(p[0]) else "no"))
                print("ipv4.never-default:no")
                sys.exit(0)
            dev = value(p, "DEVICE")
            for line in [
                "connection.id:" + p[2], "connection.uuid:" + p[0],
                "connection.autoconnect:" + ("yes" if auto(p[0]) else "no"),
                "ipv4.never-default:no", "GENERAL.STATE:activated", "GENERAL.DEVICES:" + dev,
                "IP4.ADDRESS[1]:10.64.0.2/32", "IP4.GATEWAY:", "IP4.DNS[1]:10.64.0.1",
                "IP6.ADDRESS[1]:fd00::2/128",
            ]:
                print(line)
            sys.exit(0)
        rows = [p for p in profiles if "--active" not in sub or active(p[0])]
        for p in rows:
            print(":".join(value(p, f) for f in (fields or ["NAME", "UUID", "TYPE", "DEVICE"])))
        sys.exit(0)
    if sub[:1] in (["up"], ["down"]):
        u = sub[-1]
        if not any(p[0] == u for p in profiles):
            sys.stderr.write("Error: unknown connection '%s'.\n" % u)
            sys.exit(10)
        path = os.path.join(state, u)
        if sub[0] == "up":
            open(path, "w").close()
            print("Connection successfully activated")
        else:
            if not os.path.exists(path):
                sys.stderr.write("Error: '%s' is not an active connection.\n" % u)
                sys.exit(10)
            os.remove(path)
            print("Connection successfully deactivated")
        sys.exit(0)
    if sub[:1] in (["modify"], ["mod"]):
        u = sub[2] if len(sub) > 2 and sub[1] == "uuid" else sub[1]
        if "connection.autoconnect" in sub:
            on = sub[sub.index("connection.autoconnect") + 1] in ("yes", "true", "on")
            path = os.path.join(state, u + ".noauto")
            if on and os.path.exists(path):
                os.remove(path)
            if not on:
                open(path, "w").close()
        sys.exit(0)
    if sub[:1] == ["import"]:
        sys.stderr.write("Error: import is not supported by the test double.\n")
        sys.exit(2)
if rest[:2] == ["device", "wifi"] or rest[:2] == ["dev", "wifi"]:
    sys.exit(0)
if rest[:1] in (["general"], ["g"]):
    print("running")
    sys.exit(0)
sys.stderr.write("Error: unsupported test double arguments: %s\n" % " ".join(args))
sys.exit(2)
MOCK
cat >"$XDG_RUNTIME_DIR/mock/tailscale" <<'MOCK'
#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
state = Path(os.environ["XDG_RUNTIME_DIR"]) / "tail-account"
active = state.read_text() if state.exists() else "1a2b"
args = sys.argv[1:]
if args == ["switch", "--list", "--json"]:
    print(json.dumps([
        dict(id=key, nickname=name, account="me@example.test", tailnet=tail, selected=key == active)
        for key, name, tail in [("1a2b", "Personal", "home.test"), ("3c4d", "Office", "work.test")]
    ]))
elif args == ["status", "--json", "--peers=false"]:
    print(json.dumps(dict(BackendState="Running", TailscaleIPs=["100.64.1.2"])))
elif args in (["switch", "1a2b"], ["switch", "3c4d"]):
    pending = state.with_suffix(f".{os.getpid()}")
    pending.write_text(args[1])
    pending.replace(state)
else:
    sys.exit(2)
MOCK
chmod +x "$XDG_RUNTIME_DIR/mock/nmcli" "$XDG_RUNTIME_DIR/mock/tailscale"
export PATH="$XDG_RUNTIME_DIR/mock:$PATH"
