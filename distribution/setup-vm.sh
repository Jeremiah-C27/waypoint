#!/usr/bin/env bash
# Run as root on an Ubuntu 24.04 x86-64 build VM.
set -euo pipefail
apt-get update
apt-get install -y --no-install-recommends \
    ca-certificates curl nasm build-essential cmake pkg-config libdbus-1-dev \
    python3 apt-utils gnupg rpm createrepo-c dpkg-dev desktop-file-utils \
    nsis osslsigncode gcc-mingw-w64-x86-64-posix binutils-mingw-w64-x86-64 \
    libgl1 libegl1 libgl1-mesa-dri libxrandr2 libxi6 libxcursor1 \
    libxkbcommon-x11-0 libwayland-client0 dbus-x11 xvfb xauth xdotool
