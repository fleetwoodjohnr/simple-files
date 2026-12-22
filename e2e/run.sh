#!/bin/sh
# Drives the real app through tauri-driver in a virtual X display, with a throwaway home and a
# private D-Bus session, so your own files and settings are never touched.
#   e2e/run.sh [script.py]     default: e2e/smoke.py
# Needs: tauri-driver, WebKitWebDriver, Xvfb, dbus-run-session, python3, ffmpeg, zip, `npm ci`.
set -eu
cd "$(dirname "$0")/.."
script=${1:-e2e/smoke.py}
unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME
fix=$(mktemp -d "${TMPDIR:-/var/tmp}/simple-files-e2e.XXXXXX")
mkdir -p "$fix/home" "$fix/shots"
mkdir -m 700 "$fix/run"
[ -n "${E2E_SKIP_BUILD:-}" ] || { npm run build > /dev/null; cargo build -q -p simple-files --features tauri/custom-protocol; }
target=${CARGO_TARGET_DIR:-$PWD/target}
python3 -B e2e/fixtures.py "$fix/home"
Xvfb -displayfd 3 -screen 0 1400x900x24 -nolisten tcp 3> "$fix/display" 2>/dev/null &
xvfb=$!
driver=
trap '[ -z "$driver" ] || kill -TERM "-$driver" 2>/dev/null || true; kill "$xvfb" || true' EXIT
while [ ! -s "$fix/display" ]; do sleep 0.2; done
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS DISPLAY=":$(cat "$fix/display")" HOME="$fix/home" XDG_RUNTIME_DIR="$fix/run" \
  GDK_BACKEND=x11 WEBKIT_DISABLE_COMPOSITING_MODE=1 setsid dbus-run-session -- tauri-driver --port 4444 > "$fix/driver.log" 2>&1 &
driver=$!
sleep 3
status=0
[ -z "${E2E_X11_SHOTS:-}" ] || export E2E_X11_SHOTS=":$(cat "$fix/display")"
E2E_DISPLAY=":$(cat "$fix/display")" python3 -B "$script" "${E2E_APP:-$target/debug/simple-files}" "$fix/shots" "$fix/home" || status=$?
if [ "$status" -ne 0 ]; then
  echo "--- last lines of $fix/driver.log ---"
  grep -vE 'MESA|atspi' "$fix/driver.log" | tail -n 30 || true
fi
kill -TERM "-$driver" || true
driver=
sleep 1
echo "Screenshots: $fix/shots"
exit $status
