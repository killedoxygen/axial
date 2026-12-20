"""Paired registry proof through each pinned loader in a fresh test directory."""

import argparse
import json
import shutil
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile

from fixtures import (
    FIXTURES,
    LIBS,
    PROFILE,
    arguments,
    digest,
    extract_natives,
    fixture,
    require,
)
from play import OPTIONS, execute

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "runtime"))
import proof


def run(loader, request, output):
    version, java, jars, info = fixture(loader)
    config = json.loads(request.read_bytes())
    original = request.parent / config["client"]["path"]
    require(info["java"].split(".")[0] == str(config["java"]), "mismatched fixture JVM")
    for patch in config["patches"]:
        require(
            digest(request.parent / patch["path"]) == patch["sha256"], "changed patch"
        )
    proof.prepare(request, output)
    probe = output / "probe.jar"
    with ZipFile(probe, "x") as jar:
        for path in (output / "probe/proof").glob("*.class"):
            jar.write(path, "proof/" + path.name)
    root = output / "first/classes"
    classes = {
        p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*.class")
    }

    def launch(work, linked):
        for folder in ("mods", "home", "scratch"):
            (work / folder).mkdir()
        (work / "options.txt").write_text(OPTIONS)
        extract_natives(jars, work / "natives")
        vm, game = arguments(version, jars, work, None)
        require(digest(original) == config["client"]["sha256"], "changed client")
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            if loader in ("forge", "neoforge"):
                if linked:
                    # FML selects its own archive set. Redirect only its library lookup.
                    mirror = Path(tmp) / "libraries"
                    patch = request.parent / config["patches"][0]["path"]
                    for parent in [
                        original.parent,
                        *patch.parent.parent.parent.glob("*/" + patch.parent.name),
                    ]:
                        target = mirror / parent.relative_to(LIBS)
                        target.mkdir(parents=True)
                        for source in parent.glob("*.jar"):
                            if source == original:
                                proof.fixture(source, target / source.name, classes)
                            else:
                                shutil.copyfile(source, target / source.name)
                    vm[vm.index(f"-DlibraryDirectory={LIBS}")] = (
                        f"-DlibraryDirectory={mirror}"
                    )
            else:
                cache = ".fabric" if loader == "fabric" else ".cache/quilt_loader"
                target = (
                    work
                    / cache
                    / "remappedJars"
                    / f"minecraft-{info['minecraft']}-{info['release']}"
                )
                target.mkdir(parents=True)
                dest = target / "client-intermediary.jar"
                if linked:
                    proof.fixture(original, dest, classes)
                else:
                    shutil.copyfile(original, dest)

            vm[vm.index("-cp") + 1] += ":" + str(probe)
            vm.extend(
                [
                    "-Xverify:all",
                    "-Xmx2048m",
                    "-XX:ActiveProcessorCount=2",
                    f"-Djava.io.tmpdir={work / 'scratch'}",
                    f"-Duser.home={work / 'home'}",
                    f"-Dgame.main={info['main']}",
                    f"-Dtarget={config['java']}",
                    f"-Dlinked={str(linked).lower()}",
                ]
            )
            policy = """(version 1) (allow default)
                (deny network-outbound (remote ip "*:*")) (deny network-inbound (local ip "*:*"))
                (deny file-write* (subpath (param "PROFILE")) (subpath (param "NATIVES")))"""
            command = [
                "/usr/bin/sandbox-exec",
                "-D",
                f"PROFILE={PROFILE}",
                "-D",
                f"NATIVES={work / 'natives'}",
                "-p",
                policy,
                str(java),
                *vm,
                "proof.Registry",
                *game,
            ]
            env = {
                "HOME": str(work / "home"),
                "PATH": "/usr/bin:/bin",
                "TMPDIR": str(work / "scratch"),
                "LANG": "en_US.UTF-8",
            }
            execute(work, command, env, 0)
            require(
                b"ConcurrentModificationException"
                not in (work / "console.log").read_bytes(),
                "shutdown during resource reload",
            )

    proof.compare(output, launch)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("loader", choices=FIXTURES)
    parser.add_argument("request", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    run(args.loader, args.request.resolve(), args.output.resolve())
