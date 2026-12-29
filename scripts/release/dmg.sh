#!/usr/bin/env bash
# Rebuilds the macOS disk image with the first-open guide beside the app. Tauri cannot add files to the
# image, so this reruns the create-dmg script Tauri writes next to its own image, then replaces that image.
# That script asks Finder to arrange the window, which build machines can't do. The finished layout comes along instead.
# Usage: dmg.sh <bundle root>   (for example target/aarch64-apple-darwin/release/bundle)
set -euo pipefail

bundle=$(cd "$1" && pwd)
desktop=$(cd "$(dirname "$0")/../../apps/desktop" && pwd)
guide="If Axial won’t open.html"

apps=("$bundle"/macos/*.app)
images=("$bundle"/dmg/*.dmg)
if [[ ${#apps[@]} -ne 1 || ! -d ${apps[0]} || ${#images[@]} -ne 1 || ! -f ${images[0]} ]]; then
  echo "dmg.sh: expected one app in $bundle/macos and one disk image in $bundle/dmg" >&2
  exit 1
fi
app=$(basename "${apps[0]}")
image=${images[0]}

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
cp "$desktop/platform/install-guide.html" "$staging/$guide"
SetFile -a E "$staging/$guide" # hides .html
rm "$image"

cd "$bundle/macos"
"$bundle/dmg/bundle_dmg.sh" --skip-jenkins \
  --volname "${app%.app}" \
  --volicon "$desktop/icons/macos/icon.icns" \
  --background "$desktop/platform/dmg-background.tiff" \
  --app-drop-link 0 0 \
  --add-file "$guide" "$staging/$guide" 0 0 \
  --add-file .DS_Store "$desktop/platform/dmg-layout.DS_Store" 0 0 \
  "$image" "$app"
