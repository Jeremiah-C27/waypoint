set -euo pipefail
mkdir -p "$XDG_RUNTIME_DIR/mock"
cat >"$XDG_RUNTIME_DIR/mock/nmcli" <<'MOCK'
#!/bin/bash
set -eu
state="$XDG_RUNTIME_DIR/active"
id=00000000-0000-0000-0000-000000000001
case "$*" in
  *"connection show --active") if test -e "$state"; then echo "$id"; fi ;;
  *"connection show") printf '%s\n' "$id:wireguard:Amsterdam" "00000000-0000-0000-0000-000000000002:vpn:London" "00000000-0000-0000-0000-000000000003:wireguard:Portland" ;;
  *"connection up uuid $id") touch "$state" ;;
  *"connection down uuid $id") rm "$state" ;;
  *) exit 1 ;;
esac
MOCK
chmod +x "$XDG_RUNTIME_DIR/mock/nmcli"
export PATH="$XDG_RUNTIME_DIR/mock:$PATH"
