#!/usr/bin/env bash
# Disposable filesystem roots test package ownership and upgrades, not runtime dependencies.
set -euo pipefail
builder=$(dirname "$(realpath "$0")")/build.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
printf 'First release\n' > notes
"$builder" 0.1.0 /bin/true notes old
printf 'Second release\n\n100%% tested\n' > notes
mkdir helpers
for helper in waypoint-ipmi waypoint-tailnets waypoint-teleport; do
    cp /bin/true "helpers/$helper"
done
echo "Fixture notices" > "helpers/Third-party notices.txt"
"$builder" 0.1.1 /bin/false notes new helpers
dpkg-deb -f new/*.deb Description | grep -F '100% tested'
rpm -qp --qf '%{DESCRIPTION}\n' new/*.rpm | grep -F '100% tested'

mkdir -p deb/var/lib/dpkg/{info,updates} rpm
touch deb/var/lib/dpkg/status
for release in old new; do
    dpkg --root="$work/deb" --force-depends -i "$release"/*.deb
    rpm --root "$work/rpm" --nodeps -U "$release"/*.rpm
    for root in deb rpm; do
        if [[ $release == old ]]; then
            cmp /bin/true "$root/usr/bin/astra-waypoint"
            mkdir -p "$root/home/user"
            touch "$root/home/user/settings"
        else
            cmp /bin/false "$root/usr/bin/astra-waypoint"
            for file in helpers/waypoint-*; do
                cmp "$file" "$root/usr/lib/astra-waypoint/${file##*/}"
            done
            cmp "helpers/Third-party notices.txt" "$root/usr/share/doc/astra-waypoint/copyright"
            gzip -dc "$root/usr/share/doc/astra-waypoint/changelog.gz" | cmp notes -
        fi
    done
done
dpkg --root="$work/deb" -r astra-waypoint
rpm --root "$work/rpm" -e astra-waypoint
for root in deb rpm; do
    test -f "$root/home/user/settings"
    test -z "$(find "$root/usr" -name '*waypoint*' -print 2>/dev/null)"
done
