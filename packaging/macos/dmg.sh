#!/bin/sh
# Builds dist/Sotto.dmg: open it, drag Sotto to Applications.
# With SIGN="Developer ID Application: ..." and NOTARY=<notarytool profile>, other Macs open it
# without a warning.
set -eu
cd "$(dirname "$0")/../.."
packaging/macos/bundle.sh release >/dev/null
if [ -n "${SIGN:-}" ]; then
	codesign --force --options runtime --timestamp --sign "$SIGN" dist/Sotto.app
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp -R dist/Sotto.app "$stage/"
ln -s /Applications "$stage/Applications"
rm -f dist/Sotto.dmg
hdiutil create -quiet -volname Sotto -srcfolder "$stage" -fs HFS+ -format ULFO dist/Sotto.dmg
if [ -n "${SIGN:-}" ] && [ -n "${NOTARY:-}" ]; then
	codesign --timestamp --sign "$SIGN" dist/Sotto.dmg
	xcrun notarytool submit dist/Sotto.dmg --keychain-profile "$NOTARY" --wait
	xcrun stapler staple dist/Sotto.dmg
fi
echo dist/Sotto.dmg
