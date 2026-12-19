#!/bin/bash
set -euo pipefail
if [[ "${WAYPOINT_DISPOSABLE_VM:-}" != 1 || "$(ip -o link show | awk -F': ' '{print $2}')" != lo ]]; then
    echo "Run only in a disposable network namespace with loopback." >&2
    exit 2
fi
root=$(pwd)
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
trap 'rm -rf "$XDG_RUNTIME_DIR"' EXIT
if [[ $# == 1 ]]; then
    binary=$(realpath "$1")
else
    cargo test --locked --bin waypoint --no-run --message-format=json-render-diagnostics >"$XDG_RUNTIME_DIR/tests.jsonl"
    binary=$(python3 - "$XDG_RUNTIME_DIR/tests.jsonl" <<'PY'
import json,sys
tests=[m['executable'] for m in map(json.loads,open(sys.argv[1])) if m.get('executable') and m['profile']['test'] and m['target']['name']=='waypoint']
assert len(tests)==1
print(tests[0])
PY
    )
fi
ip link show lo |grep -q '<[^>]*UP' || ip link set lo up
export WAYPOINT_MOCK_COMMANDS=isolated
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config"
export REAL_IP
REAL_IP=$(command -v ip)
source "$root/network-smoke.sh"
cd "$XDG_RUNTIME_DIR/mock"
mv tailscale real-client
cat >tailscale <<'SCRIPT'
#!/bin/bash
set -eu
if [[ "$*" = "switch 3c4d" && -e hold-tail ]]; then
    touch at-tail
    while [[ ! -e release-tail ]]; do sleep 0.02; done
fi
exec "$XDG_RUNTIME_DIR/mock/real-client" "$@"
SCRIPT
mv nmcli real-double
cat >nmcli <<'SCRIPT'
#!/bin/bash
set -eu
case "$*" in
  *"connection down uuid 00000000-0000-0000-0000-000000000002")
    if [[ -f fail-down-b ]]; then echo "injected failure on B" >&2; exit 1; fi ;;
  *"connection down uuid 00000000-0000-0000-0000-000000000001")
    if [[ -f hold-down-a ]]; then touch at-down-a; while [[ ! -e release-down-a ]]; do sleep 0.02; done; fi ;;
  *"UUID,TYPE,AUTOCONNECT,ACTIVE,DEVICE,NAME"*)
    if [[ -f hold-profiles ]]; then touch at-profiles; while [[ ! -e release-profiles ]]; do sleep 0.02; done; fi ;;
  *"connection modify"*)
    if [[ -f hold-auto ]]; then touch at-auto; while [[ ! -e release-auto ]]; do sleep 0.02; done; fi ;;
  *"connection up"*|*"connection delete"*)
    if [[ -f fail-cleanup ]]; then echo "injected lifecycle failure" >&2; exit 1; fi ;;
esac
exec "$XDG_RUNTIME_DIR/mock/real-double" "$@"
SCRIPT
cat >ip <<'SCRIPT'
#!/bin/bash
case "$*" in
 "-4 route get 127.0.0.1 "*) exec "$REAL_IP" "$@" ;;
 "route get 1.1.1.1") dev=old0; if [[ -f use-new-route ]]; then dev=new0; fi; echo "1.1.1.1 dev $dev src 192.0.2.2" ;;
 *) exit 1;;
esac
SCRIPT
cat >getent <<'SCRIPT'
#!/bin/bash
if [[ "$*" = "ahosts router.office.test" ]]; then touch private-query; fi
if [[ "$*" = "ahosts localhost" ]]; then echo "127.0.0.1 STREAM localhost"; exit 0; fi
if [[ -f hold-dns ]]; then
    if [[ -f at-dns ]]; then touch second-check; fi
    touch at-dns
    while [[ ! -e release-dns ]]; do sleep 0.02; done
fi
echo "192.0.2.1 STREAM example.com"
SCRIPT
cat >curl <<'SCRIPT'
#!/bin/bash
if [[ "$*" = *api.ipify.org* ]]; then
    if [[ -f hold-public ]]; then touch at-public; while [[ ! -e release-public ]]; do sleep 0.02; done; fi
    echo 192.0.2.55
    exit 0
fi
if [[ -f hold-download ]]; then
    case "$*" in
        *"speed_download"*)
            touch at-download
            while [[ ! -e release-download ]]; do sleep 0.02; done
            echo "200 10000 50000000";;
        *"speed_upload"*) touch at-upload; cat >/dev/null; echo "200 5000 20000000";;
        *) echo "200 0.030 0.010";;
    esac
    exit 0
fi
exec /usr/bin/curl "${@:1:$#-1}" http://127.0.0.1:18991/
SCRIPT
chmod +x curl ip nmcli getent tailscale
python3 -u - <<'PY' &
from http.server import HTTPServer, BaseHTTPRequestHandler
class Service(BaseHTTPRequestHandler):
    def do_GET(self):
        self.rfile.read(int(self.headers.get('Content-Length',0)))
        self.send_error(503)
    do_POST = do_GET
HTTPServer(("127.0.0.1",18991), Service).serve_forever()
PY
server=$!
trap 'kill "$server" 2>/dev/null || true; rm -rf "$XDG_RUNTIME_DIR"' EXIT
sleep 0.2
kill -0 "$server"
cd "$XDG_RUNTIME_DIR/nm"
failures=0
"$binary" --list | awk '/^monitor::tests::.*: test$/ {sub(/:$/, "", $1); print $1}' > "$XDG_RUNTIME_DIR/names"
test -s "$XDG_RUNTIME_DIR/names"
while read -r test; do
    rm -f "$XDG_RUNTIME_DIR/tail-account"
    find "$XDG_RUNTIME_DIR/nm" -maxdepth 1 -type f -delete
    "$binary" --ignored --exact "$test" --nocapture || failures=$((failures+1))
done < "$XDG_RUNTIME_DIR/names"
echo "Monitor and command failures: $failures"
exit "$failures"
