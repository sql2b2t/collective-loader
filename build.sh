#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"

cargo test --locked --offline
cargo build --release --locked --offline
./target/release/collective-launcher --self-test
cp -f target/release/collective-launcher collective-launcher.new
chmod +x collective-launcher.new
mv -f collective-launcher.new collective-launcher
echo "Build OK: ./collective-launcher"
