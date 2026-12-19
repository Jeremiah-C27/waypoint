#!/usr/bin/env bash
# Exercise a real Linux TUN without access to the host LAN or its routes.
set -euo pipefail
cd "$(dirname "$0")/../tools/waypoint-teleport"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
CGO_ENABLED=0 go test -mod=readonly -c -o "$work/teleport-lab" .
# Supply a local image that includes iproute2.
docker run --pull=never --rm --network=none --cap-add=NET_ADMIN --device=/dev/net/tun \
    --sysctl net.ipv6.conf.all.disable_ipv6=0 --sysctl net.ipv6.conf.default.disable_ipv6=0 \
    -e WAYPOINT_TELEPORT_LAB=isolated -v "$work:/lab:ro" \
    "${WAYPOINT_LAB_IMAGE:?Set WAYPOINT_LAB_IMAGE to a local image with iproute2}" \
    /lab/teleport-lab -test.v -test.timeout 120s -test.run '^TestIsolated'
