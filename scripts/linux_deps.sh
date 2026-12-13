#!/usr/bin/env bash
# gpui's Linux build deps (from Zed's script/linux), plus any extra packages
# given as arguments. Used by CI and release packaging.
set -euo pipefail
sudo apt-get update
sudo apt-get install -y \
  libasound2-dev libfontconfig-dev libgit2-dev libglib2.0-dev \
  libssl-dev libva-dev libvulkan1 libwayland-dev libx11-xcb-dev \
  libxkbcommon-x11-dev libzstd-dev libsqlite3-dev "$@"
