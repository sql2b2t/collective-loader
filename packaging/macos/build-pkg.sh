#!/bin/bash
set -euo pipefail
platform=$1
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)
app="build/root/Applications/Collective Loader.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" build/icon.iconset
cp target/release/collective-launcher "$app/Contents/MacOS/collective-launcher"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" ui/icon.png --out "build/icon.iconset/icon_${size}x${size}.png" >/dev/null
  doubled=$((size * 2))
  sips -z "$doubled" "$doubled" ui/icon.png --out "build/icon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns build/icon.iconset -o "$app/Contents/Resources/icon.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Collective Loader</string>
<key>CFBundleDisplayName</key><string>Collective Loader</string>
<key>CFBundleIdentifier</key><string>com.collectiveloader.launcher</string>
<key>CFBundleExecutable</key><string>collective-launcher</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
"$app/Contents/MacOS/collective-launcher" --self-test
"$app/Contents/MacOS/collective-launcher" --gui-smoke-test
pkgbuild --root build/root --identifier com.collectiveloader.launcher --version "$version" --install-location / "build/Collective-${platform}.pkg"
pkgutil --check-signature "build/Collective-${platform}.pkg" || true
