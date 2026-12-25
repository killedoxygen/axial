#!/bin/bash
# The launcher of each kind installs and prepares the game once. Then their games take turns.
set -eu
python=$(command -v python || command -v python3)
if [ "$MODE" = seeds ]; then exec "$python" -B .github/cross/seeds.py; fi
for kind in $KINDS; do KIND=$kind "$python" -B .github/cross/run.py "$GAME"; done
"$python" -B .github/cross/play.py
