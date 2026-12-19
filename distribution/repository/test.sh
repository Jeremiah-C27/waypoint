#!/usr/bin/env bash
# Exercise two consecutive snapshots with disposable keys, RPM database and APT state.
set -euo pipefail
export LC_ALL=C
here=$(dirname "$(realpath "$0")")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
chmod 711 "$tmp"  # Allow the _apt sandbox to read the disposable file repository.
export GNUPGHOME=$tmp/gnupg
mkdir -m700 "$GNUPGHOME"
gpg --batch --passphrase '' --quick-generate-key 'Waypoint disposable test' rsa3072 sign 1d
key=$(gpg --batch --with-colons --list-keys | awk -F: '$1=="fpr" {print $10}')
mkdir -p packages lists/partial deb/DEBIAN
echo "deb [signed-by=$tmp/pinned.asc] file:$tmp/site/apt/ ./" > test.list
apt_opts=(-o "Dir::Etc::sourcelist=$tmp/test.list" -o Dir::Etc::sourceparts=-
          -o "Dir::State::lists=$tmp/lists" -o Dir::State::status=/dev/null
          -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache= -o APT::Update::Error-Mode=any)
for version in 0.1.0 0.1.1; do
    cat > deb/DEBIAN/control <<CONTROL
Package: astra-waypoint
Version: $version-1
Architecture: amd64
Maintainer: Test <test@example.com>
Description: Waypoint fixture
 Release notes $version
CONTROL
    dpkg-deb --build deb packages/
    if [[ ${APT_ONLY:-0} != 1 ]]; then
        cat > test.spec <<SPEC
Name: astra-waypoint
Version: $version
Release: 1
License: MIT
Summary: Waypoint fixture
%description
Release notes $version
%install
mkdir -p %{buildroot}/usr/share/waypoint
echo $version > %{buildroot}/usr/share/waypoint/version
%files
/usr/share/waypoint/version
SPEC
        rpmbuild --quiet --define "_topdir $tmp/build" -bb test.spec
        cp build/RPMS/x86_64/*"$version"-1.x86_64.rpm packages/
    fi
    "$here/build.sh" packages site "$key"
    if [[ ! -f pinned.asc ]]; then
        cp site/waypoint.asc pinned.asc
        gpg --dearmor < pinned.asc > pinned.gpg
    fi
    apt-get "${apt_opts[@]}" update
    apt-cache "${apt_opts[@]}" policy astra-waypoint | grep -F "Candidate: $version-1"
    if [[ -d site/rpm ]]; then
        gpgv --keyring "$tmp/pinned.gpg" site/rpm/repodata/repomd.xml{.asc,}
        if [[ $EUID == 0 ]] && command -v dnf >/dev/null; then
            action=install
            if [[ -e root/usr/share/waypoint/version ]]; then action=upgrade; fi
            mkdir -p "$tmp/root/etc/yum.repos.d"
            cat > "$tmp/root/etc/yum.repos.d/waypoint.repo" <<REPO
[waypoint]
name=Waypoint test
baseurl=file://$tmp/site/rpm/
gpgcheck=1
repo_gpgcheck=1
gpgkey=file://$tmp/pinned.asc
REPO
            dnf --installroot="$tmp/root" --releasever=40 --refresh --noplugins \
                --repo=waypoint -y "$action" astra-waypoint
            [[ $(cat "$tmp/root/usr/share/waypoint/version") == "$version" ]]
        fi
        cp site/rpm/*.rpm packages/
    fi
    mv site "$version"
done
cmp 0.1.{0,1}/apt/astra-waypoint_0.1.0-1_amd64.deb
if [[ -d 0.1.1/rpm ]]; then
    cmp 0.1.{0,1}/rpm/astra-waypoint-0.1.0-1.x86_64.rpm
fi
mv 0.1.1 site
sed -i 's/Astra Waypoint/Tampered/g' site/apt/InRelease
if apt-get "${apt_opts[@]}" update > update.log 2>&1; then
    echo 'APT accepted invalid metadata' >&2
    exit 1
fi
grep -qF BADSIG update.log
echo "APT rejected modified release metadata"
