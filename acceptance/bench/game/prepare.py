"""Build the local workload driver and byte-identical packaging controls."""

import argparse
import fcntl
import hashlib
import json
import subprocess
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

from play import CLIENTS, HERE, LAB, SOURCE, digest, require


def fetch():
    for line in (HERE / "mods.lock").read_text().splitlines():
        family, group, name, url, expected = line.split("\t")
        dest = LAB / "mods" / family / group / (name + ".jar")
        if not dest.exists():
            dest.parent.mkdir(parents=True, exist_ok=True)
            require(url.startswith("https://cdn.modrinth.com/"), "unknown source")
            subprocess.run(
                [
                    "curl",
                    "-fsSL",
                    "--retry",
                    "3",
                    "--max-time",
                    "60",
                    "--max-filesize",
                    "33554432",
                    "-A",
                    "Axial-local-acceptance/1.0",
                    url,
                    "-o",
                    dest,
                ],
                check=True,
            )
        require(digest(dest, "sha512") == expected, "mod changed " + name)


def compile_driver(java):
    with tempfile.TemporaryDirectory(dir=LAB) as tmp:
        classes = Path(tmp)
        subprocess.run(
            [
                java.with_name("javac"),
                "--release",
                "21",
                "-proc:none",
                "-d",
                classes,
                *sorted(HERE.glob("*.java")),
            ],
            check=True,
        )
        with ZipFile(LAB / "driver.jar", "w") as jar:
            for path in sorted(classes.rglob("*.class")):
                if path.name != "Entry.class":
                    jar.writestr(
                        ZipInfo(path.relative_to(classes).as_posix()), path.read_bytes()
                    )
        return (classes / "bench/Entry.class").read_bytes()


def package(client, arm, entry):
    # Every class and resource comes from the same verified local input.
    target = LAB / (arm + ".jar")
    expected = {}
    with ZipFile(client) as source, ZipFile(target, "x") as jar:
        for name in source.namelist():
            if arm == "split" and name != "net/minecraft/client/main/Main.class":
                continue
            if arm in ("overlay", "split"):
                if not name.startswith("net/minecraft/client/main/"):
                    continue
            elif arm != "signed" and name in (
                "META-INF/MANIFEST.MF",
                "META-INF/MOJANGCS.RSA",
                "META-INF/MOJANGCS.SF",
            ):
                continue
            data = source.read(name)
            expected[name] = hashlib.sha256(data).digest()
            jar.writestr(
                ZipInfo(name), data, ZIP_STORED if arm == "stored" else ZIP_DEFLATED
            )
        if arm in ("overlay", "split"):
            jar.writestr(ZipInfo("bench/Entry.class"), entry)
    with ZipFile(target) as jar:
        for name, sha in expected.items():
            require(
                hashlib.sha256(jar.read(name)).digest() == sha, "entry drift " + name
            )
    target.chmod(0o400)
    return target


def check(java, cp, arm, out):
    command = [java, "-Dbench.check=true", "-cp", cp, "bench.Entry"]
    result = subprocess.run(
        command,
        cwd=LAB,
        check=False,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    out.write(arm + "\n" + result.stdout)
    if arm == "split":
        require(
            result.returncode and "signer information does not match" in result.stdout,
            "unexpected refusal",
        )
    else:
        require(not result.returncode, "check failed " + arm)
        signed = arm == "signed"
        for cls in ("Main", "GameConfig", "Minecraft"):
            expected = signed or (arm == "overlay" and cls == "Minecraft")
            require(
                f"{cls} signed={str(expected).lower()} sealed=false" in result.stdout,
                "signer drift",
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--packages", action="store_true")
    parser.add_argument("--fetch", action="store_true")
    args = parser.parse_args()
    LAB.mkdir(parents=True, exist_ok=True)
    lock = (LAB / "lock").open("a")
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    conf = json.loads((SOURCE / "26.4.1.json").read_text())
    java = Path(conf["java"])
    if args.fetch:
        fetch()
    entry = compile_driver(java)
    if args.packages:
        libs, original = conf["cp"].rsplit(":", 1)
        require(digest(Path(original)) == CLIENTS["26.4.1"], "wrong input")
        with ZipFile(LAB / "entry.jar", "x") as check_jar:
            check_jar.writestr(ZipInfo("bench/Entry.class"), entry)
        with (LAB / "signers.txt").open("x") as out:
            for arm in ("split", "overlay", "signed", "stored", "deflated"):
                path = package(original, arm, entry)
                if arm in ("overlay", "split"):
                    cp = f"{path}:{libs}:{original}"
                else:
                    cp = f"{LAB}/entry.jar:{libs}:{path}"
                check(java, cp, arm, out)
