#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

[ "$(uname -s)" = Darwin ] || { echo 'The resident test needs macOS.' >&2; exit 1; }
sh src/check-nvim.sh

cargo build --locked --release --features resident-test --target-dir target/resident
run=$(mktemp -d "$PWD/target/resident/run.XXXXXXXX")
trap 'rm -rf "$run"' EXIT
trap 'exit 1' HUP INT TERM

app=$run/ComposerFixture.app
binary=$app/Contents/MacOS/ComposerFixture
mkdir -p "$app/Contents/MacOS"
cp target/resident/release/composer "$binary"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>ComposerFixture</string>
    <key>CFBundleIdentifier</key><string>com.nikbrunner.ComposerFixture</string>
    <key>CFBundleName</key><string>ComposerFixture</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
codesign --verify --strict -R='identifier "com.nikbrunner.ComposerFixture"' "$app"
swiftc -O tests/resident.swift -o "$run/runner"
"$run/runner" "$binary"
