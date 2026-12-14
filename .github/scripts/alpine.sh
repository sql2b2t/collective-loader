#!/bin/sh
set -eu
apk add --no-cache build-base pkgconf xvfb mesa-dri-gallium mesa-gl mesa-egl \
  libxkbcommon-x11 libxcursor libxi libxrandr libxinerama libx11 font-dejavu
# A fully static musl executable cannot dlopen the host's window and GL drivers.
export RUSTFLAGS="-C target-feature=-crt-static"
cargo build --locked --release --target x86_64-unknown-linux-musl
mkdir -p build/Collective
cp target/x86_64-unknown-linux-musl/release/collective-launcher start.sh README.txt build/Collective/
sh .github/scripts/linux-smoke.sh ./build/Collective/start.sh
tar -czf build/Collective-Alpine-x64.tar.gz -C build Collective
