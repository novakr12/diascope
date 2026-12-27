#!/usr/bin/env bash
set -euo pipefail

if [ -z "${DIASCOPE_CHECK_SCREEN:-}" ]; then
    export DIASCOPE_CHECK_SCREEN=1
    exec xvfb-run --auto-servernum --server-args="-screen 0 1280x900x24" \
        dbus-run-session -- "$0" "$@"
fi

binary="$1"
memory_limit=120
home="$(mktemp -d)"
export DIASCOPE_CACHE_DIR="$home/cache" XDG_CONFIG_HOME="$home/config" \
    XDG_CACHE_HOME="$home/xdg-cache" XDG_DATA_HOME="$home/data"
unset WAYLAND_DISPLAY
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$home"' EXIT

fail() {
    echo "failed: $1" >&2
    cat "$home/log" >&2
    exit 1
}

wait_for() {
    local deadline=$((SECONDS + 60))
    while [ "$SECONDS" -lt "$deadline" ]; do
        if eval "$2" >/dev/null 2>&1; then
            return
        fi
        kill -0 "$app" 2>/dev/null || break
        sleep 0.5
    done
    fail "$1"
}

processor_time() {
    awk '{ print $14 + $15 }' "/proc/$app/stat"
}

is_idle() {
    local before
    before="$(processor_time)"
    sleep 5
    [ "$(($(processor_time) - before))" -le 5 ]
}

check_memory() {
    local memory
    memory="$(awk '/^Private_/ { kb += $2 } END { print int(kb / 1024) }' "/proc/$app/smaps_rollup")"
    echo "$1: $memory MB"
    [ "$memory" -le "$memory_limit" ] || fail "the window uses more than $memory_limit MB"
}

mkdir "$home/library"
ffmpeg -loglevel error -f lavfi -i testsrc2=size=640x480 -frames:v 3000 "$home/library/%04d.jpg"
for number in $(seq 3000); do
    printf -v photo '%s/library/%04d.jpg' "$home" "$number"
    touch -d "@$((1700000000 + number * 7200))" "$photo"
done

window='wmctrl -l | grep " Diascope$"'
thumbnails="$home/cache/thumbs"
openbox --startup "touch $home/ready" &
until [ -e "$home/ready" ]; do
    kill -0 "$!"
    sleep 0.1
done
"$binary" "$home/library" >"$home/log" 2>&1 &
app=$!

wait_for "the window opens" "$window"
wait_for "the window shows the photos" "compgen -G '$thumbnails/*.jpg'"
wait_for "the window rests after opening" is_idle
check_memory "memory after opening"

xdotool mousemove 800 500
for _ in $(seq 20); do
    xdotool click --repeat 100 --delay 10 5
    check_memory "memory while scrolling"
done
shown="$(find "$thumbnails" -name '*.jpg' | wc -l)"
echo "thumbnails made: $shown"
[ "$shown" -ge 500 ] || fail "the window scrolls through the photos"
wait_for "the window rests after scrolling" is_idle
check_memory "memory after scrolling"
wait_for "the window stays open" "$window"
kill -0 "$app"

wmctrl -c Diascope
for _ in $(seq 20); do
    if ! kill -0 "$app" 2>/dev/null; then
        wait "$app"
        echo "the window opened, showed the library, stayed small and closed cleanly"
        exit 0
    fi
    sleep 0.5
done
fail "the program still runs after its window was closed"
