#!/bin/bash
set -eu
openbox > /dev/null 2>&1 &
wm=$!
trap 'kill "$wm" || true; wait "$wm" || true' EXIT
export LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe
glxinfo -B
bash .github/cross/kinds.sh
