#!/bin/sh
# Starts the real fathom-desktop binary on a virtual X display with software rendering, waits
# until it has opened its window and started the backend, and checks that it is still alive.
# The user's own display, data and keychain are not touched.
#
# Needs Xvfb and a Vulkan driver (Mesa's lavapipe is enough); `import` (ImageMagick) is used
# for a screenshot when present.
#
#   cargo build -p desktop && apps/desktop/smoke-test.sh [binary] [screenshot.png]
set -eu

binary=${1:-target/debug/fathom-desktop}
shot=${2:-}
work=$(mktemp -d)
xvfb=
app=
cleanup() {
    [ -z "$app" ] || kill "$app" 2>/dev/null || true
    [ -z "$xvfb" ] || kill "$xvfb" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$work/display" 2>"$work/xvfb.log" &
xvfb=$!
for _ in $(seq 50); do
    [ -s "$work/display" ] && break
    sleep 0.2
done
display=:$(cat "$work/display")

mkdir "$work/data" "$work/runtime"
chmod 700 "$work/runtime"
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS \
    DISPLAY="$display" \
    XDG_RUNTIME_DIR="$work/runtime" \
    FATHOM_DATA_DIR="$work/data" \
    FATHOM_SECRET_STORE=memory \
    "$binary" >"$work/app.log" 2>&1 &
app=$!

# The window is up once its layout has been saved: that happens after the first resize the
# window system reports, or else the process has to be alive after a while.
for _ in $(seq 100); do
    kill -0 "$app" 2>/dev/null || break
    grep -q starting "$work/data/fathom.log" 2>/dev/null && break
    sleep 0.2
done
sleep 5

if ! kill -0 "$app" 2>/dev/null; then
    echo "fathom-desktop ended:" >&2
    cat "$work/app.log" "$work/data/fathom.log" >&2
    exit 1
fi
if command -v import >/dev/null && [ -n "$shot" ]; then
    mkdir -p "$(dirname "$shot")"
    DISPLAY="$display" import -window root "$shot"
fi
cat "$work/app.log"
test -f "$work/data/fathom.sqlite"
echo "fathom-desktop started and is running"
