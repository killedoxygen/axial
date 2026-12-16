"""Reuse compiled Linux programs on exact build inputs. Never reuse test outcomes."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

root = Path.cwd()
cache = root / ".cache/verification"
job = os.environ["GITHUB_JOB"]
args = os.environ.get("TEST_PACKAGES", "").split()
cargo = ["node", "scripts/cargo-target.mjs", "run", "--", "cargo"]


def output(name, value):
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        print(f"{name}={value}", file=out)


def key():
    # Keep paths and mode bits in the identity, including fixtures used by include_str!.
    paths = [".", ":!docs", ":!.vscode"]
    if job != "workspace":
        paths.append(":!frontend")
    digest = hashlib.sha256(subprocess.check_output(["git", "ls-files", "-s", "-z", "--", *paths]))
    for item in [job, str(root), os.environ["ImageOS"], os.environ["ImageVersion"], *args]:
        digest.update(item.encode() + b"\0")
    if job == "workspace":
        digest.update((root / "frontend/dist/generation.json").read_bytes())
        # Only stage additional shared libraries the stock runner does not provide.
        listing = subprocess.check_output(["ldconfig", "-p"], text=True)
        Path(os.environ["RUNNER_TEMP"], "base-libraries").write_text(listing)
    output("key", f"linux-{job}-{digest.hexdigest()}")


def stage_libraries(binary):
    base = Path(os.environ["RUNNER_TEMP"], "base-libraries").read_text()
    existing = {line.split()[0] for line in base.splitlines() if " => " in line}
    linked = subprocess.check_output(["ldd", binary], text=True)
    for name, path in re.findall(r"^\s*(\S+) => (/\S+)", linked, re.M):
        if name not in existing:
            shutil.copyfile(path, cache / "lib" / name)


def stage():
    if job == "wire-contracts":
        programs = [(root, root / "target/debug/examples/export_contracts")]
    else:
        test = [*cargo, "test", "--locked", *args]
        # Rustdoc owns its own harness. A nonempty or unknown inventory needs Cargo every time.
        docs = subprocess.check_output([*test, "--doc", "--", "--list"], text=True)
        inventory = [line for line in docs.splitlines() if line.strip()]
        if not inventory or any(line != "0 tests, 0 benchmarks" for line in inventory):
            print("Keeping doctests under Cargo")
            return
        artifacts = subprocess.check_output(
            [*test, "--no-run", "--message-format=json-render-diagnostics"], text=True
        )
        programs = []
        for line in artifacts.splitlines():
            item = json.loads(line)
            if item["reason"] != "compiler-artifact" or not item["profile"]["test"]:
                continue
            if not item["executable"] or item["target"]["kind"] not in (["lib"], ["bin"]):
                print("Keeping custom and integration targets under Cargo")
                return
            programs.append((Path(item["manifest_path"]).parent, Path(item["executable"])))
    if not programs:
        return
    (cache / "lib").mkdir(parents=True)
    manifest = []
    for cwd, binary in programs:
        if job == "workspace":
            stage_libraries(binary)
        shutil.copy2(binary, cache / binary.name)
        manifest.append([str(cwd.relative_to(root)), binary.name])
    (cache / "programs.json").write_text(json.dumps(manifest))
    output("ready", "true")


def execute():
    programs = json.loads((cache / "programs.json").read_text())
    if not programs:
        raise ValueError("empty program inventory")
    for cwd, name in programs:
        print(f"Running {name} in {cwd}", flush=True)
        command = [cache / name]
        if job == "wire-contracts":
            command.append("--check")
        env = os.environ.copy()
        if job == "workspace":
            env["LD_LIBRARY_PATH"] = str(cache / "lib")
        subprocess.run(command, cwd=root / cwd, env=env, check=True)


if __name__ == "__main__":
    {"key": key, "stage": stage, "execute": execute}[sys.argv[1]]()
