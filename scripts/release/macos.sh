#!/usr/bin/env bash
# Run from apps/desktop. Only this build gets the key of its temporary
# certificate. The separate Keychain program must stay the same to the byte
# across updates.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
helper=platform/keychain/axial-keychain
shasum -a 256 -c <<EOF
fc6ca4aaa289b5c489f40f799c8cfc8f934aeac4bedf562c900025844c70b810  $helper
5829b770caff9fbf688b6520c809a22bda5a49e577990ce71c474c4114ba65d8  updater.pub
EOF
case $(uname -m) in
  arm64) arch=aarch64; sha=d1a532150adaf90048260d76359261aa716abafc45c53c5dc18845029184334a ;;
  x86_64) arch=x86_64; sha=14ef11bedd51a8d95eafd767939ae96d5900e5a61511bef75bb21db6e7c74140 ;;
  *) exit 1 ;;
esac
tool="apple-codesign-0.29.0-$arch-apple-darwin"
curl -fsSL --retry 3 --max-time 120 "https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign/0.29.0/$tool.tar.gz" -o "$tmp/tool.tgz"
echo "$sha  $tmp/tool.tgz" | shasum -a 256 -c
tar -xzf "$tmp/tool.tgz" -C "$tmp" "$tool/rcodesign"

openssl="$(brew --prefix openssl@3)/bin/openssl"
"$openssl" req -x509 -newkey rsa:3072 -nodes -days 7300 -subj '/CN=Axial' -keyout "$tmp/key" -out "$tmp/cert" \
  -addext "basicConstraints=critical,CA:FALSE" -addext "extendedKeyUsage=critical,codeSigning" -addext "keyUsage=critical,digitalSignature"
digest=$("$openssl" x509 -in "$tmp/cert" -outform DER | shasum -a 256 | cut -d' ' -f1)
ticket="$tmp/axial-mac-$digest"
touch "$ticket"
cargo tauri signer sign "$ticket" >/dev/null
AXIAL_KEYCHAIN_TICKET=$(node - "$ticket.sig" <<'JS'
const [_,packet,msg,seal] = Buffer.from(require("fs").readFileSync(process.argv[2],"utf8"),"base64").toString().split("\n");
const [,time] = msg.match(/^trusted comment: timestamp:(\d+)\tfile:axial-mac-[0-9a-f]{64}$/);
console.log(time, Buffer.from(packet,"base64").subarray(10).toString("base64"), seal);
JS
)
function helper_hash() {
  codesign -dv --verbose=3 --arch "$1" "$helper" 2>&1 | sed -n 's/^CDHash=//p' | grep -Ex '[0-9a-f]{40}'
}
arm=$(helper_hash arm64)
intel=$(helper_hash x86_64)
export AXIAL_KEYCHAIN_TICKET AXIAL_KEYCHAIN_REQUIREMENT="cdhash H\"$arm\" or cdhash H\"$intel\""

release="../../target/$CANDIDATE_TARGET/release"
macos="$release/bundle/macos"
app="$macos/Axial.app"
portable="$release/bundle/portable"
(
  unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD TAURI_SIGNING_PRIVATE_KEY_PATH
  cargo tauri build --target "$CANDIDATE_TARGET" --config platform/tauri.macos.json \
    --config '{"bundle":{"createUpdaterArtifacts":false},"build":{"beforeBuildCommand":""}}' -- --locked
  mkdir -p "$portable"
  # A native launcher restarted by a translated parent can inherit its CPU
  # preference. So ship only one slice at each path, which keeps its CDHash.
  owners=("$tmp/axial-keychain")
  if [[ "$CANDIDATE_TARGET" == x86_64-apple-darwin ]]; then
    lipo "$helper" -thin x86_64 -output "$tmp/axial-keychain"
    lipo "$helper" -thin arm64 -output "$tmp/axial-keychain-arm64"
    owners+=("$tmp/axial-keychain-arm64")
  else
    lipo "$helper" -thin arm64 -output "$tmp/axial-keychain"
  fi
  install -m 755 "${owners[@]}" "$portable/"
  install -m 755 "${owners[@]}" "$app/Contents/MacOS/"
  sign=("$tmp/$tool/rcodesign" sign --pem-file "$tmp/key" --pem-file "$tmp/cert" --timestamp-url none --code-signature-flags runtime)
  "${sign[@]}" --binary-identifier com.killedoxygen.axial "$release/axial-desktop" "$portable/axial"
  "${sign[@]}" --entitlements-xml-file platform/entitlements.plist --exclude 'Contents/MacOS/axial-keychain*' "$app"
  for owner in "${owners[@]}"; do
    cmp "$owner" "$app/Contents/MacOS/${owner##*/}"
  done
  codesign --verify --deep --strict "$app"
  codesign --verify --strict "$portable/axial"
)
