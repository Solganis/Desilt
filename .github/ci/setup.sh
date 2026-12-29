#!/usr/bin/env bash
set -euo pipefail

if [[ $RUNNER_OS == Linux ]]; then
    sudo apt-get update
    sudo apt-get install --no-install-recommends -y pkg-config libssl-dev libx11-dev \
        libxkbcommon-dev libwayland-dev libgl-dev libgl1-mesa-dri libegl1 libgl1 \
        libxkbcommon-x11-0 xauth xvfb dbus-x11
fi

rustup show active-toolchain
rustc -Vv
cargo -V
