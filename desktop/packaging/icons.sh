#!/usr/bin/env bash
# Пересборка после изменения SVG. Нужны librsvg2-bin и icoutils.
set -euo pipefail
cd "$(dirname "$0")/../assets"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for n in 16 24 32 48 64 128 256 1024; do
	rsvg-convert --width "$n" --height "$n" retriever.svg > "$tmp/$n.png"
done
cp "$tmp/32.png" tray.png
cp "$tmp/1024.png" retriever.png
icotool -c -o retriever.ico "$tmp"/{16,24,32,48,64,128}.png --raw="$tmp/256.png"
