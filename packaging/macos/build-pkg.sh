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
pkgbuild --root build/root --identifier com.collectiveloader.launcher --version "$version" --install-location / build/app.pkg
mkdir -p build/shortcut-scripts build/empty
cat > build/shortcut-scripts/postinstall <<'SCRIPT'
#!/bin/bash
set -eu
user=$(stat -f %Su /dev/console)
if [[ "$user" == root || "$user" == loginwindow ]]; then exit 0; fi
user_home=$(dscl . -read "/Users/$user" NFSHomeDirectory | cut -d ' ' -f 2-)
desktop="$user_home/Desktop"
if [[ -d "$desktop" && ! -e "$desktop/Collective Loader.app" && ! -L "$desktop/Collective Loader.app" ]]; then
  sudo -u "$user" ln -s "/Applications/Collective Loader.app" "$desktop/Collective Loader.app" || echo "Desktop shortcut unavailable" >&2
fi
SCRIPT
chmod +x build/shortcut-scripts/postinstall
pkgbuild --root build/empty --scripts build/shortcut-scripts --identifier com.collectiveloader.desktop-shortcut --version "$version" build/shortcut.pkg
cat > build/distribution.xml <<'DIST'
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="1">
  <title>Collective Loader</title>
  <options customize="always" require-scripts="true"/>
  <domains enable_localSystem="true"/>
  <choices-outline><line choice="app"/><line choice="shortcut"/></choices-outline>
  <choice id="app" title="Collective Loader" enabled="false"><pkg-ref id="com.collectiveloader.launcher"/></choice>
  <choice id="shortcut" title="Ярлык на рабочем столе" start_selected="true"><pkg-ref id="com.collectiveloader.desktop-shortcut"/></choice>
  <pkg-ref id="com.collectiveloader.launcher">app.pkg</pkg-ref>
  <pkg-ref id="com.collectiveloader.desktop-shortcut">shortcut.pkg</pkg-ref>
</installer-gui-script>
DIST
productbuild --distribution build/distribution.xml --package-path build "build/Collective-${platform}.pkg"

pkg="build/Collective-${platform}.pkg"
installer -pkg "$pkg" -target / -showChoiceChangesXML > build/choices.plist
python3 - <<'CHECK'
import plistlib
with open("build/choices.plist", "rb") as f:
    choices = plistlib.load(f)
assert any(c["choiceIdentifier"] == "shortcut" and c["choiceAttribute"] == "selected"
           and c["attributeSetting"] == 1 for c in choices), choices
CHECK
