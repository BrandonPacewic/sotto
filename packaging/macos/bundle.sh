#!/bin/sh
# Builds dist/Sotto.app. Signed for this computer only; to hand it to others, sign and notarize it.
set -eu
cd "$(dirname "$0")/../.."
profile=${1:-release}
if [ "$profile" = release ]; then cargo build --locked --release --bin sotto; else cargo build --bin sotto; fi
app=dist/Sotto.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/sotto" "$app/Contents/MacOS/"
cp packaging/macos/Info.plist "$app/Contents/"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
[ -f packaging/macos/Sotto.icns ] && cp packaging/macos/Sotto.icns "$app/Contents/Resources/"
codesign --force --sign - "$app"
echo "$app"
