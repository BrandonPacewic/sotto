#!/bin/sh
# Builds dist/SottoSetup.exe from macOS or Linux. Needs cargo-zigbuild, zig and makensis.
set -eu
cd "$(dirname "$0")/../.."
cargo zigbuild --release --target x86_64-pc-windows-gnu --target-dir target/win
mkdir -p dist
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cp -f target/win/x86_64-pc-windows-gnu/release/sotto.exe dist/Sotto.exe
# makensis crashes on macOS without a UTF-8 locale
LC_ALL=en_US.UTF-8 makensis -V2 -DVERSION="$version" packaging/windows/installer.nsi
echo dist/SottoSetup.exe
