#!/usr/bin/env bash
# Build on the Linux VM. No signing key or upload credentials required here.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
source_dir=$(realpath "${1:-$root}")
out=$(realpath -m "${2:?usage: build.sh SOURCE OUTPUT [--windows]}")
cd "$source_dir"
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["package"]["version"])')
notes="$root/distribution/notes/$version.txt"
[[ -s $notes && ! -e $out ]] || { echo "Need $notes and a fresh output directory" >&2; exit 1; }
if [[ -n ${WAYPOINT_RELEASE_URL:-} ]]; then
    if [[ ! ${WAYPOINT_RELEASE_URL} =~ ^https://[A-Za-z0-9.-]+(:[0-9]+)?(/[A-Za-z0-9._~-]+)*$ ]]; then
        echo "WAYPOINT_RELEASE_URL must be an HTTPS origin and optional path without a trailing slash" >&2
        exit 1
    fi
    if [[ ! ${WAYPOINT_RELEASE_FINGERPRINT:-} =~ ^[A-Fa-f0-9]{40}$ ]]; then
        echo "Set WAYPOINT_RELEASE_FINGERPRINT to the primary OpenPGP fingerprint" >&2
        exit 1
    fi
fi
mkdir -p "$out"
printf '%s\n' "${WAYPOINT_RELEASE_FINGERPRINT:-}" > "$out/fingerprint"
cp "$notes" "$out/notes.txt"
printf '%s\n' "$version" > "$out/version"
printf '%s\n' "${WAYPOINT_RELEASE_URL:-}" > "$out/base-url"
cargo test --locked --no-default-features --bin waypoint
cargo tree --locked --no-default-features -e normal > "$out/dependencies.txt"
if grep -q 'astra-kms-' "$out/dependencies.txt"; then echo "Private vault in dependency tree" >&2; exit 1; fi
if [[ -f scripts/build-desktop.py ]]; then
    python3 scripts/build-desktop.py linux --out "$out"
    tar -xzf "$out/Waypoint-$version-linux-x64.tar.gz" -C "$out"
    payload="$out/Waypoint-$version"
    "$root/packaging/build.sh" "$version" "$payload/waypoint" "$notes" "$out" "$payload"
    if [[ ${3:-} == --windows ]]; then
        python3 scripts/build-desktop.py windows --out "$out"
        python3 "$root/distribution/windows/build.py" "$out/Waypoint-$version-windows-x64.zip" "$notes" "$out/windows"
    fi
else
    [[ $# == 2 ]] || { echo "Windows needs the newer desktop checkout" >&2; exit 1; }
    cargo build --release --locked --no-default-features --bin waypoint
    "$root/packaging/build.sh" "$version" "${CARGO_TARGET_DIR:-target}/release/waypoint" "$notes" "$out"
fi
