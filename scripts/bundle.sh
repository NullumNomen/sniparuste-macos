#!/bin/sh
# Builds dist/Sniparuste.app. With the certificate from certificate.sh it is
# signed with that, else ad hoc.
set -eu
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --release --locked
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/Sniparuste.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/sniparuste "$app/Contents/MacOS/"
cp assets/app.icns "$app/Contents/Resources/"
cp LICENSE "$app/Contents/Resources/"
sed "s/VERSION/$version/" assets/Info.plist > "$app/Contents/Info.plist"
dir="$HOME/Library/Application Support/Sniparuste-signing"
chain="$dir/signing.keychain-db"
if [ -e "$chain" ]; then
    security unlock-keychain -p "$(cat "$dir/password")" "$chain"
    id=$(security find-identity -p codesigning "$chain" | sed -n 's/^ *1) \([0-9A-F]*\) .*/\1/p' | head -1)
    codesign --force --options runtime --keychain "$chain" --sign "$id" "$app"
else
    codesign --force --options runtime --sign - "$app"
fi
codesign --verify --strict "$app"
echo "$app $version"
