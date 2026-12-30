#!/bin/sh
# Packs an app into a disk image, beside a link to Applications to drag it to.
# Usage: dmg.sh <app> <image>
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
ditto "$1" "$dir/$(basename "$1")"
ln -s /Applications "$dir/Applications"
hdiutil create -quiet -ov -fs HFS+ -format ULMO -volname Sniparuste -srcfolder "$dir" "$2"
hdiutil verify -quiet "$2"
