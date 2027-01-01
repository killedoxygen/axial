"""Build the libraries that no project publishes. Needs an Apple Silicon Mac with Xcode's tools and an arm64 JDK 8."""

import argparse
import concurrent.futures
import hashlib
import os
import re
import shutil
import subprocess
import urllib.request
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

HERE = Path(__file__).resolve().parent
LAB = HERE.parent.parent / ".run-logs/libraries"
MAVEN = "https://repo1.maven.org/maven2/"
MOJANG = "https://libraries.minecraft.net/"
LWJGL = ("https://github.com/LWJGL/lwjgl.git", "e4b098c5e20b9f4465e3a5efc34cc40684df259d")
PINS = {
    "ant.zip": (
        "https://archive.apache.org/dist/ant/binaries/apache-ant-1.10.15-bin.zip",
        "e59baf898dc5b6d1aa6cd57544715f7e0060b1fdc9e56f24f9898d56612a9e0b",
    ),
    "asm.jar": (
        MAVEN + "org/ow2/asm/asm/9.9.1/asm-9.9.1.jar",
        "6f3828a215c920059a5efa2fb55c233d6c54ec5cadca99ce1b1bdd10077c7ddd",
    ),
    "bridge-sources.jar": (
        MAVEN + "ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1-sources.jar",
        "ca1c459f6e7e8759cc3e4145734c037b90216d0e7e16c03fa0e65d5c5530972d",
    ),
    "bridge.jar": (
        MOJANG + "ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1.jar",
        "77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332",
    ),
    "jna.jar": (
        MOJANG + "net/java/dev/jna/jna/5.12.1/jna-5.12.1.jar",
        "91a814ac4f40d60dee91d842e1a8ad874c62197984403d0e3c30d39e55cf53b3",
    ),
    "jna-platform.jar": (
        MOJANG + "net/java/dev/jna/jna-platform/5.12.1/jna-platform-5.12.1.jar",
        "8ce969116cac95bd61b07a8d5e07174b352e63301473caac72c395e3c08488d2",
    ),
    "launchwrapper.jar": (
        MOJANG + "net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar",
        "57f402b626d16cc2705bf2a37add7adbb074f0ca3b3102fa6e23aa303dae682f",
    ),
    "lwjgl.jar": (
        MOJANG + "org/lwjgl/lwjgl/3.3.1/lwjgl-3.3.1.jar",
        "cf83f90e32fb973ff5edfca4ef35f55ca51bb70a579b6a1f290744f552e8e484",
    ),
    "lwjgl-glfw.jar": (
        MOJANG + "org/lwjgl/lwjgl-glfw/3.3.1/lwjgl-glfw-3.3.1.jar",
        "08bbc34eb752f863e37f83ab1c7b0c22f7cb26d0f8fb0a4a4a8c6028ac45b385",
    ),
}
CLANG = ["clang", "-arch", "arm64", "-mmacosx-version-min=11.0"]


def run(*command, **options):
    subprocess.run([str(part) for part in command], check=True, **options)


def fetch(name):
    url, expected = PINS[name]
    path = LAB / name
    if not path.exists():
        with urllib.request.urlopen(url, timeout=60) as source:
            path.write_bytes(source.read(64 << 20))
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise ValueError(f"Unexpected download: {name}")
    return path


def fresh(name):
    path = LAB / name
    shutil.rmtree(path, ignore_errors=True)
    path.mkdir(parents=True)
    return path


def pack(name, files):
    """Writes a JAR whose bytes depend only on its entries."""
    with ZipFile(HERE / name, "w", ZIP_DEFLATED, compresslevel=9) as target:
        for entry, data in sorted(files.items()):
            info = ZipInfo(entry)
            info.external_attr = 0o644 << 16
            info.compress_type = ZIP_DEFLATED
            target.writestr(info, data)
    print(name, (HERE / name).stat().st_size, hashlib.sha1((HERE / name).read_bytes()).hexdigest())


def tree(folder):
    files = (path for path in folder.rglob("*") if path.is_file())
    return {path.relative_to(folder).as_posix(): path.read_bytes() for path in files}


def lwjgl(java):
    """LWJGL 2.9.4 at the commit of Mojang's nightly, with arm64 fixes."""
    source = LAB / "lwjgl"
    if not source.exists():
        run("git", "clone", "--quiet", LWJGL[0], source)
    run("git", "-C", source, "checkout", "--quiet", "--force", LWJGL[1])
    run("git", "-C", source, "apply", HERE / "lwjgl.patch")
    ant = LAB / "apache-ant-1.10.15/bin/ant"
    if not ant.exists():
        run("unzip", "-q", fetch("ant.zip"), "-d", LAB)
    (source / "bin").mkdir(exist_ok=True)
    environment = os.environ | {"JAVA_HOME": str(java)}
    run("sh", ant, "-q", "generate-all", "compile", "headers", cwd=source, env=environment)

    native = source / "src/native"
    objects = fresh("lwjgl-objects")
    patterns = ["macosx/*.m", "macosx/*.c", "common/*.c", "common/opengl/*.c"]
    patterns += [f"generated/{api}/*.c" for api in ("openal", "opencl", "opengl")]
    sources = [path for pattern in patterns for path in sorted(native.glob(pattern))]
    includes = [HERE / "shim", java / "include", java / "include/darwin"]
    includes += [native / "common", native / "common/opengl", native / "macosx"]

    def compile_source(path):
        output = objects / (path.relative_to(native).as_posix().replace("/", "_") + ".o")
        language = ["-ObjC"] if path.suffix == ".m" else []
        flags = ["-O2", "-std=gnu99", "-w", "-include", HERE / "shim/legacy.h"]
        run(*CLANG, *language, *flags, *(f"-I{path}" for path in includes), "-c", path, "-o", output)
        return output

    with concurrent.futures.ThreadPoolExecutor() as pool:
        compiled = list(pool.map(compile_source, sources))
    names = subprocess.check_output(["nm", "-j", "-g", *compiled], text=True).splitlines()
    exports = sorted({name for name in names if re.fullmatch(r"_J(ava|NI)_[^.]*", name)})
    (objects / "exports").write_text("\n".join(exports) + "\n")
    library = objects / "liblwjgl.dylib"
    frameworks = ["Foundation", "Carbon", "OpenGL", "QuartzCore"]
    link = [part for name in frameworks for part in ("-framework", name)]
    link += ["-weak_framework", "AppKit", f"-L{java / 'jre/lib'}", "-ljawt"]
    link += ["-exported_symbols_list", objects / "exports", "-install_name", "@rpath/liblwjgl.dylib"]
    run(*CLANG, "-dynamiclib", *compiled, *link, "-o", library)
    run("strip", "-S", "-x", library)
    run("codesign", "-f", "-s", "-", library)
    pack("lwjgl-natives.jar", {
        "META-INF/LICENSE": (source / "doc/LICENSE").read_bytes(),
        "liblwjgl.dylib": library.read_bytes(),
    })


def bridge(java):
    """java-objc-bridge 1.1 for Java 8. Every published build that runs on arm64 needs Java 11."""
    source = fresh("bridge")
    run("unzip", "-q", fetch("bridge-sources.jar"), "-d", source)
    run("patch", "-s", "-p1", "-d", source, "-i", HERE / "bridge.patch")
    output = fresh("bridge-classes")
    classpath = f"{fetch('jna.jar')}:{fetch('jna-platform.jar')}"
    options = ["-source", "8", "-target", "8", "-g:source,lines", "-nowarn", "-cp", classpath]
    run(java / "bin/javac", *options, "-d", output, *sorted(source.rglob("*.java")))
    with ZipFile(fetch("bridge.jar")) as published:
        library = published.read("libjcocoa.dylib")
    pack("java-objc-bridge.jar", tree(output) | {
        "META-INF/LICENSE": (HERE / "LICENSE-APACHE-2.0").read_bytes(),
        "libjcocoa.dylib": library,
    })


def icons():
    """Answers the one GLFW call that macOS refuses and hands the rest to the official library."""
    library = fresh("glfw") / "libglfw-icons.dylib"
    flags = ["-dynamiclib", "-Os", "-Wl,-reexport_library,glfw.tbd", "-install_name", "@rpath/libglfw-icons.dylib"]
    run(*CLANG, *flags, "glfw.c", "-o", library, cwd=HERE)
    run("codesign", "-f", "-s", "-", library)
    pack("glfw-icons.jar", {"libglfw-icons.dylib": library.read_bytes()})


def members(java):
    """LWJGL 3.3.1 classes that also have what the first LWJGL 3 snapshots call."""
    tools = fresh("members-tool")
    asm = fetch("asm.jar")
    run(java / "bin/javac", "-cp", asm, "-d", tools, HERE / "Members.java")
    output = fresh("members")
    run(java / "bin/java", "-cp", f"{tools}:{asm}", "Members", fetch("lwjgl.jar"), fetch("lwjgl-glfw.jar"), output)
    pack("lwjgl-members.jar", tree(output) | {
        "META-INF/LICENSE": (HERE / "LICENSE-LWJGL3").read_bytes(),
    })


def tweaks(java):
    """A tweaker that lets the Forge of 1.7 start on current updates of Java 8."""
    output = fresh("tweaks")
    # Forge looks for mods on the class path, and the one of 1.7 reads no newer class.
    options = ["-source", "7", "-target", "7", "-Xlint:-options", "-g:source,lines", "-cp", fetch("launchwrapper.jar")]
    run(java / "bin/javac", *options, "-d", output, HERE / "Tweaks.java")
    pack("tweaks.jar", tree(output))


def trial(java):
    """Comes along when Axial tries out a private copy of a game."""
    output = fresh("trial")
    options = ["-Xlint:-options", "-g:none"]
    run(java / "bin/javac", *options, "-d", output, HERE / "Trial.java", HERE / "Windows.java")
    pack("trial.jar", tree(output) | {
        "META-INF/MANIFEST.MF": b"Manifest-Version: 1.0\r\nPremain-Class: axial.trial.Trial\r\n\r\n",
    })


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("java", type=Path, help="home of an arm64 JDK 8")
    java = parser.parse_args().java.resolve()
    LAB.mkdir(parents=True, exist_ok=True)
    lwjgl(java)
    bridge(java)
    icons()
    members(java)
    tweaks(java)
    trial(java)


if __name__ == "__main__":
    main()
