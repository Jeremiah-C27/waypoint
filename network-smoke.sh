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
    if a in ("-w", "--wait", "-e", "--escape"):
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
chmod +x "$XDG_RUNTIME_DIR/mock/nmcli"
export PATH="$XDG_RUNTIME_DIR/mock:$PATH"
