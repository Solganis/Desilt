#!/usr/bin/env bash
set -euo pipefail

trap 'jobs -pr | xargs -r kill || true' EXIT
socket=wayland-desilt
case "$XDG_CURRENT_DESKTOP:$XDG_SESSION_TYPE" in
    GNOME:*)
        extension=(/usr/share/gnome-shell/extensions/*appindicator*@*)
        [[ -f ${extension[0]}/metadata.json ]]
        gsettings set org.gnome.shell enabled-extensions "['${extension[0]##*/}']"
        gsettings set org.gnome.desktop.interface enable-animations false
        if gsettings list-keys org.gnome.shell | grep -qx welcome-dialog-last-shown-version; then
            gsettings set org.gnome.shell welcome-dialog-last-shown-version "$(gnome-shell --version | awk '{ print $NF }')"
        fi
        if [[ $XDG_SESSION_TYPE == wayland ]]; then
            gnome-shell --nested --wayland --wayland-display="$socket" &
        else
            gnome-shell --x11 &
        fi
        ;;
    KDE:x11) kwin_x11 & ;;
    KDE:wayland) kwin_wayland --x11-display="$DISPLAY" --socket="$socket" --width=1440 --height=810 & ;;
esac

if [[ $XDG_SESSION_TYPE == wayland ]]; then
    export WAYLAND_DISPLAY="$socket"
    timeout 45 bash -c 'until [[ -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY ]]; do sleep .2; done'
    export QT_QPA_PLATFORM=wayland
    dbus-update-activation-environment WAYLAND_DISPLAY QT_QPA_PLATFORM
fi

if [[ $XDG_CURRENT_DESKTOP == KDE ]]; then
    timeout 45 gdbus wait --session org.kde.KWin
    export KDE_FULL_SESSION=true KDE_SESSION_VERSION=5 KDE_SESSION_UID="$UID"
    dbus-update-activation-environment KDE_FULL_SESSION KDE_SESSION_VERSION KDE_SESSION_UID
    kded5 &
    timeout 30 gdbus wait --session org.kde.kded5
    # A standalone KWin session lacks the phase-one module startup performed by startplasma.
    if ! timeout 3 gdbus wait --session org.kde.StatusNotifierWatcher; then
        gdbus call --session --dest org.kde.kded5 --object-path /kded \
            --method org.kde.kded5.loadModule statusnotifierwatcher
        timeout 10 gdbus wait --session org.kde.StatusNotifierWatcher
    fi
    plasmashell &
fi

/usr/bin/python3 -u "$(dirname "$0")/check.py" "$1"
