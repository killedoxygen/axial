#!/usr/bin/env python3
"""Measure Minecraft 26.4.1 menu response or gameplay on copies of one offline world."""
import argparse
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import zipfile

import psutil
from compare import assess

root = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--game", type=Path, required=True, help="Local Java, classpath and asset index JSON")
parser.add_argument("--assets", type=Path, required=True)
destination = parser.add_mutually_exclusive_group(required=True)
destination.add_argument("--menu", action="store_true", help="Open Options from the title screen")
destination.add_argument("--world", type=Path, help="Closed disposable fixture with level.dat")
parser.add_argument("--asm", type=Path, required=True)
parser.add_argument("--output", type=Path, required=True)
parser.add_argument("--bridge", type=Path, default=root / "runtime/bridge.jar")
profile = parser.add_mutually_exclusive_group()
profile.add_argument("--prepared-natives", action="store_true", help="Measure the Apple Silicon LWJGL path")
profile.add_argument("--managed", action="store_true", help="Apply the launcher's Java 25 policy to both builds")
parser.add_argument("--reference", type=Path, help="Control bridge, omitted for vanilla")
parser.add_argument("--cache", choices=("off", "cold", "warm"), default="off")
parser.add_argument("--travel", action="store_true", help="Hold forward in a creative world")
parser.add_argument("--from-title", action="store_true", help="Select the world from Singleplayer instead of Quick Play")
parser.add_argument("--small", action="store_true", help="Limit the JVM to two processors and 1536 MiB")
parser.add_argument("--seconds", type=int, default=60)
parser.add_argument("--pairs", type=int, default=2)
parser.add_argument("--gate", action="store_true", help="Require 20 pairs and flag any slower median or p95")
args = parser.parse_args()
if args.menu and (args.travel or args.from_title):
    parser.error("--travel and --from-title require --world")
if not 20 <= args.seconds <= 300 or not 1 <= args.pairs <= 100:
    parser.error("use 20..300 seconds and 1..100 pairs")
if args.gate and args.pairs < 20:
    parser.error("a gate requires at least 20 pairs")
out = args.output.resolve()
world = args.world and args.world.resolve(strict=True)
if world and (not (world / "level.dat").is_file() or world in out.parents or out == world):
    parser.error("use an existing world and a separate fresh output directory")
out.mkdir(parents=True, exist_ok=False)
game = json.loads(args.game.read_text())
java = Path(game["java"]).resolve(strict=True)
assets = args.assets.resolve(strict=True)
asm = args.asm.resolve(strict=True)
jars = [Path(p).resolve(strict=True) for p in game["cp"].split(os.pathsep)]
cp = os.pathsep.join(map(str, [asm, *jars]))


def digest(path, algorithm="sha256"):
    with path.open("rb") as f:
        return hashlib.file_digest(f, algorithm).hexdigest()


# Pin both the bytecode probe and the code it observes.
row = next(r for r in (root / "runtime/releases.tsv").read_text().splitlines() if r.startswith("26.4.1\t"))
clients = []
for jar in jars:
    with zipfile.ZipFile(jar) as archive:
        if "net/minecraft/client/Minecraft.class" in archive.namelist():
            clients.append(jar)
if len(clients) != 1 or digest(clients[0], "sha1") != row.split("\t")[4]:
    parser.error("use only the pinned 26.4.1 client")
if digest(asm) != "6f3828a215c920059a5efa2fb55c233d6c54ec5cadca99ce1b1bdd10077c7ddd":
    parser.error("use ASM 9.9.1")

# Reproduce the launcher's flat, read-only payload from the local benchmark classpath.
native_dir = out / "natives"
candidate_jars = jars
prepared = args.prepared_natives or (args.managed and sys.platform == "darwin" and platform.machine() == "arm64")
if prepared:
    if sys.platform != "darwin" or platform.machine() != "arm64" or ":" in str(native_dir):
        parser.error("the prepared fixture requires Apple Silicon and a single search path")
    classifiers = [p for p in jars if p.name.startswith("lwjgl-") and p.name.endswith("-natives-macos-arm64.jar")]
    if len(classifiers) != 11:
        parser.error("expected the eleven 26.4.1 LWJGL classifiers")
    native_dir.mkdir()
    for path in classifiers:
        with zipfile.ZipFile(path) as jar:
            files = [e for e in jar.infolist() if not e.is_dir() and not e.filename.startswith("META-INF/")]
            if len(files) != 1 or not files[0].filename.endswith(".dylib") or files[0].file_size > 8 << 20:
                parser.error("unexpected native payload")
            library = native_dir / Path(files[0].filename).name
            with library.open("xb") as target:
                target.write(jar.read(files[0]))
            library.chmod(0o444)
    candidate_jars = [p for p in jars if p not in classifiers]
candidate_cp = os.pathsep.join(map(str, [asm, *candidate_jars]))

probe = out / "probe.jar"
javac = java.with_name("javac" + java.suffix)
subprocess.run([javac, "-proc:none", "-cp", cp, "-d", out, Path(__file__).with_name("Play.java")], check=True)
(out / "manifest").write_text("Premain-Class: bench.Play\n")
jar_tool = java.with_name("jar" + java.suffix)
subprocess.run([jar_tool, "cfm", probe, out / "manifest", "-C", out, "bench"], check=True)

if world:
    fixture = out / "fixture"
    size = 0
    for count, entry in enumerate(world.rglob("*"), 1):
        if entry.is_symlink() or not (entry.is_dir() or entry.is_file()):
            parser.error("fixture must contain only ordinary files and directories")
        size += entry.stat().st_size
        if count > 32768 or size > 1 << 30:
            parser.error("use a disposable fixture under 1 GiB and 32,768 entries")
    shutil.copytree(world, fixture)
    identity = hashlib.sha256()
    for entry in sorted(fixture.rglob("*")):
        if entry.is_file():
            identity.update(entry.relative_to(fixture).as_posix().encode() + b"\0" + digest(entry).encode())

variants = {"control": args.reference, "candidate": args.bridge}
for label, jar in variants.items():
    if jar:
        variants[label] = shutil.copyfile(jar, out / (label + ".jar"))
(out / "workload.json").write_text(json.dumps({
    "builds": {name: digest(jar) if jar else "vanilla" for name, jar in variants.items()},
    "world": identity.hexdigest() if world else None, "from_title": args.from_title, "platform": platform.platform(),
    "processors": os.cpu_count(), "memory": psutil.virtual_memory().total,
    "client": digest(clients[0]), "java": digest(java), "probe": digest(Path(__file__).with_name("Play.java")),
    "seconds": args.seconds, "travel": args.travel, "small": args.small, "pairs": args.pairs, "cache": args.cache,
    "prepared_natives": prepared, "managed": args.managed,
}, indent=2))


@contextmanager
def preparation(wd, bridge, env):
    """Offer the same immutable preparation to every warm run of a build."""
    if not bridge or args.cache == "off":
        yield
        return
    snapshot = bridge.with_suffix(".snapshot")
    data = snapshot.read_bytes() if args.cache == "warm" and snapshot.exists() else b""

    def exchange():
        with server.accept()[0] as client:
            client.settimeout(90)
            with client.makefile("rb") as stream:
                if stream.read(len(ticket)) != ticket.encode():
                    raise ValueError("unexpected preparation connection")
                client.sendall(len(data).to_bytes(4, "big") + data)
                size = stream.read(4)
                length = int.from_bytes(size, "big")
                if len(size) != 4 or length > 6 << 20 or (not data and not length):
                    raise ValueError("missing or invalid preparation")
                update = stream.read(length)
                if len(update) != length:
                    raise ValueError("incomplete preparation")
                if not data and args.cache == "warm":
                    snapshot.write_bytes(update)
                (wd / "preparation.json").write_text(json.dumps({"input": len(data), "output": length}))

    with socket.socket() as server, ThreadPoolExecutor(1) as pool:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(10)
        ticket = f"{server.getsockname()[1]}/{secrets.token_hex(16)}"
        env["AXIAL_PREPARATION"] = ticket
        transfer = pool.submit(exchange)
        yield
        transfer.result()


def run(wd, bridge, *, source=None):
    wd.mkdir()
    if not args.menu:
        source = source or fixture
        shutil.copytree(source, wd / "saves/bench")
    (wd / "options.txt").write_text('fullscreen:false\nonboardAccessibility:false\nmaxFps:260\nenableVsync:false\ninactivityFpsLimit:"minimized"\n'
        "pauseOnLostFocus:false\nrenderDistance:5\nsimulationDistance:5\ntutorialStep:none\nsoundCategory_master:0.0\n")
    vm = ["-XX:ActiveProcessorCount=2", "-Xmx1536M"] if args.small else ["-Xmx4096M"]
    if sys.platform == "darwin":
        vm.append("-XstartOnFirstThread")
    vm.extend(["-Xms512M", "--sun-misc-unsafe-memory-access=allow", "--enable-native-access=ALL-UNNAMED"])
    if args.managed:
        vm.append("-XX:MetaspaceSize=128M")
    direct = prepared and (args.managed or bridge == variants["candidate"])
    if prepared:
        vm.append(f"-Djava.library.path={native_dir}")
        if direct:
            vm.append(f"-Dorg.lwjgl.librarypath={native_dir}")
    classpath = os.pathsep.join((str(probe), candidate_cp if direct else cp))
    if bridge:
        vm.append(f"-javaagent:{bridge}=26.4.1")
    vm.append(f"-javaagent:{probe}")
    if args.from_title:
        vm.append("-Dbench.fromTitle=true")
    cmd = [java, *vm, "-Xlog:gc,safepoint:file=pauses.log:timemillis,uptimemillis,level,tags",
           f"-Djava.io.tmpdir={wd}", f"-Duser.home={wd}",
           f"-Dbench.menu={str(args.menu).lower()}", f"-Dbench.seconds={args.seconds}", f"-Dbench.travel={str(args.travel).lower()}",
           "-cp", classpath, "net.minecraft.client.main.Main", "--username", "TestPlayer",
           "--version", "26.4.1", "--gameDir", wd, "--assetsDir", assets, "--assetIndex", str(game["index"]),
           "--uuid", "0" * 32, "--accessToken", "0", "--clientId", "0", "--xuid", "0", "--versionType", "release",
           "--width", "640", "--height", "400"]
    if not args.menu and not args.from_title:
        cmd.extend(["--quickPlaySingleplayer", "bench"])
    env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR") if k in os.environ}
    env.update({k: str(wd) for k in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TMP", "TEMP", "TMPDIR")})
    samples = []
    start = time.time_ns() / 1e6
    deadline = time.monotonic() + args.seconds + 120
    with preparation(wd, bridge, env), tempfile.TemporaryFile() as output, subprocess.Popen(
            cmd, cwd=wd, env=env, stdout=output, stderr=subprocess.STDOUT) as game_process:
        try:
            process = psutil.Process(game_process.pid)
            while game_process.poll() is None:
                now = time.monotonic()
                if now > deadline:
                    raise RuntimeError("game timed out")
                try:
                    rss = process.memory_info().rss
                    cpu = process.cpu_times()
                    at = time.time_ns() / 1e6
                except psutil.NoSuchProcess:
                    game_process.wait(timeout=5)
                    break
                now = time.monotonic()
                time.sleep(.1)
                samples.append((at, rss, cpu.user + cpu.system,
                                time.time_ns() / 1e6, max(0, (time.monotonic() - now) * 1000 - 100)))
        finally:
            if game_process.poll() is None:
                game_process.terminate()
                try:
                    game_process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    game_process.kill()
                    game_process.wait()
        output.seek(0)
        signals = [line.split()[1] for line in output if line.startswith(b"Axial/1 ")]
    if game_process.returncode != 0:
        raise RuntimeError(f"game exited with status {game_process.returncode} in {wd.name}")
    if direct and any(wd.rglob("*.dylib")):
        raise ValueError(f"unexpected native extraction in {wd.name}")
    with (wd / "host.tsv").open("x") as host:
        for sample in samples:
            print(*sample, sep="\t", file=host)
    expected = [b"title"] if args.menu or args.from_title else []
    if not args.menu:
        expected.append(b"world")
    if signals != (expected if bridge else []):
        raise ValueError(f"unexpected runtime signals in {wd.name}")
    if args.menu:
        first, clear, click, shown = map(int, (wd / "gameplay.tsv").read_text().split()[:4])
        if not start < first <= clear <= click < shown < start + 120000:
            raise ValueError("invalid menu response")
        metrics = {"first_present_ms": first - start, "menu_ms": shown - start, "click_ms": shown - click,
                   "peak_mib": max(row[1] for row in samples) / 2**20}
    else:
        verify_save(wd, source)
        metrics = summarize(wd, start, samples)
    return metrics


def verify_save(wd, source):
    """Require the final save, after pause and resume, before discarding a world."""
    log = (wd / "logs/latest.log").read_text()
    _, stopping, shutdown = log.rpartition("[Server thread/INFO]: Stopping server")
    players, saving, worlds = shutdown.partition("[Server thread/INFO]: Saving worlds")
    dimensions, stopped, _ = worlds.partition("[Render thread/INFO]: Stopping!")
    if not (stopping and "[Server thread/INFO]: Saving players" in players and saving and stopped):
        raise ValueError(f"missing server shutdown in {wd.name}")
    for dimension in ("overworld", "the_nether", "the_end"):
        if not any("[Server thread/INFO]: Saving chunks for level" in line
                   and line.endswith("/minecraft:" + dimension) for line in dimensions.splitlines()):
            raise ValueError(f"missing {dimension} save in {wd.name}")
    saved = wd / "saves/bench"
    player = "00000000-0000-0000-0000-000000000000"
    if (not (saved / f"players/data/{player}.dat").stat().st_size
            or digest(saved / "level.dat") == digest(source / "level.dat")):
        raise ValueError(f"missing world or player data in {wd.name}")

    def departures(directory):
        path = directory / f"players/stats/{player}.json"
        if not path.exists():
            return 0
        return json.loads(path.read_text())["stats"].get("minecraft:custom", {}).get("minecraft:leave_game", 0)

    if departures(saved) != departures(source) + 1:
        raise ValueError(f"player history did not advance in {wd.name}")


def frame_stalls(wd, ready, gaps):
    """Correlate missed presentations with JVM stops after the game has exited."""
    pauses = []
    for line in (wd / "pauses.log").read_text().splitlines():
        match = re.match(r'^\[(\d+)ms\].*Safepoint "([^"]+)".*Total: (\d+) ns', line)
        if match:
            end = int(match[1]) - ready
            pauses.append((end - int(match[3]) / 1e6, end, match[2]))
    if not pauses:
        raise ValueError("missing safepoint observations")
    # JVM log timestamps and the wall-clock anchor have millisecond resolution.
    with (wd / "stalls.jsonl").open("x") as log:
        for start, end in gaps:
            nearby = [{"cause": cause, "start_ms": a, "end_ms": b}
                      for a, b, cause in pauses if a < end + 1 and b > start - 1]
            print(json.dumps({"start_ms": start, "gap_ms": end - start, "nearby": nearby}), file=log)


def summarize(wd, start, samples):
    lines = (wd / "gameplay.tsv").read_text().splitlines()
    first, clear, ready, response, distance, pause, resume = map(float, lines[0].split())
    if not (start < first <= clear <= ready < start + 120000 and 0 < pause < 1e10 and 0 < resume < 1e10):
        raise ValueError("invalid world observation")
    if args.travel and not (0 < response <= args.seconds * 1e9 and 4 * args.seconds <= distance < math.inf):
        raise ValueError("unconfirmed entry or insufficient travel")
    result = {"first_present_ms": first - start, "overlay_clear_ms": clear - start, "world_ms": ready - start,
              "pause_ms": pause / 1e6, "resume_ms": resume / 1e6,
              "peak_mib": max(row[1] for row in samples) / 2**20}
    if args.travel:
        result["movement_ms"] = response / 1e6
    series = defaultdict(list)
    stalls = []
    previous = None
    for line in lines[1:]:
        kind, stamp, duration = line.split()
        t = int(stamp) / 1e6
        if kind not in ("tick", "frame") or int(duration) <= 0 or t < 0:
            raise ValueError("invalid gameplay measurement")
        phase = "entry" if t < 8000 else "play"
        series[phase + "_" + kind].append(int(duration) / 1e6)
        if kind == "frame":
            if previous is not None:
                if t <= previous:
                    raise ValueError("non-monotonic frame times")
                if t - previous > 1000 / 60:
                    stalls.append((previous, t))
                series[phase + "_gap"].append(t - previous)
            previous = t
    if previous is None or previous < args.seconds * 1000:
        raise ValueError("truncated frame observation")
    frame_stalls(wd, ready, stalls)
    series["host_delay"] = [delay for _, _, _, at, delay in samples if 0 < at - ready < args.seconds * 1000]
    for phase in ("entry", "play"):
        seconds = 8 if phase == "entry" else args.seconds - 8
        gaps = series[phase + "_gap"]
        if len(gaps) < seconds or len(series[phase + "_tick"]) < seconds:
            raise ValueError("missing frame or integrated-server measurements")
        result[phase + "_tick_interval"] = seconds * 1000 / len(series[phase + "_tick"])
        for hz in (60, 30):
            result[f"{phase}_miss_{hz}_pct"] = 100 * sum(g > 1000 / hz for g in gaps) / len(gaps)
    for name, values in series.items():
        if not values:
            raise ValueError(f"missing measurement for {name}")
        values.sort()
        for p in (95, 99, 100):
            result[f"{name}_p{p}"] = values[math.ceil(p * len(values) / 100) - 1]
    return result


results = {label: defaultdict(list) for label in variants}
if args.cache == "warm":
    for label, bridge in variants.items():
        if bridge:
            wd = out / f"prime-{label}"
            run(wd, bridge)
            if world:
                shutil.rmtree(wd / "saves")
with (out / "runs.jsonl").open("x", buffering=1) as log:
    for pair in range(args.pairs):
        for label in (variants if pair % 2 == 0 else reversed(variants)):
            wd = out / f"{pair + 1}-{label}"
            sample = run(wd, variants[label])
            for key, value in sample.items():
                results[label][key].append(value)
            log.write(json.dumps({"run": wd.name, "metrics": sample}) + "\n")
            event = "menu" if args.menu else "world"
            print(wd.name, round(sample[event + "_ms"]), "ms to", event, flush=True)
            if world and not (args.gate and label == "candidate" and pair == args.pairs - 1):
                shutil.rmtree(wd / "saves")
if args.gate and world:
    saved = out / f"{args.pairs}-candidate/saves/bench"
    run(out / "reopen", None, source=saved)
    print("Stock Minecraft reopened and saved the final candidate world", flush=True)
assess(results["control"], results["candidate"], exploratory=not args.gate, paired=True)
