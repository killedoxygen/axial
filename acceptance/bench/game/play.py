"""One isolated Apple Silicon trial per process. Never uses the player's profile."""

import argparse
import fcntl
import json
import os
import re
import resource
import shutil
import signal
import subprocess
import time
from pathlib import Path

from fixtures import LIBS, PROFILE, arguments, digest, extract_natives, fixture, require
from mappings import MEMBERS, bindings

HERE = Path(__file__).resolve().parent
LAB = Path.cwd() / ".run-logs/m1-baseline"
SOURCE = LAB.parent / "performance"
PLAYER = "00000000-0000-0000-0000-000000000000"
CLIENTS = {
    "26.4.1": "32a48281531d930e37901a7dda4bfa945f4ad92cbd3bd00308bfcc63a52809a1",
    "1.21.1": "499f6897d1837516680f3114072d8106e11c9adcd933fe5cf051b551089b0c99",
}
OPTIONS = """fullscreen:false
onboardAccessibility:false
lang:en_us
maxFps:60
enableVsync:false
pauseOnLostFocus:false
renderDistance:8
simulationDistance:6
tutorialStep:none
soundCategory_master:0.0
inactivityFpsLimit:minimized
"""


def symbols(loader):
    result = {k.split(".")[-1]: "net.minecraft." + k for k in MEMBERS}
    if loader == "v26":
        result["Gui"] = "net.minecraft.client.gui.Gui"
        result["Util"] = "net.minecraft.util.Util"
    if loader in ("v21", "fabric"):
        tiny = LIBS / "net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar"
        source = SOURCE / "mappings/1.21.1.txt"
        require(
            digest(source)
            == "140c47931cccc8fc9e4c22d7603e2d714d1a953a146f51ea7397d95c955536ec",
            "wrong mappings",
        )
        if loader == "fabric":
            require(
                digest(tiny)
                == "6059157dfb4a536ec151697004f74f6004b7d346b289c2f89849e0e585aa36fa",
                "wrong intermediary",
            )
        result = bindings(source, tiny if loader == "fabric" else None)
    return "".join(f"{key}={value}\n" for key, value in result.items())


def vanilla(wd, version, world, arm):
    config = json.loads((SOURCE / f"{version}.json").read_text())
    jars = list(map(Path, config["cp"].split(":")))
    client = jars.pop()
    require(digest(client) == CLIENTS[version], "client mismatch")
    vm = ["-XstartOnFirstThread", "-Djava.library.path=" + str(wd / "natives")]
    main = "net.minecraft.client.main.Main"
    game = [
        "--username",
        "TestPlayer",
        "--version",
        version,
        "--gameDir",
        str(wd),
        "--assetsDir",
        str(SOURCE / "assets"),
        "--assetIndex",
        str(config["index"]),
        "--uuid",
        "0" * 32,
        "--accessToken",
        "0",
        "--clientId",
        "0",
        "--xuid",
        "0",
        "--versionType",
        "release",
        "--width",
        "960",
        "--height",
        "540",
    ]
    if world:
        game.extend(["--quickPlaySingleplayer", "bench"])
    extract_natives(jars, wd / "natives")
    if version == "26.4.1":
        vm.extend(
            [
                "-XX:MetaspaceSize=128M",
                "--sun-misc-unsafe-memory-access=allow",
                "--enable-native-access=ALL-UNNAMED",
            ]
        )
        if arm == "native":
            classifiers = [
                p
                for p in jars
                if p.name.startswith("lwjgl-")
                and p.name.endswith("-natives-macos-arm64.jar")
            ]
            require(len(classifiers) == 11, "changed native set")
            jars = [p for p in jars if p not in classifiers]
            vm.append("-Dorg.lwjgl.librarypath=" + str(wd / "natives"))
        if arm in ("stored", "deflated", "signed"):
            client = LAB / (arm + ".jar")
        if arm == "overlay":
            jars.append(LAB / "overlay.jar")
            main = "bench.Entry"
    jars.append(client)
    vm.extend(["-cp", ":".join(map(str, jars))])
    return Path(config["java"]), vm, main, game, {p.name: digest(p) for p in jars}


def remaps(wd):
    return {
        p.name: (digest(p), p.stat().st_mtime_ns)
        for p in (wd / ".fabric/remappedJars").rglob("*.jar")
    }


def departures(world, modern):
    if not world:
        return 0
    base = world / "players" if modern else world
    return json.loads((base / "stats" / (PLAYER + ".json")).read_text())["stats"][
        "minecraft:custom"
    ]["minecraft:leave_game"]


def run(args, wd):
    loader = args.profile.split("-")[0]
    modern = loader == "v26"
    version = "26.4.1" if modern else "1.21.1"
    world = args.mode in ("world", "reopen")
    seed = LAB / "runs" / args.source / "saves/bench" if world else None
    if seed:
        with (seed / "session.lock").open("rb") as lock:
            fcntl.lockf(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
            source = json.loads((seed.parents[1] / "result.json").read_text())
            expected = (
                args.profile if args.mode == "reopen" else "v26" if modern else "v21"
            )
            require(
                source["profile"] == expected and source["seed"] == args.seed,
                "world mismatch",
            )
            require(
                source["mode"] == ("world" if args.mode == "reopen" else "create"),
                "wrong source",
            )
            shutil.copytree(
                seed, wd / "saves/bench", ignore=shutil.ignore_patterns("session.lock")
            )
    for name in ("scratch", "home", "mods"):
        (wd / name).mkdir()
    (wd / "options.txt").write_text(OPTIONS)
    (wd / "names.properties").write_text(symbols(loader))
    if args.warm:
        cold = LAB / "runs" / args.warm
        previous = json.loads((cold / "result.json").read_text())
        require(
            previous["profile"] == args.profile and previous["mode"] == "menu",
            "cache identity mismatch",
        )
        for d in (".fabric", "config", "defaultconfigs"):
            if (cold / d).is_dir():
                shutil.copytree(cold / d, wd / d)
    if loader in ("fabric", "neoforge"):
        manifest, java, jars, identity = fixture(loader)
        vm, game = arguments(manifest, jars, wd, world)
        main = manifest["mainClass"]
        extract_natives(jars, wd / "natives")
        for line in (HERE / "mods.lock").read_text().splitlines():
            family, group, project, _, sha = line.split("\t")
            if family != loader or (
                group == "extra" and not args.profile.endswith("-plus")
            ):
                continue
            jar = LAB / "mods" / family / group / (project + ".jar")
            require(digest(jar, "sha512") == sha, "mod changed " + project)
            shutil.copyfile(jar, wd / "mods" / jar.name)
            identity[project] = sha
    else:
        java, vm, main, game, identity = vanilla(wd, version, world, args.arm)
    cache = remaps(wd)
    if args.warm and loader == "fabric":
        require(cache and cache == remaps(cold), "remap cache missing")
    vm[vm.index("-cp") + 1] += ":" + str(LAB / "driver.jar")
    vm.extend(
        ["-Xms512M", "-Xmx1536M", "-XX:ActiveProcessorCount=2"]
        if args.small
        else ["-Xms512M", "-Xmx4096M"]
    )
    vm.extend(
        [
            f"-Djava.io.tmpdir={wd / 'scratch'}",
            f"-Duser.home={wd / 'home'}",
            "-Xlog:gc,gc+heap=info,gc+ergo+heap=debug,safepoint:file=pauses.log:timemillis,uptimemillis,level,tags",
            f"-Dbench.main={main}",
            f"-Dbench.mode={args.mode}",
            f"-Dbench.seconds={args.seconds}",
            f"-Dbench.modern={str(modern).lower()}",
            f"-Dbench.seed={args.seed}",
        ]
    )
    if args.jfr:
        vm.append(
            "-XX:StartFlightRecording=filename=profile.jfr,settings=profile,dumponexit=true,maxsize=192m"
        )
    policy = """(version 1) (allow default)
        (deny network-outbound (remote ip "*:*")) (deny network-inbound (local ip "*:*"))
        (deny file-write* (subpath (param "PROFILE")) (subpath (param "SOURCE")) (subpath (param "NATIVES")))"""
    command = [
        "/usr/bin/sandbox-exec",
        "-D",
        f"PROFILE={PROFILE}",
        "-D",
        f"SOURCE={SOURCE}",
        "-D",
        f"NATIVES={wd / 'natives'}",
        "-p",
        policy,
        str(java),
        *vm,
        "bench.Play",
        *game,
    ]
    env = {
        "HOME": str(wd / "home"),
        "PATH": "/usr/bin:/bin",
        "TMPDIR": str(wd / "scratch"),
        "LANG": "en_US.UTF-8",
    }
    (wd / "inputs.json").write_text(
        json.dumps(
            {
                "java": digest(java),
                "driver": digest(LAB / "driver.jar"),
                "inputs": identity,
                "options": vars(args),
                "remaps": cache,
            },
            indent=2,
        )
    )
    result = execute(wd, command, env, args.seconds)
    require(not (wd / "failure.txt").exists(), "driver failed")
    trace = (wd / "trace.tsv").read_text().splitlines()
    events = {
        k: int(v) for row in trace if row.count("\t") == 1 for k, v in [row.split("\t")]
    }
    log = (wd / "logs/latest.log").read_text()
    require("quit" in events and "Stopping!" in log, "no Quit")
    if args.mode == "menu":
        require(
            events["options"] >= events["click"] >= events["title"] >= events["reload_done"]
            and events["reload_late"] in (0, 1),
            "menu response missing",
        )
    else:
        require(events["resume"] >= events["pause"] > events["world"], "pause failed")
        saved = wd / "saves/bench"
        for marker in (
            "Stopping server",
            "Saving players",
            "Saving worlds",
            "minecraft:overworld",
            "minecraft:the_nether",
            "minecraft:the_end",
        ):
            require(marker in log, "missing " + marker)
        player_dir = "players/data" if modern else "playerdata"
        require((saved / player_dir / (PLAYER + ".dat")).stat().st_size, "no player")
        require(
            departures(saved, modern) == departures(seed, modern) + 1,
            "missing departure",
        )
        if seed:
            require(
                digest(saved / "level.dat") != digest(seed / "level.dat"),
                "save unchanged",
            )
        if args.mode == "world":
            require(events["span"] >= 3, "too little traversal")
            require(
                "maxFps:60" in (wd / "options.txt").read_text().splitlines(),
                "frame limit drift",
            )
    if args.arm == "native":
        require(
            not list((wd / "scratch").rglob("*lwjgl*.dylib")),
            "unexpected LWJGL re-extraction",
        )
    if args.warm:
        require(remaps(wd) == cache, "remap cache drift")
    result.update(**vars(args), **events)
    (wd / "result.json").write_text(json.dumps(result, indent=2))
    print(args.name, result["exit"], events, flush=True)


def execute(wd, command, env, seconds):
    interrupted, samples = [], []
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, lambda value, _: interrupted.append(value))
    with (wd / "console.log").open("xb") as log:
        begin = time.time_ns() // 1_000_000
        proc = subprocess.Popen(
            command,
            cwd=wd,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            (wd / "owner.json").write_text(
                json.dumps({"pid": proc.pid, "begin": begin})
            )
            deadline = time.monotonic() + 150 + seconds
            # Gaps between these wall clock samples expose stalls of the whole host.
            while proc.poll() is None and not interrupted and time.monotonic() < deadline:
                samples.append([time.time_ns() // 1_000_000])
                time.sleep(0.01)
        finally:
            # Successful runs always exit via Minecraft.stop(). Reap on every error path.
            if proc.poll() is None:
                interrupted.append("timeout")
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
            proc.wait()
            try:
                os.killpg(proc.pid, 0)
                raise RuntimeError("unsettled process group, see owner.json")
            except ProcessLookupError:
                pass
            usage = resource.getrusage(resource.RUSAGE_CHILDREN)
            result = {
                "exit": proc.returncode,
                "pid": proc.pid,
                "interrupted": interrupted,
                "begin": begin,
                "end": time.time_ns() // 1_000_000,
                "cpu_s": usage.ru_utime + usage.ru_stime,
                "peak_mib": usage.ru_maxrss / 2**20,
            }
            (wd / "exit.json").write_text(json.dumps(result))
            (wd / "supervisor.json").write_text(json.dumps(samples))
    require(not interrupted and not proc.returncode, "failed game, see " + wd.name)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "profile",
        choices=["v26", "v21", "fabric", "fabric-plus", "neoforge", "neoforge-plus"],
    )
    parser.add_argument("mode", choices=["menu", "create", "world", "reopen"])
    parser.add_argument("name")
    parser.add_argument("--source")
    parser.add_argument("--warm")
    parser.add_argument("--small", action="store_true")
    parser.add_argument("--jfr", action="store_true")
    parser.add_argument(
        "--arm",
        choices=["stock", "native", "deflated", "stored", "signed", "overlay"],
        default="stock",
    )
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--seconds", type=int)
    args = parser.parse_args()
    args.seconds = (
        args.seconds or {"menu": 0, "create": 12, "reopen": 4, "world": 62}[args.mode]
    )
    if args.profile != "v26" and args.arm != "stock":
        parser.error("packaging and native diagnostics require v26")
    if (args.mode in ("world", "reopen")) != bool(args.source):
        parser.error("world and reopen require --source")
    for value in (args.name, args.source, args.warm):
        if value is not None and not re.fullmatch(r"[a-z0-9_-]+", value):
            parser.error("use a trial id")
    with (LAB / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        wd = LAB / "runs" / args.name
        wd.mkdir(parents=True)
        run(args, wd)
