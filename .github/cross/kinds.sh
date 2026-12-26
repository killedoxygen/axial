#!/bin/bash
# The launcher of each kind installs and prepares the game once. Then their games take turns.
set -eu
python=$(command -v python || command -v python3)
if [ "$MODE" = seeds ]; then exec "$python" -B .github/cross/seeds.py; fi
# An installation can stop on a hosted machine. It gets a second chance in an empty folder.
for kind in $KINDS; do KIND=$kind "$python" -B .github/cross/run.py "$GAME" || { rm -rf "$RUNNER_TEMP/Lab/$kind"; KIND=$kind "$python" -B .github/cross/run.py "$GAME"; }; done
# Only which parts of the game a preparation changes.
[ "$MODE" = parts ] || "$python" -B .github/cross/play.py
