"""Compare registry and gameplay results using caller-provided verified archives and JVM."""

import argparse
import hashlib
import json
import os
import subprocess
from pathlib import Path
from zipfile import ZipFile

from build import LAB, ROOT, tool


def prepare(request, output):
    output.mkdir()
    cp = str(LAB / "compiler.jar")
    probe = output / "probe"
    subprocess.run(
        [
            tool("javac"), "-proc:none", "--release", "17", "-cp", cp, "-d", probe,
            *sorted((ROOT / "proof").glob("*.java")),
        ],
        check=True,
    )

    def compiler(*args):
        subprocess.run(
            [tool("java"), "-Xmx1536m", "-cp", cp, "axial.Compiler", *args], check=True
        )

    first, second = output / "first", output / "second"
    for dest in (first, second):
        compiler("compile", request, dest)
    compiler("verify", request, first)
    a, b = (path / "manifest.json" for path in (first, second))
    if a.read_bytes() != b.read_bytes():
        raise ValueError("Non-deterministic manifest")
    manifest = json.loads(a.read_bytes())
    if not any(entry["owner"] == "state_construction" for entry in manifest["emitted"].values()):
        raise ValueError("State construction refused")
    for owner, entry in manifest["emitted"].items():
        name = "classes/" + owner + ".class"
        data = (first / name).read_bytes()
        if (
            data != (second / name).read_bytes()
            or hashlib.sha256(data).hexdigest() != entry["sha256"]
        ):
            raise ValueError("Non-deterministic class")
        target = 17 if entry["owner"] == "runtime" else manifest["javaTarget"]
        if int.from_bytes(data[6:8], "big") != 44 + target or b"schema/" in data:
            raise ValueError("Bad class version or unresolved symbol")
    with (output / "names.properties").open("xb") as file:
        subprocess.run(
            [
                tool("java"),
                "-Xmx1536m",
                "-cp",
                os.pathsep.join([str(probe), cp]),
                "axial.Symbols",
                request,
            ],
            stdout=file,
            check=True,
        )


def fixture(source, target, classes):
    """Assemble a disposable test fixture. Never write into or mix packages with the original."""
    replaced = set()
    with ZipFile(source) as jar, ZipFile(target, "x") as trial:
        for item in jar.infolist():
            name = item.filename
            if name.upper().startswith("META-INF/") and name.upper().endswith(
                (".RSA", ".DSA", ".EC", ".SF")
            ):
                continue
            if name in classes:
                trial.writestr(item, classes[name])
                replaced.add(name)
            else:
                trial.writestr(item, jar.read(item))
        for name in sorted(classes.keys() - replaced):
            if name.startswith("axial/runtime/"):
                trial.writestr(name, classes[name])
                replaced.add(name)
    if replaced != classes.keys():
        raise ValueError("Class missing from fixture")


def compare(output, launch):
    results = []
    for arm in ("stock", "linked"):
        work = output / arm
        work.mkdir()
        (work / "names.properties").write_bytes(
            (output / "names.properties").read_bytes()
        )
        launch(work, arm == "linked")
        results.append(
            tuple((work / name).read_bytes() for name in ("registry.txt", "geometry.txt", "gameplay.txt"))
        )
        print(arm, *(data.decode().strip() for data in results[-1]), flush=True)
    if results[0] != results[1]:
        raise ValueError("Registry, geometry or gameplay mismatch")


def offline(request, output, java, sections):
    config = json.loads(request.read_bytes())
    if config["patches"]:
        raise ValueError(
            "Patched clients require their loader's registry initialization"
        )
    original = request.parent / config["client"]["path"]
    probe = output / "probe"
    root = output / "first/classes"
    trial = output / "trial.jar"
    fixture(
        original,
        trial,
        {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*.class")},
    )
    libs = [request.parent / spec["path"] for spec in config["libraries"]]

    def launch(work, linked):
        if sections is not None:
            (work / "sections.nbt").write_bytes(sections)
        cp = os.pathsep.join(map(str, [probe, trial if linked else original, *libs]))
        with (work / "probe.log").open("xb") as log:
            subprocess.run(
                [
                    java,
                    "-Xverify:all",
                    "-Xmx1536m",
                    "-XX:ActiveProcessorCount=2",
                    f"-Dtarget={config['java']}",
                    f"-Dlinked={str(linked).lower()}",
                    "-cp",
                    cp,
                    "proof.Registry",
                ],
                cwd=work,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=True,
                timeout=120,
            )

    try:
        compare(output, launch)
    finally:
        trial.unlink()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("request", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument(
        "--java",
        type=Path,
        help="run standalone registry comparison with this target JVM",
    )
    parser.add_argument("--sections", type=Path, help="uncompressed NBT block_states compounds for traversal")
    args = parser.parse_args()
    sections = None
    if args.sections:
        if not args.java:
            parser.error("--sections requires --java")
        with args.sections.open("rb") as source:
            sections = source.read(2**20 + 1)
        if not 0 < len(sections) <= 2**20:
            parser.error("Expected up to 1 MiB of local section fixtures")
    prepare(args.request.resolve(), args.output.resolve())
    if args.java:
        offline(args.request.resolve(), args.output.resolve(), args.java.resolve(), sections)
