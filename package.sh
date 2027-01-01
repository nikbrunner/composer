#!/bin/sh
set -eu
cd "$(dirname "$0")"

cargo build --release --locked --target-dir target
app=${2:-target/release/Draft.app}
mkdir -p "$app/Contents/MacOS"
cp target/release/draft "$app/Contents/MacOS/draft"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>draft</string>
    <key>CFBundleIdentifier</key><string>com.nikbrunner.Draft</string>
    <key>CFBundleName</key><string>Draft</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSBackgroundOnly</key><true/>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign "${1--}" "$app"
codesign --verify --strict "$app"
printf '%s\n' "$app"
