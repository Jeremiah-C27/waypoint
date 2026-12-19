#!/usr/bin/env bash
# Disposable key for local testing only. Never use this snapshot as a production update channel.
set -euo pipefail
here=$(dirname "$(realpath "$0")")
[[ $# == 2 && -f $1/base-url && -z $(cat "$1/base-url") ]] || {
    echo "Usage: $0 LOCAL_BUILD FRESH_SITE (build without WAYPOINT_RELEASE_URL)" >&2
    exit 1
}
export GNUPGHOME
GNUPGHOME=$(mktemp -d)
trap 'gpgconf --kill gpg-agent || true; rm -rf "$GNUPGHOME"' EXIT
gpg --batch --passphrase '' --quick-generate-key 'Waypoint local test only' rsa3072 sign 30d
key=$(gpg --batch --with-colons --list-keys | awk -F: '$1=="fpr" {print $10; exit}')
python3 "$here/stage.py" "$1" "$2" "$key"
(cd "$2" && sha256sum --check SHA256SUMS)
