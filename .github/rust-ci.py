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
job = os.environ.get("TEST_SUITE", os.environ["GITHUB_JOB"])
args = os.environ.get("TEST_PACKAGES", "").split()


def output(name, value):
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        print(f"{name}={value}", file=out)


def key():
    # Keep paths and mode bits in the identity, including fixtures used by include_str!.
    paths = [".", ":!docs", ":!.vscode"]
    if job != "workspace":
        paths.extend([":!frontend", ":!apps/*/src/**"])
    if job == "libraries":
        paths.extend([":!core/app/src", ":!core/app/examples"])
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
        # Cargo emits the compiler inventory before running the native test harnesses.
        log = Path(os.environ["RUNNER_TEMP"], "application-tests.log").read_text(errors="replace")
        artifacts, finished, tests = log.partition('{"reason":"build-finished","success":true}')
        if not finished:
            return
        # Rustdoc has its own harness. Keep any nonempty or unknown inventory under Cargo.
        docs = re.split(r"(?m)^ +Doc-tests \S+$", tests)[1:]
        if not docs or any(not re.fullmatch(
            r"\s*running 0 tests\s+test result: ok\. 0 passed; 0 failed; 0 ignored; "
            r"0 measured; 0 filtered out; finished in [0-9.]+s\s*", doc
        ) for doc in docs):
            print("Keeping doctests under Cargo")
            return
        programs = []
        for line in artifacts.splitlines():
            if not line.startswith('{"reason":"compiler-artifact"'):
                continue
            item = json.loads(line)
            if not item["profile"]["test"]:
                continue
            if not item["executable"] or item["target"]["kind"] not in (["lib"], ["bin"]):
                print("Keeping custom and integration targets under Cargo")
                return
            programs.append((Path(item["manifest_path"]).parent, Path(item["executable"])))
        if len(programs) != tests.count("     Running unittests "):
            print("Keeping unmatched test inventory under Cargo")
            return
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


def partition(binary, cwd):
    total = int(os.environ.get("PARTITIONS", 1))
    if total == 1:
        return [binary]
    index = int(os.environ["PARTITION"])
    listing = subprocess.check_output([binary, "--list", "--format", "terse"], cwd=cwd, text=True)
    names = []
    for line in listing.splitlines():
        name, _, kind = line.rpartition(": ")
        if not name or kind not in ("test", "benchmark"):
            raise ValueError(f"unrecognized libtest entry: {line}")
        names.append(name)
    if not 0 <= index < total or len(names) != len(set(names)):
        raise ValueError("invalid test partition")
    selected = sorted(names)[index::total]
    print(f"Partition {index + 1}/{total} selected {len(selected)} of {len(names)}", flush=True)
    return [binary, "--exact", *selected] if selected else []


def execute():
    programs = json.loads((cache / "programs.json").read_text())
    if not programs:
        raise ValueError("empty program inventory")
    for cwd, name in programs:
        print(f"Running {name} in {cwd}", flush=True)
        binary = cache / name
        command = [binary, "--check"] if job == "wire-contracts" else partition(binary, root / cwd)
        if not command:
            continue
        env = os.environ.copy()
        if job == "workspace":
            env["LD_LIBRARY_PATH"] = str(cache / "lib")
        subprocess.run(command, cwd=root / cwd, env=env, check=True)


if __name__ == "__main__":
    {"key": key, "stage": stage, "execute": execute}[sys.argv[1]]()
