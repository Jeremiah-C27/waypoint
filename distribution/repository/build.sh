#!/usr/bin/env bash
# Render a fresh staging tree. Retain prior releases by including their packages.
set -euo pipefail
shopt -s nullglob
export LC_ALL=C
umask 022

fail() { echo "Repository: $*" >&2; exit 1; }
[[ $# == 3 ]] || fail "usage: $0 PACKAGES_DIR SITE_DIR PRIMARY_FINGERPRINT"
packages=$(realpath -e "$1")
mkdir -p "$2"
site=$(realpath "$2")
key=${3^^}
[[ $key =~ ^[0-9A-F]{40}$ ]] || fail "expected full OpenPGP fingerprint"
for output in apt rpm waypoint.asc; do
    [[ ! -e $site/$output && ! -L $site/$output ]] || fail "use fresh staging directory ($output exists)"
done
debs=("$packages"/*.deb)
rpms=("$packages"/*.rpm)
(( ${#debs[@]} )) || fail "no DEBs in $packages"
work=$(mktemp -d "$site/.repo.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
gpg --batch --armor --export "$key" > "$work/waypoint.asc"
gpg --batch --dearmor < "$work/waypoint.asc" > "$work/keyring.gpg"
primary=$(gpg --batch --with-colons --show-keys "$work/waypoint.asc" |
    awk -F: '$1=="pub" {primary=1} primary && $1=="fpr" {print $10; primary=0}')
[[ $primary == "$key" ]] || fail "primary key mismatch"

sign() {
    gpg --batch --local-user "$key" --digest-algo SHA256 --armor "$@"
}

mkdir "$work/apt"
for deb in "${debs[@]}"; do
    version=$(dpkg-deb -f "$deb" Version)
    [[ $(dpkg-deb -f "$deb" Package) == astra-waypoint &&
       $(dpkg-deb -f "$deb" Architecture) == amd64 &&
       ${deb##*/} == "astra-waypoint_${version}_amd64.deb" ]] || fail "unexpected package: $deb"
    install -m644 "$deb" "$work/apt/"
done
(
    cd "$work/apt"
    apt-ftparchive packages . > Packages
    gzip -n -9c Packages > Packages.gz
    apt-ftparchive -o 'APT::FTPArchive::Release::Origin=Astra Waypoint' release . > ../Release
    mv ../Release .
    sign --output InRelease --clearsign Release
    sign --output Release.gpg --detach-sign Release
    gpgv --keyring ../keyring.gpg InRelease
    gpgv --keyring ../keyring.gpg Release.gpg Release
)

if (( ${#rpms[@]} )); then
    mkdir "$work/rpm" "$work/db"
    rpmkeys --dbpath "$work/db" --import "$work/waypoint.asc"
    for rpm in "${rpms[@]}"; do
        name=$(rpm -qp --qf '%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}.rpm' "$rpm")
        [[ $name == astra-waypoint-*.x86_64.rpm && $name == "${rpm##*/}" &&
           $(rpm -qp --qf '%{NAME}' "$rpm") == astra-waypoint ]] || fail "unexpected package: $rpm"
        target=$work/rpm/$name
        install -m644 "$rpm" "$target"
        # --addsign preserves an existing signature when the same key was used.
        rpmsign --define "__gpg $(command -v gpg)" --define "_gpg_name $key" \
            --define "_gpg_digest_algo sha256" --addsign "$target"
        rpmkeys --dbpath "$work/db" --checksig "$target" | grep -F 'signatures OK'
    done
    createrepo_c "$work/rpm"
    metadata=$work/rpm/repodata/repomd.xml
    sign --detach-sign "$metadata"
    gpgv --keyring "$work/keyring.gpg" "$metadata.asc" "$metadata"
    mv "$work/rpm" "$site/"
fi
mv "$work/apt" "$work/waypoint.asc" "$site/"
