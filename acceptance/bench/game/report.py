"""Summarize only settled trials. Timing and sampled profiles stay separate."""

import json
import math
import re
import subprocess
from collections import Counter, defaultdict
from functools import cache
from statistics import median
from zipfile import ZipFile

from play import LAB, LIBS, SOURCE, require


def summary(wd):
    record = json.loads((wd / "result.json").read_text())
    out = {
        "cpu": record["cpu_s"],
        "rss": record["peak_mib"],
        "loop": record["loop"] - record["begin"],
    }
    end = record.get("world", record.get("options"))
    pauses = (wd / "pauses.log").read_text().splitlines()
    young, remarks, stops = [], [], []
    metadata = 0
    for line in pauses:
        pause = re.search(
            r"^\[(\d+)ms\].*GC\(\d+\) Pause (Young|Remark).* (\d+)M->(\d+)M\((\d+)M\) ([.\d]+)ms$",
            line,
        )
        if pause:
            t, kind, before, after, cap, ms = pause.groups()
            if kind == "Young" and int(t) < end and "(Metadata GC Threshold)" in line:
                metadata += 1
            series = young if kind == "Young" else remarks
            reason = re.search(r"Pause Young \(([^)]+)\)", line)
            series.append(
                (
                    int(t),
                    float(ms),
                    int(before),
                    int(after),
                    int(cap),
                    reason[1] if reason else None,
                )
            )
        point = re.search(r"^\[(\d+)ms\].*Safepoint .*Total: (\d+) ns", line)
        if point and end <= int(point[1]) < record.get("pause", record["quit"]):
            stops.append(int(point[2]) / 1e6)
    require(young, "missing G1 log")
    out.update(
        young=young[0][1],
        prior=sum(t[0] < end for t in young),
        metadata_prior=metadata,
    )
    if record["mode"] == "menu":
        if "reload_done" in record:
            out["reload_done"] = record["reload_done"] - record["begin"]
            out["reload_late"] = bool(record["reload_late"])
        out.update(
            menu=end - record["begin"],
            title=record["title"] - record["begin"],
            click=end - record["click"],
        )
        if "click_handled" in record:
            out["dispatch"] = record["click_handled"] - record["click"]
            out["after_dispatch"] = end - record["click_handled"]
        return out
    out.update(
        world=end - record["begin"], blocks=record["blocks"], span=record["span"]
    )

    def during(collection):
        return [v for v in collection if end <= v[0] < record["pause"]]

    live = during(young)
    if live:
        when, cost, before, after, cap, reason = live[0]
        out.update(
            first_kind=reason,
            first_ms=when - end,
            first_pause=cost,
            first_before=before,
            first_after=after,
            first_capacity=cap,
        )
    out.update(
        prior_reclaimed=sum(v[2] - v[3] for v in young if v[0] < end),
        remarks=len(during(remarks)),
        remark_ms=sum(v[1] for v in during(remarks)),
        young_ms=sum(v[1] for v in live),
        live_young=len(live),
        young24=sum(v[0] - end < 24000 for v in live),
        remarks24=sum(v[0] - end < 24000 for v in during(remarks)),
        safe_ms=sum(stops),
        safe_max=max(stops, default=0),
        entry_capacity=next(v[4] for v in reversed(young) if v[0] < end),
    )
    samples = defaultdict(list)
    for line in (wd / "trace.tsv").read_text().splitlines():
        if line.startswith(("frame\t", "tick\t")):
            key, t, n = line.split("\t")
            samples[key].append(int(n) / 1e6)
            if key == "frame":
                samples["early" if int(t) <= 8_000_000_000 else "late"].append(
                    int(n) / 1e6
                )
                if int(t) <= 35_000_000_000:
                    samples["approach"].append(int(n) / 1e6)
    if record["mode"] == "world":
        require(samples["frame"] and samples["tick"], "missing samples")
        require(sum(samples["frame"]) >= 60_000, "short traversal")
        out["fps"] = len(samples["frame"]) * 1000 / sum(samples["frame"])
    for key, values in samples.items():
        values.sort()
        require(min(values) > 0, "zero duration")
        out[key + "_n"] = len(values)
        for p in (95, 99):
            out[key + str(p)] = values[math.ceil(p * len(values) / 100) - 1]
        for ms in (16.67, 33.33, 50):
            out[key + "_" + str(int(ms))] = sum(v > ms for v in values)
        out[key + "_max"] = max(values)
    return out


STARTUP = [
    (
        "class loading",
        r"BuiltinClassLoader|URLClassLoader|JarVerifier|ClassLoaders?\$|SecureClassLoader|ZipFile\$Source",
    ),
    (
        "loader and mods",
        r"org\.spongepowered|net\.fabricmc\.loader.*(discovery|KnotClass|transformer|mapping)|cpw\.mods\..*(Transform|Service|ClassLoader)|net\.neoforged\.fml|ModDiscover|ClassReader",
    ),
    ("shaders", r"Shader|Glsl|Spirv|GLSL|PipelineCache"),
    ("fonts", r"font\.|Font|Glyph|Unihex"),
    ("textures", r"Atlas|Sprite|Texture|Mip(map|Map)|NativeImage|Stitcher"),
    ("models", r"Model|BlockStateDefinition|\.model\.|\.blockstates\.|FaceBakery"),
    (
        "packs and I/O",
        r"PackResources|ResourceManager|ResourceProvider|\.packs\.|ZipFile|JarFile|FileInputStream",
    ),
    (
        "bootstrap and states",
        r"Registry|\.registries\.|server\.Bootstrap|ClientBootstrap|StateHolder|StateDefinition|BlockBehaviour|\.block\.|\.shapes\.",
    ),
    ("data fixers", r"datafix|DataFix|DataVersion"),
    ("graphics and window", r"glfw|blaze3d|lwjgl|vulkan"),
    ("audio", r"Sound|Audio|OpenAL"),
]
PLAY = [
    (
        "palettes",
        r"PalettedContainer|\.chunk\.\w*Palette\b|SimpleBitStorage|ZeroBitStorage",
    ),
    ("collisions", r"BlockCollisions|CollisionGetter|\.phys\.shapes\.|\.phys\.AABB"),
    ("lighting", r"LightEngine|SkyLight|BlockLight|LightSection|\.lighting\."),
    (
        "chunk gen",
        r"\.levelgen\.|ChunkGenerator|NoiseChunk|WorldGen|ChunkStatusTasks|ChunkGeneration",
    ),
    (
        "meshing",
        r"SectionCompiler|SectionRender|SectionBuffer|ChunkBuilder|MeshBuilder|ModelBlockRenderer|ChunkRender|SectionMesh",
    ),
    (
        "chunk storage",
        r"ChunkSerializer|ChunkStorage|RegionFile|ChunkSave|SerializableChunk|IOWorker",
    ),
    (
        "chunk management",
        r"ChunkMap|ChunkHolder|ChunkCache|DistanceManager|TicketStorage",
    ),
    ("spawning", r"NaturalSpawner|MobSpawn|SpawnPlacements|Spawner|SpawnState"),
    (
        "blocks and fluids",
        r"LevelTicks|ScheduledTick|ServerLevel#tickChunk|\.material\.|BlockBehaviour|LiquidBlock|\.level\.block\.",
    ),
    (
        "entities and AI",
        r"\.world\.entity\.|\.ai\.|EntityTick|PathFinder|\.pathfinder\.",
    ),
    ("GUI", r"\.gui\.|GuiRenderer|Font"),
    ("rendering", r"\.renderer\.|blaze3d|lwjgl|vulkan|\.render\."),
    ("network", r"\.network\.|netty"),
    ("data and codecs", r"\.nbt\.|\.serialization\.|\.codec\."),
]


def class_names(profile):
    if profile not in ("v21", "fabric", "fabric-plus"):
        return {}
    mappings = (SOURCE / "mappings/1.21.1.txt").read_text().splitlines()
    names = {
        b: a
        for row in mappings
        if row and row[0] not in " #"
        for a, b in [row[:-1].split(" -> ")]
    }
    if not profile.startswith("fabric"):
        return names
    with ZipFile(
        LIBS / "net/fabricmc/intermediary/1.21.1/intermediary-1.21.1.jar"
    ) as jar:
        tiny = jar.read("mappings/mappings.tiny").decode().splitlines()
    return {
        b.replace("/", "."): names[a]
        for row in tiny
        if row.startswith("CLASS\t")
        for _, a, b in [row.split()]
        if a in names
    }


@cache
def category(startup, owner):
    groups = STARTUP if startup else PLAY
    return next((name for name, regex in groups if re.search(regex, owner)), None)


def profile(wd, record):
    game = json.loads(
        (
            SOURCE / ("26.4.1.json" if record["profile"] == "v26" else "1.21.1.json")
        ).read_text()
    )
    names = class_names(record["profile"])
    stats = defaultdict(Counter)
    gc = Counter()
    owners = defaultdict(Counter)
    verification = Counter()
    command = [
        game["java"],
        "-Xmx384M",
        "-cp",
        LAB / "driver.jar",
        "bench.Profile",
        wd / "profile.jfr",
    ]
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True) as reader:
        for line in reader.stdout:
            ms, kind, value, *stack = line.rstrip().split("\t")
            ms = int(ms)
            if record["mode"] == "menu":
                if ms > record["options"]:
                    continue
                phase = "startup"
            elif record["world"] <= ms < record["pause"]:
                phase = "play"
            else:
                continue
            if kind == "gc":
                gc["pause_ms"] += int(value) / 1e6
                gc["collections"] += 1
                continue
            thread = stack.pop(0)
            if thread == "Workload":
                continue
            if phase == "startup" and any(
                "JarVerifier" in c or "ManifestEntryVerifier" in c for c in stack
            ):
                verification[kind] += int(value)
            if phase == "play":
                # JFR can retain the original name of the thread running Minecraft.run.
                phase = {
                    "main": "client",
                    "Render thread": "client",
                    "Server thread": "server",
                }.get(thread, "worker")
            # Charge the closest classified frame, never a launcher at the base of every stack.
            bucket = "other"
            for frame in stack:
                cls, _, method = frame.partition("#")
                owner = names.get(cls, cls)
                if owner.startswith("bench."):
                    break
                label = category(
                    phase == "startup",
                    owner + ("#tickChunk" if method == "tickChunk" else ""),
                )
                if label:
                    bucket = label
                    break
            key = phase + "/" + kind
            stats[key][bucket] += int(value)
            if stack:
                leaf, _, method = stack[0].partition("#")
                owners[key][names.get(leaf, leaf) + "#" + method] += int(value)
        require(reader.wait() == 0, "recording read failed")
    phases = ["startup"] if record["mode"] == "menu" else ["client", "server", "worker"]
    require(
        gc
        and all(
            stats[f"{phase}/{kind}"] for phase in phases for kind in ("cpu", "alloc")
        ),
        "incomplete recording",
    )
    return {
        "counts": stats,
        "gc": gc,
        "verification": verification,
        "leaves": {k: v.most_common(30) for k, v in owners.items()},
    }


if __name__ == "__main__":
    groups = defaultdict(list)
    for result in sorted((LAB / "runs").glob("*/result.json")):
        wd = result.parent
        record = json.loads(result.read_text())
        if record["jfr"]:
            data = profile(wd, record)
        else:
            data = summary(wd)
            if record["mode"] == "world" or record["mode"] == "menu":
                machine = "small" if record["small"] else record["profile"]
                phase = record["mode"] if record["warm"] else "cold"
                groups[f"{machine}/{record['arm']}/{phase}"].append((wd.name, data))
        (wd / "metrics.json").write_text(json.dumps(data, indent=2))
    # Each launch carries equal weight, even if a faster client presents more frames.
    timings = {}
    for key, runs in groups.items():
        fields = set.intersection(*(set(data) for _, data in runs))
        grouped = {
            field: median(data[field] for _, data in runs)
            for field in sorted(fields)
            if all(isinstance(data[field], (int, float)) for _, data in runs)
        }
        timings[key] = {"trials": [name for name, _ in runs], "medians": grouped}
    (LAB / "timings.json").write_text(json.dumps(timings, indent=2))
