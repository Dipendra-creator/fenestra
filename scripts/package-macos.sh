#!/usr/bin/env bash
# Builds Fenestra.app around the release binary and zips it.
# Usage: scripts/package-macos.sh <target> <version> <out.zip>
set -euo pipefail
TARGET="$1"; VERSION="$2"; OUT="$3"
BIN="target/$TARGET/release"
STAGE="$(mktemp -d)"
APP="$STAGE/Fenestra.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN/fenestra" "$APP/Contents/MacOS/fenestra"

# App icon from the 1024px logo.
ICONSET="$STAGE/Fenestra.iconset"
mkdir -p "$ICONSET"
SRC="crates/fenestra-app/assets/icons/app-icon.png"
for s in 16 32 128 256 512; do
  sips -z $s $s "$SRC" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$SRC" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/Fenestra.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Fenestra</string>
  <key>CFBundleDisplayName</key><string>Fenestra</string>
  <key>CFBundleIdentifier</key><string>dev.fenestra.app</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleExecutable</key><string>fenestra</string>
  <key>CFBundleIconFile</key><string>Fenestra</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Fenestra listens only while you talk to the assistant, and sends the recording to OpenAI to be written down.</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
</dict>
</plist>
PLIST
# Ad-hoc signature so Apple Silicon will run it (not notarized).
codesign --force --deep --sign - "$APP"
mkdir -p "$(dirname "$OUT")"
( cd "$STAGE" && ditto -c -k --sequesterRsrc --keepParent Fenestra.app app.zip )
mv "$STAGE/app.zip" "$OUT"
echo "Packaged $OUT"
