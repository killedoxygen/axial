"""Read the pinned Apple Silicon materializations in an isolated Axial test library."""

import hashlib
import json
import os
import platform
import re
import zipfile
from pathlib import Path

PROFILE = Path.cwd() / ".run-logs/rc-matrix/test-games"
ASSETS = PROFILE / "assets"
LIBS = PROFILE / "libraries"
FIXTURES = {
    "forge": (
        "47.4.28",
        "33c2edd8cc305817c06f1dec2dc1afc03197286c730df39ad2e4ec2975f64862",
    ),
    "quilt": (
        "0.30.2",
        "0da8677dc5c8930eb2b51b4faf41f63e2de67d91424c27674c97a50eedc26f2b",
    ),
    "fabric": (
        "0.20.1",
        "8226338d9dc3d5d516bf471856c38f12fb637a07445a86fe47aadca7b7ea4ae9",
    ),
    "neoforge": (
        "21.1.268",
        "94a94f6b1d1638b2e2c7f4f35639392b8d98a6650615d1900ba05c91eaa4c7c8",
    ),
}


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def digest(path, algorithm="sha256"):
    with path.open("rb") as f:
        return hashlib.file_digest(f, algorithm).hexdigest()


def installed(path, expected=None):
    require(
        path.is_file() and path.resolve() == path and path.is_relative_to(PROFILE),
        f"missing or redirected fixture input {path.name}",
    )
    if expected:
        require(path.stat().st_size == expected["size"], "size mismatch " + path.name)
        require(
            digest(path, "sha1") == expected["sha1"], "digest mismatch " + path.name
        )
    return path


def eligible(entry):
    rules = entry["rules"]
    allowed = not rules
    for rule in rules:
        host = rule.get("os") or {}
        if host.get("name") not in ("osx", "", None) or host.get("arch") not in (
            "arm64",
            "",
            None,
        ):
            continue
        if all(
            (key == "has_custom_resolution") == value
            for key, value in (rule["features"] or {}).items()
        ):
            allowed = rule["action"] == "allow"
    return allowed


def libraries(version):
    # The pinned versions use explicit modern classifiers. Keep the first applicable
    # version of each artifact and classifier, as core/minecraft/src/launch does.
    jars, seen = {}, set()
    for entry in version["libraries"]:
        name = entry["name"]
        if not eligible(entry) or (
            "natives-" in name and not name.endswith(":natives-macos-arm64")
        ):
            continue
        group, artifact, release, *suffix = name.split(":")
        key = (group, artifact, *suffix)
        if key in seen:
            continue
        seen.add(key)
        info = (entry["downloads"] or {}).get("artifact") or entry
        path = info.get("path") or "/".join(
            [
                group.replace(".", "/"),
                artifact,
                release,
                "-".join([artifact, release, *suffix]) + ".jar",
            ]
        )
        jars[installed(LIBS / path, info)] = info["sha1"]
    return jars


def fixture(loader):
    require(
        platform.system() == "Darwin" and platform.machine() == "arm64",
        "requires Apple Silicon",
    )
    require(
        PROFILE.with_suffix(".fixture").read_text().strip() == str(PROFILE),
        "fixture marker changed",
    )
    release, expected = FIXTURES[loader]
    (manifest,) = (
        p
        for p in (PROFILE / "versions").glob("loader-v2-*/*.json")
        if digest(installed(p)) == expected
    )
    version = json.loads(manifest.read_text())
    require(
        version["id"] == manifest.stem == manifest.parent.name,
        "version directory mismatch",
    )
    java = installed(
        PROFILE
        / "runtime"
        / version["javaVersion"]["component"]
        / "jre.bundle/Contents/Home/bin/java"
    )
    java_version = re.search(
        r'^JAVA_VERSION="([^"]+)"',
        installed(java.parents[1] / "release").read_text(),
        re.MULTILINE,
    )[1]
    require(
        int(java_version.split(".")[0]) == version["javaVersion"]["majorVersion"]
        and os.access(java, os.X_OK),
        "wrong Java runtime",
    )
    jars = libraries(version)
    client = version["downloads"]["client"]
    jars[installed(manifest.with_suffix(".jar"), client)] = client["sha1"]
    index = version["assetIndex"]
    installed(ASSETS / "indexes" / (index["id"] + ".json"), index)
    log = version["logging"]["client"]["file"]
    installed(ASSETS / "log_configs" / log["id"], log)
    metadata = {
        "loader": loader,
        "release": release,
        "minecraft": version["inheritsFrom"],
        "java": java_version,
        "main": version["mainClass"],
        "manifest": expected,
        "jar_count": len(jars),
        "classpath_sha256": hashlib.sha256("".join(jars.values()).encode()).hexdigest(),
    }
    metadata.update(
        java_sha256=digest(java),
        libraries={str(p.relative_to(PROFILE)): h for p, h in jars.items()},
    )
    return version, java, jars, metadata


def extract_natives(jars, target):
    target.mkdir()
    for path in jars:
        if not path.name.endswith("-natives-macos-arm64.jar"):
            continue
        with zipfile.ZipFile(path) as archive:
            for entry in archive.infolist():
                if entry.filename.startswith(
                    "META-INF/"
                ) or not entry.filename.endswith(".dylib"):
                    continue
                require(entry.file_size <= 8 << 20, "unexpected native size")
                with (target / Path(entry.filename).name).open("xb") as f:
                    f.write(archive.read(entry))
    require((target / "liblwjgl.dylib").is_file(), "missing LWJGL")


def arguments(version, jars, wd, world):
    # Offline test identity only.
    values = {
        "auth_player_name": "TestPlayer",
        "auth_uuid": "0" * 32,
        "auth_access_token": "0",
        "clientid": "0",
        "auth_xuid": "0",
        "user_type": "legacy",
        "version_name": version["id"],
        "version_type": version["type"],
        "game_directory": wd,
        "assets_root": ASSETS,
        "assets_index_name": version["assetIndex"]["id"],
        "resolution_width": "960",
        "resolution_height": "540",
        "library_directory": LIBS,
        "natives_directory": wd / "natives",
        "launcher_name": "Axial",
        "launcher_version": "0.4.0-rc.7",
        "classpath_separator": ":",
        "classpath": ":".join(map(str, jars)),
    }

    def expand(key):
        return [
            re.sub(r"\$\{([^}]+)}", lambda m: str(values[m[1]]), arg)
            for item in version["arguments"][key]
            if eligible(item)
            for arg in item["value"]
        ]

    scratch = (
        "-Djna.tmpdir=",
        "-Dorg.lwjgl.system.SharedLibraryExtractPath=",
        "-Dio.netty.native.workdir=",
    )
    jvm = [a for a in expand("jvm") if not a.startswith(scratch)]
    logging = version["logging"]["client"]
    jvm.append(
        logging["argument"].replace(
            "${path}", str(ASSETS / "log_configs" / logging["file"]["id"])
        )
    )
    if "-p" in jvm:
        for path in jvm[jvm.index("-p") + 1].split(":"):
            installed(Path(path))
    game = expand("game")
    if world:
        game.extend(["--quickPlaySingleplayer", "bench"])
    return jvm, game
