#!/usr/bin/env bash
# Only in a disposable Ubuntu VM/container. Exercise two built releases without reaching a live feed.
set -euo pipefail
[[ $# == 2 && $EUID == 0 && ${WAYPOINT_DISPOSABLE:-} == 1 ]] || {
    echo "Use WAYPOINT_DISPOSABLE=1 on a disposable Ubuntu machine with OLD_BUILD NEW_BUILD" >&2
    exit 1
}
here=$(dirname "$(realpath "$0")")/..
tmp=$(mktemp -d)
chmod 755 "$tmp"
export GNUPGHOME=$tmp/gpg
mkdir -m700 "$GNUPGHOME"
trap 'gpgconf --kill gpg-agent || true; rm -rf "$tmp"' EXIT
gpg --batch --passphrase '' --quick-generate-key 'Waypoint upgrade test' rsa3072 sign 1d
key=$(gpg --batch --with-colons --list-keys | awk -F: '$1=="fpr" {print $10; exit}')
echo "deb [signed-by=$tmp/key.asc] file:$tmp/current/apt/ ./" > "$tmp/test.list"
mkdir -p "$tmp/lists/partial"
opts=(-o "Dir::Etc::sourcelist=$tmp/test.list" -o Dir::Etc::sourceparts=-
      -o "Dir::State::lists=$tmp/lists" -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache=
      -o APT::Update::Error-Mode=any)
previous=()
for build in "$@"; do
    version=$(cat "$build/version")
    site="$tmp/$version"
    python3 "$here/stage.py" "$build" "$site" "$key" "${previous[@]}"
    (cd "$site" && sha256sum -c SHA256SUMS)
    if [[ ! -f $tmp/key.asc ]]; then cp "$site/waypoint.asc" "$tmp/key.asc"; fi
    ln -sfn "$site" "$tmp/current"
    apt-get "${opts[@]}" update
    apt-get "${opts[@]}" --no-install-recommends -y install astra-waypoint
    test "$(dpkg-query -W -f='${Version}' astra-waypoint)" = "$version-1"
    zcat /usr/share/doc/astra-waypoint/changelog.gz | cmp - "$build/notes.txt"
    previous=(--previous "$site")
done
