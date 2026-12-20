"""Balanced order for repeated timings. Run profilers separately after timing."""

import argparse
import json
import subprocess
import sys
from pathlib import Path

from play import LAB, digest, require

PROFILES = ["v26", "v21", "fabric", "neoforge", "fabric-plus", "neoforge-plus", "small"]
ARMS = ["stock", "deflated", "signed", "stored", "overlay", "native"]


def launch(name, profile, mode, *, source=None, warm=None, arm="stock", jfr=False):
    trial = LAB / "runs" / name
    cmd = [
        sys.executable,
        "-B",
        str(Path(__file__).with_name("play.py")),
        "v26" if profile == "small" else profile,
        mode,
        name,
        "--arm",
        arm,
    ]
    if warm:
        cmd.extend(["--warm", warm])
    if source:
        cmd.extend(["--source", source])
    if profile == "small":
        cmd.append("--small")
    if jfr:
        cmd.append("--jfr")
    if args.resume and (trial / "result.json").exists():
        record = json.loads((trial / "result.json").read_text())
        inputs = json.loads((trial / "inputs.json").read_text())
        require(inputs["driver"] == digest(LAB / "driver.jar"), "driver changed")
        require(
            (
                record["name"],
                record["profile"],
                record["mode"],
                record["arm"],
                record["warm"],
                record["source"],
                record["small"],
                record["jfr"],
            )
            == (name, cmd[3], mode, arm, warm, source, profile == "small", jfr),
            "trial mismatch",
        )
        return
    print("Starting", name, flush=True)
    subprocess.run(cmd, check=True)


def timed(profile, mode, index, arm="stock", jfr=False):
    name = f"{profile}-{arm}-{mode}-{index}"
    source = None
    if mode == "world":
        source = args.seed26 if profile in ("v26", "small") else args.seed21
    launch(name, profile, mode, warm=profile + "-cold", source=source, arm=arm, jfr=jfr)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("part", choices=["cold", "menu", "world", "reopen", "profile"])
    parser.add_argument("--seed26", default="terrain26")
    parser.add_argument("--seed21", default="terrain21")
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--only", choices=PROFILES, nargs="+", default=PROFILES)
    args = parser.parse_args()
    if args.part == "cold":
        for profile in args.only:
            launch(profile + "-cold", profile, "menu")
    elif args.part == "reopen":
        for profile in args.only:
            # Always reopen with the original client or the original loader and mod set.
            for arm in ARMS if profile == "small" else ["stock"]:
                launch(
                    f"{profile}-{arm}-reopen",
                    profile,
                    "reopen",
                    warm=profile + "-cold",
                    source=f"{profile}-{arm}-world-2",
                )
    elif args.part == "profile":
        for profile in args.only:
            if profile == "small":
                for arm in ("stock", "signed", "deflated"):
                    timed(profile, "menu", "jfr", arm=arm, jfr=True)
                continue
            if profile not in ("v26", "v21", "fabric", "neoforge"):
                continue
            for mode in ("menu", "world"):
                timed(profile, mode, "jfr", jfr=True)
    else:
        for i in (1, 2):
            for profile in args.only[:: 1 if i == 1 else -1]:
                arms = ARMS if profile == "small" else ["stock"]
                for arm in arms[:: 1 if i == 1 else -1]:
                    timed(profile, args.part, i, arm)
