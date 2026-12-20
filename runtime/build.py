"""Build the offline compiler from a JDK and checksum-pinned Maven artifacts."""

import argparse
import hashlib
import os
import subprocess
import tempfile
import urllib.request
from pathlib import Path
from zipfile import ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent
LAB = ROOT.parent / ".run-logs/m2-compiler"
PINS = {
    "asm": "6f3828a215c920059a5efa2fb55c233d6c54ec5cadca99ce1b1bdd10077c7ddd",
    "asm-tree": "0f3555096b720b820bbacab0b515589bee0200bee099bda14c561738ae837ba1",
    "asm-commons": "c2319e014ce7199f2b7f7d56d6bb991863168c3f4b6cd6c9f542a4937ef7ef88",
    "gson": "dd0ce1b55a3ed2080cb70f9c655850cda86c206862310009dcb5e5c95265a5e0",
}


def tool(name):
    if home := os.getenv("JAVA_HOME"):
        return str(Path(home) / "bin" / name)
    return name


def dependencies():
    folder = LAB / "asm"
    folder.mkdir(parents=True, exist_ok=True)
    for artifact, expected in PINS.items():
        path = folder / (artifact + ".jar")
        if not path.exists():
            group, version = (
                ("com/google/code/gson", "2.13.2")
                if artifact == "gson"
                else ("org/ow2/asm", "9.9.1")
            )
            url = f"https://repo.maven.apache.org/maven2/{group}/{artifact}/{version}/{artifact}-{version}.jar"
            with urllib.request.urlopen(url, timeout=30) as source:
                data = source.read(1 << 20)
            if hashlib.sha256(data).hexdigest() != expected:
                raise ValueError(f"Unverified download: {artifact}")
            with path.open("xb") as target:
                target.write(data)
        if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            raise ValueError(f"Unexpected dependency: {artifact}")
        yield str(path)


def build(libs, test):
    with tempfile.TemporaryDirectory(dir=LAB) as tmp:
        classes = Path(tmp) / "classes"

        def compile_sources(folder, release, output, cp):
            subprocess.run(
                [
                    tool("javac"),
                    "-proc:none",
                    "-g:none",
                    "-encoding",
                    "UTF-8",
                    "--release",
                    str(release),
                    "-cp",
                    os.pathsep.join(cp),
                    "-d",
                    str(output),
                    *sorted((ROOT / folder).glob("*.java")),
                ],
                check=True,
            )

        compile_sources("compiler", 21, classes, libs)
        compile_sources("template", 17, classes / "templates", [tmp])
        jar = Path(tmp) / "compiler.jar"
        with ZipFile(jar, "w") as archive:
            for file in sorted(classes.rglob("*.class")):
                archive.writestr(
                    ZipInfo(file.relative_to(classes).as_posix()), file.read_bytes()
                )
        if test:
            tests = Path(tmp) / "tests"
            cp = [str(jar), *libs]
            compile_sources("test", 21, tests, cp)
            subprocess.run(
                [
                    tool("java"),
                    "-ea",
                    "-Xverify:all",
                    "-cp",
                    os.pathsep.join([str(tests), *cp]),
                    "axial.TestCompiler",
                    tmp,
                ],
                check=True,
            )
        jar.replace(LAB / "compiler.jar")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "command",
        nargs="?",
        choices=["build", "test", "inspect", "compile", "verify"],
        default="test",
    )
    parser.add_argument("options", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    libs = list(dependencies())
    jar = LAB / "compiler.jar"
    if args.command in ("build", "test"):
        build(libs, args.command == "test")
    else:
        sources = [
            ROOT / "build.py",
            *ROOT.glob("compiler/*.java"),
            *ROOT.glob("template/*.java"),
        ]
        if not jar.exists() or any(
            p.stat().st_mtime_ns > jar.stat().st_mtime_ns for p in sources
        ):
            build(libs, False)
        result = subprocess.run(
            [
                tool("java"),
                "-Xmx1536m",
                "-cp",
                os.pathsep.join([str(jar), *libs]),
                "axial.Compiler",
                args.command,
                *args.options,
            ],
            check=False,
        )
        raise SystemExit(result.returncode)
