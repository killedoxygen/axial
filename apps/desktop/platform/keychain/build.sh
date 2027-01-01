#!/bin/bash
# Builds axial-keychain (Swift 6.3.1, macOS 26.4 SDK) to compare with the one in
# this folder. A different CDHash loses access to the stored key, so it needs a
# migration. Release builds copy the file as it is.
set -euo pipefail
out="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for target in arm64-apple-macos11.0 x86_64-apple-macos10.15; do
  xcrun swiftc -Osize -whole-module-optimization -target "$target" -module-name Keychain Keychain.swift -o "$work/${target%%-*}"
done
xcrun lipo -create "$work/arm64" "$work/x86_64" -output "$out"
codesign --force -s - --identifier com.killedoxygen.axial.keychain --options runtime "$out"
