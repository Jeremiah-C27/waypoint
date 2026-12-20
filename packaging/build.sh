#!/usr/bin/env bash
# Build both packages on a Debian-family VM using dpkg-dev, binutils, rpm and desktop-file-utils.
set -euo pipefail
export LC_ALL=C
umask 022

if [[ ($# != 4 && $# != 5) || ! $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! -s $3 ]]; then
    echo "Usage: $0 VERSION BINARY RELEASE_NOTES OUTPUT_DIRECTORY [HELPER_DIRECTORY]" >&2
    exit 2
fi
version=$1
binary=$(realpath "$2")
notes=$(realpath "$3")
# Even escaped percent signs can start RPM spec sections after macro expansion.
if grep -Eq '^[[:space:]]*%' "$notes"; then
    echo "Prefix release note lines starting with % with a bullet." >&2
    exit 1
fi
helpers=
if [[ $# == 5 ]]; then helpers=$(realpath "$5"); fi
mkdir -p "$4"
out=$(realpath "$4")
assets=$(dirname "$(realpath "$0")")
name=astra-waypoint
summary="Desktop network monitor and VPN profile switcher"
arch=$(dpkg --print-architecture)
case "$arch" in
    amd64) machine='Advanced Micro Devices X86-64'; rpm_arch=x86_64 ;;
    arm64) machine=AArch64; rpm_arch=aarch64 ;;
    *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
esac
check_arch() {
    if ! readelf -h "$1" | grep -Eq "Machine: +$machine$"; then
        echo "Expected a native $arch binary at $1" >&2
        exit 1
    fi
}
check_arch "$binary"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
desktop-file-validate "$assets/$name.desktop"
rpm_helpers=
if [[ -n $helpers ]]; then
    mkdir -p pkg/usr/bin
    install -Dm755 "$binary" "pkg/usr/lib/$name/$name"
    ln -s "../lib/$name/$name" "pkg/usr/bin/$name"
    for helper in waypoint-ipmi waypoint-tailnets waypoint-teleport; do
        check_arch "$helpers/$helper"
        install -m755 "$helpers/$helper" "pkg/usr/lib/$name/"
    done
    install -Dm644 "$helpers/Third-party notices.txt" "pkg/usr/share/doc/$name/copyright"
    rpm_helpers=/usr/lib/$name
else
    install -Dm755 "$binary" "pkg/usr/bin/$name"
fi
install -Dm644 "$assets/../src/app/lock/com.astra.waypoint.unlock.policy" "pkg/usr/share/polkit-1/actions/com.astra.waypoint.unlock.policy"
install -Dm644 "$assets/$name.desktop" "pkg/usr/share/applications/$name.desktop"
install -Dm644 "$assets/$name.svg" "pkg/usr/share/icons/hicolor/scalable/apps/$name.svg"
mkdir -p "pkg/usr/share/doc/$name"
install -Dm644 "$assets/../LICENSE" "pkg/usr/share/doc/$name/LICENSE"
gzip -n -9 -c "$notes" > "pkg/usr/share/doc/$name/changelog.gz"

# Include the actual minimum glibc version for this build, plus dlopen and CLI dependencies.
mkdir debian pkg/DEBIAN
echo "Source: $name" > debian/control
libs=$(dpkg-shlibdeps -O "pkg/usr/bin/$name")
cat > pkg/DEBIAN/control <<CONTROL
Package: $name
Version: $version-1
Architecture: $arch
Section: net
Priority: optional
Maintainer: Waypoint maintainers
Depends: ${libs#shlibs:Depends=}, apt, curl, gnupg | gpg, coreutils, libc-bin, iproute2, iputils-ping, libgl1, libegl1, libx11-6, libxi6, libxrandr2, libxcursor1, libxkbcommon-x11-0, libwayland-client0
Recommends: network-manager
Suggests: network-manager-gnome, libgtk-3-bin, iperf3, zenity | kdialog, pkexec
Description: $summary
 .
CONTROL
# All continuation lines must be indented, including apparent control fields.
awk '{ print ($0 ~ /^[[:space:]]*$/ ? " ." : " " $0) }' "$notes" >> pkg/DEBIAN/control
dpkg-deb --root-owner-group --build pkg "$work/${name}_$version-1_$arch.deb"

# rpmbuild automatically adds ELF dependencies. Escape RPM macros in notes.
cat > package.spec <<SPEC
Name: $name
Version: $version
Release: 1
Summary: $summary
License: MIT
Requires: curl, gnupg2, coreutils, glibc-common, iproute, iputils, libglvnd-glx, libglvnd-egl, libX11, libXi, libXrandr, libXcursor, libxkbcommon-x11, libwayland-client
Recommends: NetworkManager, dnf
Suggests: nm-connection-editor, gtk3, dnf-plugins-core, iperf3, zenity, polkit

%description
$summary

$(sed 's/%/%%/g' "$notes")

%install
cp -a "%{_topdir}/pkg/usr" "%{buildroot}/"

%files
/usr/share/polkit-1/actions/com.astra.waypoint.unlock.policy
/usr/bin/$name
$rpm_helpers
/usr/share/applications/$name.desktop
/usr/share/icons/hicolor/scalable/apps/$name.svg
%doc /usr/share/doc/$name
SPEC
# Helper digests are embedded in the desktop binary. Never strip after compilation.
rpmbuild -bb --define '__os_install_post %{nil}' --define "_topdir $work" --define '_build_id_links none' package.spec
install -m644 "${name}_$version-1_$arch.deb" "RPMS/$rpm_arch/$name-$version-1.$rpm_arch.rpm" "$out/"
