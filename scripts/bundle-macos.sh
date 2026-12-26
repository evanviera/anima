#!/bin/bash
# Puts the Intel and Apple Silicon builds into one Anima.app, zipped into the
# folder given as the argument.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?usage: $0 FOLDER}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
work=$(mktemp -d)
app=$work/Anima.app/Contents
mkdir -p "$app/MacOS" "$out"
lipo -create -output "$app/MacOS/anima" target/{x86_64,aarch64}-apple-darwin/release/anima
cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Anima</string>
  <key>CFBundleIdentifier</key><string>app.anima.Anima</string>
  <key>CFBundleExecutable</key><string>anima</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Anima records your voice into the film when you press the record button.</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$work/Anima.app"
ditto -c -k --keepParent "$work/Anima.app" "$out/Anima.zip"
