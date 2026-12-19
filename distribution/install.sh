#!/bin/sh
# Published with a fixed repository URL and primary OpenPGP fingerprint.
set -eu

fail() {
    echo "Waypoint: $*" >&2
    exit 1
}

as_root() {
    if [ "$(id -u)" = 0 ]; then
        "$@"
    else
        sudo "$@"
    fi
}

install_apt() {
    key=/etc/apt/keyrings/astra-waypoint.asc
    source=/etc/apt/sources.list.d/astra-waypoint.list
    printf 'deb [arch=amd64 signed-by=%s] %s/apt/ ./\n' "$key" "$base" > "$tmp/source"
    cat > "$tmp/preferences" <<'PINS'
Package: astra-waypoint
Pin: release o=Astra Waypoint
Pin-Priority: 500

Package: *
Pin: release o=Astra Waypoint
Pin-Priority: -1
PINS
    as_root install -Dm644 "$tmp/key.asc" "$key"
    as_root install -Dm644 "$tmp/preferences" /etc/apt/preferences.d/astra-waypoint
    as_root install -Dm644 "$tmp/source" "$source"
    as_root apt-get update -o APT::Update::Error-Mode=any \
        -o Dir::Etc::sourcelist="$source" -o Dir::Etc::sourceparts=- \
        -o APT::Get::List-Cleanup=0
    as_root apt-get install --no-upgrade astra-waypoint </dev/tty
}

install_fedora() {
    key=/etc/pki/rpm-gpg/astra-waypoint.asc
    cat > "$tmp/source" <<REPO
[astra-waypoint]
name=Astra Waypoint
baseurl=$base/rpm/
enabled=1
includepkgs=astra-waypoint
gpgcheck=1
repo_gpgcheck=1
gpgkey=file://$key
REPO
    as_root install -Dm644 "$tmp/key.asc" "$key"
    as_root install -Dm644 "$tmp/source" /etc/yum.repos.d/astra-waypoint.repo
    if rpm -q astra-waypoint >/dev/null; then
        echo "Waypoint is already installed. Check for updates in Waypoint."
    else
        as_root dnf --refresh install astra-waypoint </dev/tty
    fi
}

main() {
    base='@BASE_URL@'
    expected='@FINGERPRINT@'
    printf '%s\n' "$base" | grep -Eq '^https://[a-zA-Z0-9.-]+(:[0-9]+)?(/[a-zA-Z0-9._~-]+)*$' ||
        fail "Invalid release URL."
    printf '%s\n' "$expected" | grep -Eq '^[A-F0-9]{40}$' ||
        fail "Invalid release key fingerprint."
    [ "$(uname -m)" = x86_64 ] || fail "Only x86-64 builds are available."
    . /etc/os-release
    case "$ID" in
        ubuntu|debian) installer=install_apt ;;
        fedora) installer=install_fedora ;;
        *) fail "This installer supports Ubuntu, Debian and Fedora." ;;
    esac
    for tool in gpg curl; do
        command -v "$tool" >/dev/null || fail "Install $tool first."
    done

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    curl -fsSL --proto '=https' --max-time 60 "$base/waypoint.asc" -o "$tmp/key.asc"
    gpg --quiet --batch --no-options --homedir "$tmp" --with-colons --show-keys "$tmp/key.asc" > "$tmp/keys"
    # Require exactly one primary key. Subkeys have their own fingerprints.
    actual=$(awk -F: '$1=="pub" {primary=1} $1=="fpr" && primary {print $10; primary=0}' "$tmp/keys")
    [ "$actual" = "$expected" ] || fail "Repository key fingerprint mismatch."
    echo "Adding the Waypoint repository at $base (key $expected)."
    "$installer"
}

main
