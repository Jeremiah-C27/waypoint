set -euo pipefail
apt-get update -qq
apt-get install -qy --no-install-recommends libglx-mesa0 libxrandr2 libxi6 libxcursor1 libdbus-1-dev pkg-config libgl1-mesa-dri libegl1 libxkbcommon-x11-0 libgl1 xvfb xauth xdotool dbus-x11 gnome-keyring imagemagick python3-pil iputils-ping iproute2 curl python3 python3-dbus python3-gi gir1.2-glib-2.0 snmpd openipmi golang-go
(
    cd tools/waypoint-ipmi
    test -z "$(gofmt -l *.go)"
    go test -mod=readonly ./...
    go vet -mod=readonly ./...
    go mod verify
    CGO_ENABLED=0 go build -mod=readonly -o ../../target/debug/waypoint-ipmi .
)
export WAYPOINT_IPMI_SHA256="$(sha256sum target/debug/waypoint-ipmi | cut -d ' ' -f 1)"
(
    cd tools/waypoint-lbfo
    test -z "$(gofmt -l *.go)"
    go test -mod=readonly ./...
    go vet -mod=readonly ./...
    go mod verify
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go vet -mod=readonly ./...
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -mod=readonly -o /dev/null .
)
(
    cd tools/waypoint-tailnets
    test -z "$(gofmt -l *.go)"
    go test -mod=readonly ./...
    go vet -mod=readonly ./...
    go mod verify
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go vet -mod=readonly ./...
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -mod=readonly -o /dev/null .
    CGO_ENABLED=0 go build -mod=readonly -o ../../target/debug/waypoint-tailnets .
)
export WAYPOINT_TAILNETS_SHA256="$(sha256sum target/debug/waypoint-tailnets | cut -d ' ' -f 1)"
(
    cd tools/waypoint-teleport
    test -z "$(gofmt -l *.go)"
    go test -mod=readonly ./...
    go vet -mod=readonly ./...
    go mod verify
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go vet -mod=readonly ./...
    GOOS=windows GOARCH=amd64 CGO_ENABLED=0 go build -mod=readonly -o /dev/null .
    CGO_ENABLED=0 go build -mod=readonly -o ../../target/debug/waypoint-teleport .
)
export WAYPOINT_TELEPORT_SHA256="$(sha256sum target/debug/waypoint-teleport | cut -d ' ' -f 1)"
cargo fmt --check -p waypoint
cargo build --locked
cp target/debug/waypoint /tmp/waypoint-linux
cp target/debug/waypoint-ipmi /tmp/waypoint-ipmi
cp target/debug/waypoint-tailnets /tmp/waypoint-tailnets
cp target/debug/waypoint-teleport /tmp/waypoint-teleport
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
export XDG_RUNTIME_DIR="$(mktemp -d)"
export XDG_DATA_HOME="$XDG_RUNTIME_DIR/data"
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config"
export LIBGL_ALWAYS_SOFTWARE=1
WAYPOINT_DISPOSABLE_VM=1 dbus-run-session -- xvfb-run -a -s "-screen 0 1280x900x24" bash scripts/snmp-check.sh desktop
WAYPOINT_DISPOSABLE_VM=1 bash scripts/snmp-check.sh
WAYPOINT_DISPOSABLE_VM=1 unshare --net bash scripts/ipmi-check.sh
WAYPOINT_DISPOSABLE_VM=1 unshare --net bash scripts/monitor-check.sh
WAYPOINT_DISPOSABLE_VM=1 bash teaming-nm-check.sh
