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
    "asm-util": "c5ebbbeaf68126af094b42fa4800f59bc4413abd02d95b9aefad722cd257e207",
    "asm-analysis": "6260bffc8ec008dd1b713702c7994e2c94d188a3da5bef9e87278a16df6a7522",
    "asm-tree": "0f3555096b720b820bbacab0b515589bee0200bee099bda14c561738ae837ba1",
    "asm-commons": "c2319e014ce7199f2b7f7d56d6bb991863168c3f4b6cd6c9f542a4937ef7ef88",
    "gson": "dd0ce1b55a3ed2080cb70f9c655850cda86c206862310009dcb5e5c95265a5e0",
}


APIS = {
    "modlauncher": (
        "cpw/mods/modlauncher/10.0.9/modlauncher-10.0.9.jar",
        "a9b3dcde1434d02702a251ef1d0671dbc90250b349778e1c27151d86c2a4aa81",
    ),
    "mixin": (
        "org/spongepowered/mixin/0.8.5/mixin-0.8.5.jar",
        "ca15a907e4d1f6b38cefed51d7df96a83347dcfb0bc8ced53111519e991d887d",
    ),
}


FANCY = (
    "https://maven.neoforged.net/releases/net/neoforged/fancymodloader/loader/10.0.36/loader-10.0.36.jar",
    "5711bb95b45b421ada6e5f0f4600ac441c3509446178da5de927135f8bd6b0c9",
)


WRAPPER = (
    "https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar",
    "57f402b626d16cc2705bf2a37add7adbb074f0ca3b3102fa6e23aa303dae682f",
)


KNOT = (
    "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar",
    "d0c5a082e07410aaff9de7ab196aa6b4236002870f9ba3ad5c1260fcce5110ad",
)


def dependency(name, url, expected):
    folder = LAB / "asm"
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / (name + ".jar")
    if not path.exists():
        with urllib.request.urlopen(url, timeout=30) as source:
            data = source.read(2 << 20)
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"Unverified download: {name}")
        with path.open("xb") as target:
            target.write(data)
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise ValueError(f"Unexpected dependency: {name}")
    return str(path)


def loader_apis():
    for name, (artifact, expected) in APIS.items():
        yield dependency(name, "https://maven.neoforged.net/releases/" + artifact, expected)
    yield dependency("launchwrapper", *WRAPPER)
    yield dependency("fancymodloader", *FANCY)


def tool(name):
    if home := os.getenv("JAVA_HOME"):
        return str(Path(home) / "bin" / (name + ".exe" if os.name == "nt" else name))
    return name


def dependencies():
    for artifact, version, expected in [
        ("mapping-io", "0.7.1", "1419e8ee795ca3cf86f707a6a2f10e613257e9c1ce91a1101602c07b7cff7a48"),
        ("tiny-remapper", "0.11.2", "37c15670db5da17e6ffccc3fced1456e17c654d37878d1f85a4eef4bda220536"),
    ]:
        url = f"https://maven.fabricmc.net/net/fabricmc/{artifact}/{version}/{artifact}-{version}.jar"
        yield dependency(artifact, url, expected)
    for artifact, expected in PINS.items():
        group, version = (
            ("com/google/code/gson", "2.13.2")
            if artifact == "gson"
            else ("org/ow2/asm", "9.9.1")
        )
        url = f"https://repo.maven.apache.org/maven2/{group}/{artifact}/{version}/{artifact}-{version}.jar"
        yield dependency(artifact, url, expected)


def entry(name):
    info = ZipInfo(name)
    info.create_system = 3
    return info


def build(libs, test):
    with tempfile.TemporaryDirectory(dir=LAB) as tmp:
        classes = Path(tmp) / "classes"

        def compile_sources(folder, release, output, cp, files=None):
            subprocess.run(
                [
                    tool("javac"),
                    "-proc:none",
                    "-Xlint:-options",
                    "-g:none",
                    "-encoding",
                    "UTF-8",
                    "--release",
                    str(release),
                    "-cp",
                    os.pathsep.join(cp),
                    "-d",
                    str(output),
                    *sorted(files or (ROOT / folder).glob("*.java"), key=lambda p: p.name),
                ],
                check=True,
            )

        compile_sources("support", 8, classes, libs)
        compile_sources("watch", 8, classes, libs)
        compile_sources("compiler", 17, classes, [*libs, str(classes)])
        adapters = classes / "adapters"
        plugin, processor = ROOT / "link/LaunchPlugin.java", ROOT / "link/Processor.java"
        shared = [p for p in plugin.parent.glob("*.java") if p not in (plugin, processor)]
        api = [*libs, *loader_apis(), str(classes)]
        compile_sources("link", 8, adapters, api, shared)
        compile_sources("link", 16, adapters, [*api, str(adapters)], [plugin])
        compile_sources("link", 21, adapters, [*api, str(adapters)], [processor])
        layers = ROOT / "load/Layers.java"
        shared = [p for p in layers.parent.glob("*.java") if p != layers]
        compile_sources("load", 8, classes, api, shared)
        compile_sources("load", 16, classes, [*api, str(classes)], [layers])
        compile_sources("template", 17, classes / "templates", [str(classes)])
        jar = Path(tmp) / "compiler.jar"
        with ZipFile(jar, "w") as archive:
            archive.writestr(
                entry("META-INF/MANIFEST.MF"),
                b"Manifest-Version: 1.0\r\nMain-Class: axial.Compiler\r\n\r\n",
            )
            for lib in libs:
                with ZipFile(lib) as source:
                    for name in sorted(source.namelist()):
                        if (
                            name.endswith(".class")
                            and not name.startswith("META-INF/")
                            and name != "module-info.class"
                        ):
                            archive.writestr(entry(name), source.read(name))
            # Windows paths compare case-insensitively. The archive order is pinned.
            for file in sorted(classes.rglob("*.class"), key=lambda p: p.parts):
                if file == classes / "com/mojang/text2speech/Narrator.class":
                    continue
                archive.writestr(
                    entry(file.relative_to(classes).as_posix()), file.read_bytes()
                )
        if test:
            tests = Path(tmp) / "tests"
            cp = [
                str(jar),
                str(classes / "adapters"),
                str(classes),
                *loader_apis(),
                dependency("fabric-loader", *KNOT),
            ]
            compile_sources("test", 17, tests, cp)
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
        choices=["bundle", "build", "test", "inspect", "compile", "verify"],
        default="test",
    )
    parser.add_argument("options", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    jar = LAB / "compiler.jar"
    if args.command in ("build", "test", "bundle"):
        build(list(dependencies()), args.command != "build")
        if args.command == "bundle":
            expected = (ROOT / "compiler.sha256").read_text().strip()
            if hashlib.sha256(jar.read_bytes()).hexdigest() != expected:
                raise ValueError("Compiler bundle differs from the release pin")
            print(jar)
    else:
        sources = [
            ROOT / "build.py",
            *ROOT.glob("compiler/*.java"),
            *ROOT.glob("template/*.java"),
            *ROOT.glob("link/*.java"),
            *ROOT.glob("load/*.java"),
            *ROOT.glob("support/*.java"),
            *ROOT.glob("watch/*.java"),
        ]
        if not jar.exists() or any(
            p.stat().st_mtime_ns > jar.stat().st_mtime_ns for p in sources
        ):
            build(list(dependencies()), False)
        result = subprocess.run(
            [
                tool("java"),
                "-Xmx1536m",
                "-jar",
                str(jar),
                args.command,
                *args.options,
            ],
            check=False,
        )
        raise SystemExit(result.returncode)
