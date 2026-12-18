#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.2.0}"
APP_DIR="target/release/Eigen.app"
cargo build --release

rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
cp target/release/eigen "$APP_DIR/Contents/MacOS/eigen"
cp assets/icon.png "$APP_DIR/Contents/Resources/icon.png"

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Eigen</string>
  <key>CFBundleDisplayName</key><string>Eigen</string>
  <key>CFBundleIdentifier</key><string>dev.eigen.player</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleExecutable</key><string>eigen</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF

if command -v hdiutil >/dev/null 2>&1; then
  hdiutil create -volname "Eigen" -srcfolder "$APP_DIR" -ov -format UDZO "target/release/Eigen-$VERSION-macos.dmg"
fi
echo "Bundle creado en $APP_DIR"
