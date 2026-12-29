#!/usr/bin/env bash
set -euo pipefail

case "$1" in
    gnome) packages=(gnome-shell gnome-shell-extension-appindicator xdg-desktop-portal-gnome) ;;
    kde) packages=(plasma-desktop plasma-workspace kded5 kwin-x11 kwin-wayland
                   qtwayland5 qml-module-qt-labs-platform xdg-desktop-portal-kde) ;;
    *) exit 2 ;;
esac

network=(-o Acquire::Retries=2 -o Acquire::http::Timeout=25)
sudo apt-get "${network[@]}" update
sudo DEBIAN_FRONTEND=noninteractive apt-get "${network[@]}" install -y --no-install-recommends \
    xvfb xauth xwayland xdotool x11-utils dbus-x11 libglib2.0-bin python3-dbus xdg-desktop-portal \
    libgl1-mesa-dri libegl1 libgl1 libxkbcommon-x11-0 fonts-dejavu-core "${packages[@]}"
