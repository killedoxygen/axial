#!/bin/bash
# The launcher of each kind installs and prepares the game once. Then their starts take turns.
set -eu
python=$(command -v python || command -v python3)
# The two large sets start with the new launcher only, prepared and with its speedups turned off.
case "$GAME" in
  *+look|*+core) KIND=two "$python" -B .github/cross/run.py "$GAME"; "$python" -B .github/cross/study.py ;;
  *) KIND=one "$python" -B .github/cross/run.py "$GAME"; KIND=two "$python" -B .github/cross/run.py "$GAME"; KIND=three "$python" -B .github/cross/run.py "$GAME"; "$python" -B .github/cross/study.py ;;
esac
