#!/bin/bash
# Each kind installs and prepares the game once and then starts it from the disk.
set -eu
python=$(command -v python || command -v python3)
for kind in $KINDS; do KIND=$kind COLD=3 "$python" -B .github/cross/run.py "$GAME"; done
