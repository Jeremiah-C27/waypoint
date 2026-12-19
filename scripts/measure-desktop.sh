#!/usr/bin/env bash
# Run on an isolated X11 desktop with a fresh user profile and no other Waypoint window.
set -euo pipefail
: "${WAYPOINT_DISPOSABLE_VM:?Run in an isolated test session}"
[[ "$WAYPOINT_DISPOSABLE_VM" == 1 && -n "$XDG_CONFIG_HOME" && -x "$1" ]]
mkdir -p "$XDG_CONFIG_HOME/waypoint"
( set -C; printf 'public_ip=false\nonboarded=true\nnotifications=false\nclose_to_tray=false\ncheck_interval=manual\n' > "$XDG_CONFIG_HOME/waypoint/settings.conf" )
start=$(date +%s%N)
"$1" >/dev/null 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
for _ in {1..750}; do
    window=$(xdotool search --onlyvisible --all --pid "$pid" --name '^Waypoint$' | head -1 || true)
    [[ -z "$window" ]] || break
    kill -0 "$pid"
    sleep 0.01
done
[[ -n "$window" ]]
echo "Visible after $((($(date +%s%N)-start)/1000000)) ms"
sleep 3
ticks(){ awk '{print $14+$15}' "/proc/$pid/stat"; }
before=$(ticks)
sleep 10
after=$(ticks)
awk -v ticks="$((after-before))" -v hz="$(getconf CLK_TCK)" 'BEGIN{printf "CPU %.2f%% of one core\n", ticks*10/hz}'
grep -E '^(Rss|Pss|Private_Dirty):' "/proc/$pid/smaps_rollup"
xdotool windowfocus "$window" key ctrl+q
wait "$pid"
trap - EXIT
