#!/usr/bin/env bash
set -euo pipefail

[[ $1 == gnome || $1 == kde ]]
[[ $2 == x11 || $2 == wayland ]]
[[ -x $3 ]]
scripts=$(dirname "$(realpath "$0")")
workspace=$(mktemp -d)
cleanup() {
    # The document portal can still have its FUSE mount open after the session exits.
    for ((attempt = 0; attempt < 50; attempt++)); do
        if ! mountpoint -q -- "$workspace/run/doc" && rm -rf --one-file-system -- "$workspace"; then
            return
        fi
        sleep .2
    done
    echo "Could not clean up the desktop sandbox: $workspace" >&2
    exit 1
}
trap cleanup EXIT

export HOME="$workspace" XDG_RUNTIME_DIR="$workspace/run" XDG_DATA_HOME="$workspace/data"
export XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" LOCALAPPDATA="$HOME/local"
export XDG_SESSION_TYPE="$2" XDG_CURRENT_DESKTOP="${1^^}" LANG=C.UTF-8 LC_ALL=C.UTF-8
export LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
mkdir -m 700 "$XDG_RUNTIME_DIR"
mkdir -p "$XDG_DATA_HOME/desilt" "$XDG_CACHE_HOME/example" "$XDG_CONFIG_HOME" "$LOCALAPPDATA"
printf 'tray=On\ntray_keys=Ctrl+Shift+F9\n' > "$XDG_DATA_HOME/desilt/settings.txt"
printf '[Example Cache *]\nDetectFile=%%Cache%%/example\nFileKey1=%%Cache%%/example|*.tmp\n' > "$HOME/test.ini"
echo sample > "$XDG_CACHE_HOME/example/sample.tmp"

timeout -k 10s 180s xvfb-run -a -s '-screen 0 1600x900x24' dbus-run-session -- \
    bash "$scripts/session.sh" "$(realpath "$3")"
grep -qx sample "$XDG_CACHE_HOME/example/sample.tmp"
