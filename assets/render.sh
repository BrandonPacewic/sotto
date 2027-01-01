#!/bin/sh
# Renders assets/sotto.png: Sotto's own interface, with made-up music. macOS only.
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo '{"width":1240,"height":780,"volume":42000}' >"$tmp/settings.json"
SOTTO_DATA="$tmp" SOTTO_SHOT="$tmp/pixels" cargo run --release --features demo
swift assets/frame.swift "$tmp/pixels" assets/sotto.png
