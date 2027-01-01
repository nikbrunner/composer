#!/bin/sh
set -eu
cd "$(dirname "$0")"

cargo build --release --locked --target-dir target
app=${2:-target/release/Composer.app}
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/composer "$app/Contents/MacOS/composer"
xcrun actool assets/Composer.icon --compile "$app/Contents/Resources" \
    --platform macosx --minimum-deployment-target 11.0 --app-icon Composer \
    --output-partial-info-plist target/Composer-icon.plist --output-format human-readable-text
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>composer</string>
    <key>CFBundleIconFile</key><string>Composer</string>
    <key>CFBundleIconName</key><string>Composer</string>
    <key>CFBundleIdentifier</key><string>com.nikbrunner.Draft</string>
    <key>CFBundleName</key><string>Composer</string>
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
