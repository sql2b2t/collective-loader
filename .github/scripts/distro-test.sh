#!/bin/sh
set -eu
case "$1" in
  debian)
    apt-get update -qq
    apt-get install -y --no-install-recommends xvfb xauth libegl1 libgl1 libgl1-mesa-dri libxkbcommon-x11-0 libxcursor1 libxi6 libxrandr2 libxinerama1 libx11-xcb1 fonts-dejavu-core
    ;;
  fedora)
    dnf -y install tar gzip xorg-x11-server-Xvfb xorg-x11-xauth libglvnd-glx libglvnd-egl mesa-dri-drivers libxkbcommon-x11 libXcursor libXi libXrandr libXinerama libX11-xcb dejavu-sans-fonts
    ;;
esac
mkdir -p "/tmp/Collective тест"
tar -xzf /packages/Collective-Linux-x64.tar.gz -C "/tmp/Collective тест"
sh /scripts/linux-smoke.sh "/tmp/Collective тест/Collective/start.sh"
