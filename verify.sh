set -euo pipefail
apt-get update -qq
apt-get install -qy --no-install-recommends libglx-mesa0 libxrandr2 libxi6 libxcursor1 libdbus-1-dev pkg-config libgl1-mesa-dri libegl1 libxkbcommon-x11-0 libgl1 xvfb xauth xdotool dbus-x11 gnome-keyring imagemagick python3-pil iputils-ping iproute2 curl python3 python3-dbus python3-gi gir1.2-glib-2.0
cargo fmt --check -p waypoint
cargo build --locked
cp target/debug/waypoint /tmp/waypoint-linux
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
export XDG_RUNTIME_DIR="$(mktemp -d)"
export XDG_DATA_HOME="$XDG_RUNTIME_DIR/data"
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config"
export LIBGL_ALWAYS_SOFTWARE=1
dbus-run-session -- xvfb-run -a -s "-screen 0 1280x900x24" bash smoke.sh
WAYPOINT_DISPOSABLE_VM=1 bash teaming-nm-check.sh
