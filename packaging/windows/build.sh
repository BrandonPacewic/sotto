#!/bin/sh
# Builds dist/SottoSetup.exe. On Windows it runs in Git Bash and needs NSIS; elsewhere it needs
# cargo-zigbuild, zig and makensis.
set -eu
cd "$(dirname "$0")/../.."
mkdir -p dist
case "$(uname -s)" in
MINGW* | MSYS*)
	cargo build --locked --release
	cp -f target/release/sotto.exe dist/Sotto.exe
	PATH="$PATH:/c/Program Files (x86)/NSIS"
	;;
*)
	cargo zigbuild --locked --release --target x86_64-pc-windows-gnu --target-dir target/win
	cp -f target/win/x86_64-pc-windows-gnu/release/sotto.exe dist/Sotto.exe
	# makensis crashes on macOS without a UTF-8 locale
	export LC_ALL=en_US.UTF-8
	;;
esac
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
makensis -V2 "-DVERSION=$version" packaging/windows/installer.nsi
echo dist/SottoSetup.exe
