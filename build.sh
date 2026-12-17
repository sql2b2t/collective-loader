#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"

cargo test --locked --offline
cargo build --release --locked --offline
./target/release/collective-loader --self-test
cp -f target/release/collective-loader collective-loader.new
chmod +x collective-loader.new
mv -f collective-loader.new collective-loader
echo "Build OK: ./collective-loader"
