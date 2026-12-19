#!/bin/sh
# Real OpenPGP keys, fake package managers and a disposable etc tree.
set -eu
cd "$(dirname "$0")/.."
sandbox=$(mktemp -d)
export sandbox
trap 'gpgconf --kill gpg-agent; rm -rf "$sandbox"' EXIT
export GNUPGHOME="$sandbox/gnupg"
mkdir -m700 "$GNUPGHOME" "$sandbox/bin" "$sandbox/etc"
gpg --batch --passphrase '' --quick-gen-key 'Test Waypoint' ed25519 sign 1d
fingerprint=$(gpg --with-colons --list-keys | awk -F: '$1=="fpr" {print $10; exit}')
gpg --armor --export > "$sandbox/good"
gpg --batch --passphrase '' --quick-gen-key 'Another Publisher' ed25519 sign 1d
gpg --armor --export > "$sandbox/both"

cat > "$sandbox/bin/mock" <<'MOCK'
#!/bin/sh
set -eu
case "${0##*/}" in
    uname) echo "${arch:-x86_64}" ;;
    id) echo 1000 ;;
    sudo) echo "$*" >> "$sandbox/log"; exec "$@" ;;
    curl) cp "$sandbox/download" "$8" ;;
    rpm) test -f "$sandbox/installed" ;;
    dnf|apt-get) : ;;
esac
MOCK
chmod +x "$sandbox/bin/mock"
for cmd in uname id sudo curl rpm dnf apt-get; do
    ln -s mock "$sandbox/bin/$cmd"
done
export PATH="$sandbox/bin:$PATH"
render() {
    sed -e "s|@BASE_URL@|$1|g" -e "s|@FINGERPRINT@|$fingerprint|g" \
        -e "s|/etc/|$sandbox/etc/|g" -e 's|/dev/tty|/dev/null|g' install.sh > "$sandbox/install"
}
reject() {
    if sh "$sandbox/install"; then echo "Expected rejection" >&2; exit 1; fi
    test ! -f "$sandbox/log"
}
echo ID=debian > "$sandbox/etc/os-release"
render http://example.org
reject
render https://example.org/waypoint
arch=aarch64 reject
cp "$sandbox/both" "$sandbox/download"
reject
cp "$sandbox/good" "$sandbox/download"
for os in ubuntu debian; do
    echo "ID=$os" > "$sandbox/etc/os-release"
    sh "$sandbox/install"
    cmp "$sandbox/good" "$sandbox/etc/apt/keyrings/astra-waypoint.asc"
    grep -Fx "deb [arch=amd64 signed-by=$sandbox/etc/apt/keyrings/astra-waypoint.asc] https://example.org/waypoint/apt/ ./" "$sandbox/etc/apt/sources.list.d/astra-waypoint.list"
    grep -Fx 'apt-get install --no-upgrade astra-waypoint' "$sandbox/log"
done
if command -v apt-cache >/dev/null; then
    mkdir -p "$sandbox/lists/partial"
    for package in astra-waypoint unrelated-package; do
        printf 'Package: %s\nVersion: 9.9.9\nArchitecture: amd64\nDescription: Test\n\n' "$package"
    done > "$sandbox/lists/example.org_waypoint_apt_._Packages"
    echo 'Origin: Astra Waypoint' > "$sandbox/lists/example.org_waypoint_apt_._Release"
    candidate() {
        LC_ALL=C apt-cache -o Dir::Etc::sourcelist="$sandbox/etc/apt/sources.list.d/astra-waypoint.list" \
            -o Dir::Etc::sourceparts=- -o Dir::Etc::preferences="$sandbox/etc/apt/preferences.d/astra-waypoint" \
            -o Dir::State::status=/dev/null -o Dir::State::lists="$sandbox/lists" policy "$1" |
            awk '/Candidate:/ {print $2}'
    }
    test "$(candidate astra-waypoint)" = 9.9.9
    test "$(candidate unrelated-package)" = '(none)'
fi
echo ID=fedora > "$sandbox/etc/os-release"
sh "$sandbox/install"
repo="$sandbox/etc/yum.repos.d/astra-waypoint.repo"
grep -Fx 'baseurl=https://example.org/waypoint/rpm/' "$repo"
grep -Fx 'gpgcheck=1' "$repo"
grep -Fx 'repo_gpgcheck=1' "$repo"
grep -Fx "gpgkey=file://$sandbox/etc/pki/rpm-gpg/astra-waypoint.asc" "$repo"
touch "$sandbox/installed"
sh "$sandbox/install"
test "$(grep -c '^dnf --refresh install astra-waypoint$' "$sandbox/log")" = 1
echo 'Installer tests passed.'
