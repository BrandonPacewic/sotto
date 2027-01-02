#!/bin/sh
# Builds dist/Sotto.AppImage, on Linux. Needs mksquashfs, and runs on the oldest system that Sotto
# is for: it works with the C library of that one and newer.
set -eu
cd "$(dirname "$0")/../.."
cargo build --locked --release
arch=$(uname -m)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/app"
mkdir -p "$app/usr/lib"
cp "${CARGO_TARGET_DIR:-target}/release/sotto" "$app/AppRun"
cp packaging/linux/app.sotto.Sotto.desktop packaging/linux/app.sotto.Sotto.png "$app/"
ln -s app.sotto.Sotto.png "$app/.DirIcon"
# Soloist needs it, and not every system has it
cp -L "$(cc -print-file-name=libatomic.so.1)" "$app/usr/lib/"

# What starts an AppImage, pinned to one release
runtime=20251108
case "$arch" in
x86_64) sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
aarch64) sum=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
esac
curl -fsSL -o "$stage/runtime" \
	"https://github.com/AppImage/type2-runtime/releases/download/$runtime/runtime-$arch"
echo "$sum  $stage/runtime" | sha256sum -c --quiet
# Small blocks: what unpacks them as Sotto runs keeps many at hand
mksquashfs "$app" "$stage/files" -quiet -no-progress -root-owned -noappend \
	-comp zstd -Xcompression-level 22 -b 16K
mkdir -p dist
cat "$stage/runtime" "$stage/files" >dist/Sotto.AppImage
chmod +x dist/Sotto.AppImage
echo dist/Sotto.AppImage
