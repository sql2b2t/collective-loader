#!/bin/sh
set -eu
binary=$1
export LIBGL_ALWAYS_SOFTWARE=1
"$binary" --self-test
# Use Xvfb directly, since xvfb-run is not packaged everywhere.
display_file=$(mktemp)
Xvfb -displayfd 3 -screen 0 1280x720x24 -nolisten tcp 3>"$display_file" &
server=$!
trap 'kill "$server" 2>/dev/null || true; rm "$display_file"' EXIT
attempt=0
while [ ! -s "$display_file" ]; do
  kill -0 "$server"
  attempt=$((attempt + 1))
  [ "$attempt" -le 100 ] || exit 1
  sleep 0.1
done
DISPLAY=":$(cat "$display_file")"
export DISPLAY
unset WAYLAND_DISPLAY WAYLAND_SOCKET
timeout 30 "$binary" --gui-smoke-test
timeout 30 "$binary" --safe-mode --gui-smoke-test
WAYLAND_DISPLAY=collective-missing-wayland-socket timeout 30 "$binary" --gui-smoke-test
