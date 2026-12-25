"""Build the offline compiler from a JDK and checksum-pinned Maven artifacts."""

import argparse
import hashlib
import io
import os
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path
from zipfile import ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent
LAB = ROOT.parent / ".run-logs/m2-compiler"
CENTRAL = "https://repo.maven.apache.org/maven2/"
FABRIC = "https://maven.fabricmc.net/net/fabricmc/"
NEOFORGE = "https://maven.neoforged.net/releases/"

# What the compiler contains.
LIBRARIES = {
    FABRIC + "mapping-io/0.7.1/mapping-io-0.7.1.jar": "1419e8ee795ca3cf86f707a6a2f10e613257e9c1ce91a1101602c07b7cff7a48",
    FABRIC + "tiny-remapper/0.11.2/tiny-remapper-0.11.2.jar": "37c15670db5da17e6ffccc3fced1456e17c654d37878d1f85a4eef4bda220536",
    CENTRAL + "org/ow2/asm/asm/9.9.1/asm-9.9.1.jar": "6f3828a215c920059a5efa2fb55c233d6c54ec5cadca99ce1b1bdd10077c7ddd",
    CENTRAL + "org/ow2/asm/asm-util/9.9.1/asm-util-9.9.1.jar": "c5ebbbeaf68126af094b42fa4800f59bc4413abd02d95b9aefad722cd257e207",
    CENTRAL + "org/ow2/asm/asm-analysis/9.9.1/asm-analysis-9.9.1.jar": "6260bffc8ec008dd1b713702c7994e2c94d188a3da5bef9e87278a16df6a7522",
    CENTRAL + "org/ow2/asm/asm-tree/9.9.1/asm-tree-9.9.1.jar": "0f3555096b720b820bbacab0b515589bee0200bee099bda14c561738ae837ba1",
    CENTRAL + "org/ow2/asm/asm-commons/9.9.1/asm-commons-9.9.1.jar": "c2319e014ce7199f2b7f7d56d6bb991863168c3f4b6cd6c9f542a4937ef7ef88",
    CENTRAL + "com/google/code/gson/gson/2.13.2/gson-2.13.2.jar": "dd0ce1b55a3ed2080cb70f9c655850cda86c206862310009dcb5e5c95265a5e0",
}

# What the loader adapters compile against. A loader brings its own.
INTERFACES = {
    NEOFORGE + "cpw/mods/modlauncher/10.0.9/modlauncher-10.0.9.jar": "a9b3dcde1434d02702a251ef1d0671dbc90250b349778e1c27151d86c2a4aa81",
    NEOFORGE + "org/spongepowered/mixin/0.8.5/mixin-0.8.5.jar": "ca15a907e4d1f6b38cefed51d7df96a83347dcfb0bc8ced53111519e991d887d",
    NEOFORGE + "net/neoforged/fancymodloader/loader/10.0.36/loader-10.0.36.jar": "5711bb95b45b421ada6e5f0f4600ac441c3509446178da5de927135f8bd6b0c9",
    "https://libraries.minecraft.net/net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar": "57f402b626d16cc2705bf2a37add7adbb074f0ca3b3102fa6e23aa303dae682f",
}

TESTED = {
    FABRIC + "fabric-loader/0.20.1/fabric-loader-0.20.1.jar": "d0c5a082e07410aaff9de7ab196aa6b4236002870f9ba3ad5c1260fcce5110ad",
}


def fetch(url):
    """A repository refuses a build machine for a while when others there asked too often."""
    for pause in (5, 20, 60, None):
        try:
            with urllib.request.urlopen(url, timeout=30) as source:
                return source.read(2 << 20)
        except urllib.error.HTTPError as error:
            if error.code != 429 or pause is None:
                raise
            time.sleep(pause)


def download(pins):
    folder = LAB / "downloads"
    folder.mkdir(parents=True, exist_ok=True)
    paths = []
    for url, expected in pins.items():
        path = folder / url.rsplit("/", 1)[1]
        data = path.read_bytes() if path.exists() else None
        if data is None:
            data = fetch(url)
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"Unexpected bytes: {path.name}")
        if not path.exists():
            path.write_bytes(data)
        paths.append(str(path))
    return paths


def tool(name):
    if home := os.getenv("JAVA_HOME"):
        return str(Path(home) / "bin" / (name + ".exe" if os.name == "nt" else name))
    return name


def entry(name):
    info = ZipInfo(name)
    info.create_system = 3
    return info


def build(test):
    libs, interfaces = download(LIBRARIES), download(INTERFACES)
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

        api = [*libs, *interfaces, str(classes)]
        # The loader and the game each get their own copy of these.
        support = [*(ROOT / "support").glob("*.java")]
        for name in ("Contents.java", "Found.java", "Threads.java"):
            source = (ROOT / "load" / name).read_text("utf-8")
            support.append(Path(tmp) / name)
            support[-1].write_text(
                source.replace("package axial.load;", "package axial.runtime;"), "utf-8"
            )
        compile_sources("support", 8, classes, [*libs, str(classes)], support)
        compile_sources("watch", 8, classes, libs)
        layers = [ROOT / f"load/{name}.java" for name in ("Archives", "Layers", "Signatures", "Unions")]
        shared = [p for p in (ROOT / "load").glob("*.java") if p not in layers]
        compile_sources("load", 8, classes, api, shared)
        compile_sources("load", 16, classes, api, layers)
        compile_sources("compiler", 17, classes, [*libs, str(classes)])
        adapters = classes / "adapters"
        modules, processor = ROOT / "link/Modules.java", ROOT / "link/Processor.java"
        shared = [p for p in modules.parent.glob("*.java") if p not in (modules, processor)]
        compile_sources("link", 16, adapters, api, [modules])
        compile_sources("link", 8, adapters, [*api, str(adapters)], shared)
        compile_sources("link", 21, adapters, [*api, str(adapters)], [processor])
        compile_sources("template", 17, classes / "templates", [str(classes)])
        first = Path(tmp) / "start"
        compile_sources("start", 8, first, [], (ROOT / "start").rglob("*.java"))
        # The launcher adds this one to the classes of Java itself.
        start = io.BytesIO()
        with ZipFile(start, "w") as archive:
            for file in sorted(first.rglob("*.class"), key=lambda p: p.parts):
                archive.writestr(
                    entry(file.relative_to(first).as_posix()), file.read_bytes()
                )
        jar = Path(tmp) / "compiler.jar"
        with ZipFile(jar, "w") as archive:
            archive.writestr(
                entry("META-INF/MANIFEST.MF"),
                b"Manifest-Version: 1.0\r\nMain-Class: axial.Compiler\r\n\r\n",
            )
            archive.writestr(entry("start.jar"), start.getvalue())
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
                *interfaces,
                *download(TESTED),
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
        choices=["bundle", "build", "test"],
        default="test",
    )
    args = parser.parse_args()
    build(args.command != "build")
    if args.command == "bundle":
        jar = LAB / "compiler.jar"
        expected = (ROOT / "compiler.sha256").read_text().strip()
        if hashlib.sha256(jar.read_bytes()).hexdigest() != expected:
            raise ValueError("Compiler bundle differs from the release pin")
        print(jar)
