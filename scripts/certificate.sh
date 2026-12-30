#!/bin/sh
# Makes a certificate for signing builds on this Mac, once. macOS ties the
# permissions of a program to its signature; without a fixed one, every build
# would lose them. It lives in a keychain of its own and is worth nothing
# elsewhere: other Macs do not trust it.
set -eu
dir="$HOME/Library/Application Support/Sniparuste-signing"
chain="$dir/signing.keychain-db"
[ -e "$chain" ] && exit 0
umask 077
mkdir -p "$dir"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
password=$(openssl rand -hex 16)
cat > "$tmp/c.cnf" <<END
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = Sniparuste local signing
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
END
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -config "$tmp/c.cnf" \
    -keyout "$tmp/k.pem" -out "$tmp/c.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$tmp/k.pem" -in "$tmp/c.pem" -out "$tmp/c.p12" -passout "pass:$password"
printf '%s' "$password" > "$dir/password"
security create-keychain -p "$password" "$chain"
security set-keychain-settings "$chain"
security import "$tmp/c.p12" -k "$chain" -P "$password" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$chain" >/dev/null
