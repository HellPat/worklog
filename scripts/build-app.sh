#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml
app="$PWD/spikes/gpui-recorder/target/Worklog.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/sensors"
mkdir -p "$app/Contents/Resources/licenses"
cp packaging/branding/Krumen.icns "$app/Contents/Resources/Krumen.icns"
cp licenses/opus-and-ogg.txt "$app/Contents/Resources/licenses/"
cp spikes/gpui-recorder/protocol/worklog-v1.openrpc.json "$app/Contents/Resources/sensors/"
cp spikes/gpui-recorder/target/release/team-up-gpui-spike "$app/Contents/MacOS/.worklog-new"
mv "$app/Contents/MacOS/.worklog-new" "$app/Contents/MacOS/worklog"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.hellpat.worklog</string>
<key>CFBundleName</key><string>Worklog</string>
<key>CFBundleDisplayName</key><string>Krumen</string>
<key>CFBundleIconFile</key><string>Krumen.icns</string>
<key>CFBundleExecutable</key><string>worklog</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>2</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSMicrophoneUsageDescription</key><string>Transcribe your voice locally and place it on your daily timeline.</string>
<key>NSAudioCaptureUsageDescription</key><string>Transcribe other speakers and audio playing on your Mac locally.</string>
</dict></plist>
PLIST
/usr/bin/codesign --force --sign - --identifier com.hellpat.worklog --requirements '=designated => identifier "com.hellpat.worklog";' "$app"
printf '%s\n' "$app"
