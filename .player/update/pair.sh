#!/usr/bin/env bash
# pair.sh <windows|linux> <output>
# Builds this checkout twice, as 0.0.1-rc.1 and 0.0.1-rc.2, the way release.yml does. The first asks
# https://localhost:8443 for updates and finds the second one there. The signing key and the
# certificate are made here, only fit this pair, and are never the real ones.
# Needs AXIAL_RUNTIME_COMPILER, cargo tauri and a built frontend/dist. Changes Cargo.toml and
# Cargo.lock, so use a checkout that can be thrown away.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$2
case $1 in
  windows) platform=windows-amd64 target=x86_64-pc-windows-msvc binary=axial-desktop.exe slot=axial-windows-x86_64 ;;
  linux) platform=linux-amd64 target=x86_64-unknown-linux-gnu binary=axial-desktop slot=axial-linux-x86_64 ;;
  *) echo "usage: pair.sh <windows|linux> <output>" >&2; exit 2 ;;
esac
mkdir -p "$out"/{old,feed,tls}
out=$(cd "$out" && pwd)
work=$(mktemp -d)
built=target/$target/release

cargo tauri signer generate --ci -p throwaway -w "$work/key" > /dev/null

cat > "$work/ca.cnf" <<'CNF'
[req]
distinguished_name = name
x509_extensions = ext
prompt = no
[name]
CN = Axial update test (throwaway)
[ext]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
CNF
cat > "$work/server.cnf" <<'CNF'
[req]
distinguished_name = name
prompt = no
[name]
CN = localhost
[ext]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:localhost
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid
CNF
openssl ecparam -name prime256v1 -genkey -noout -out "$work/ca.key"
openssl req -x509 -new -key "$work/ca.key" -sha256 -days 30 -config "$work/ca.cnf" -out "$out/tls/ca.crt"
openssl ecparam -name prime256v1 -genkey -noout -out "$out/tls/server.key"
openssl req -new -key "$out/tls/server.key" -config "$work/server.cnf" -out "$work/server.csr"
openssl x509 -req -in "$work/server.csr" -CA "$out/tls/ca.crt" -CAkey "$work/ca.key" -set_serial 1 -sha256 -days 30 \
  -extfile "$work/server.cnf" -extensions ext -out "$out/tls/server.crt"

cat > "$work/test.json" <<JSON
{
  "build": { "beforeBuildCommand": "" },
  "bundle": { "createUpdaterArtifacts": false },
  "plugins": { "updater": { "pubkey": "$(cat "$work/key.pub")", "endpoints": ["https://localhost:8443/latest.json"] } }
}
JSON

current=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
commit=$(git rev-parse HEAD)
for version in 0.0.1-rc.1 0.0.1-rc.2; do
  sed -i.before "s/^version = \"$current\"/version = \"$version\"/" Cargo.toml Cargo.lock
  current=$version
  rm -rf "$built/bundle"
  (cd apps/desktop && cargo tauri build --target "$target" --config "platform/tauri.$1.json" --config "$work/test.json" -- --locked)
  if grep -q 'updates\.axial\.run/latest' "$built/$binary"; then echo "this build still asks the real feed" >&2; exit 1; fi
  printf '{"schema":"axial.source.v1","app_id":"com.killedoxygen.axial","version":"%s","tag":"v%s","source_sha":"%s"}\n' \
    "$version" "$version" "$commit" > "$work/$version.json"
  TAURI_SIGNING_PRIVATE_KEY=$(cat "$work/key") TAURI_SIGNING_PRIVATE_KEY_PASSWORD=throwaway \
    node scripts/release/package.mjs --platform "$platform" --source "$work/$version.json" \
    --binary "$built/$binary" --bundle-root "$built/bundle" --output "$work/$version"
done

updater() { node -e 'console.log(require(process.argv[1]).files.find((file) => file.role === "updater").name)' "$1"; }
cp "$work/0.0.1-rc.1/$(updater "$work/0.0.1-rc.1/artifacts.json")" "$out/old/"
name=$(updater "$work/0.0.1-rc.2/artifacts.json")
cp "$work/0.0.1-rc.2/$name" "$out/feed/"
cat > "$out/feed/latest.json" <<JSON
{
  "version": "0.0.1-rc.2",
  "notes": "https://localhost:8443/notes",
  "notes_url": "https://localhost:8443/notes",
  "pub_date": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "platforms": { "$slot": { "signature": "$(cat "$work/0.0.1-rc.2/$name.sig")", "url": "https://localhost:8443/$name" } }
}
JSON
cp "$here/serve.mjs" "$out/"
rm -rf "$work"
