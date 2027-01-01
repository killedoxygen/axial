#!/usr/bin/env python3
"""A stand-in for Java and the game. The test puts ARCH and its own checks in front.

The game starts a second process that ignores SIGTERM and shares its pipes and
process group, so the test can see that Axial ends the whole tree.
"""

import os
import signal
import subprocess
import sys
import time

if "-version" in sys.argv:
    print(f"java.version = 17.0.12\nos.arch = {ARCH}", file=sys.stderr)
    sys.exit()

descendant = "--fixture-descendant" in sys.argv
if descendant:
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
print("Fixture process", os.getpid(), file=sys.stderr, flush=True)
if not descendant:
    subprocess.Popen([sys.executable, os.path.abspath(__file__), "--fixture-descendant"])
    print("LWJGL Version: fixture", flush=True)
    print("Fixture standard error", file=sys.stderr, flush=True)
time.sleep(30)
