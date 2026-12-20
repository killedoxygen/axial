"""Audit closed disposable worlds. Read Anvil palettes and entity records without changing the save."""

import io
import json
import sys
import zlib
from collections import Counter
from pathlib import Path

import nbtlib


def chunks(folder):
    for path in folder.glob("*.mca"):
        with path.open("rb") as region:
            entries = region.read(4096)
            for i in range(0, 4096, 4):
                offset = int.from_bytes(entries[i : i + 3], "big")
                if not offset:
                    continue
                region.seek(offset * 4096)
                length = int.from_bytes(region.read(4), "big")
                if region.read(1) != b"\x02" or not 1 < length <= 255 * 4096:
                    raise ValueError(f"Unexpected region entry in {path}")
                yield nbtlib.File.parse(
                    io.BytesIO(zlib.decompress(region.read(length - 1)))
                )


def audit(save):
    base = (
        save / "dimensions/minecraft/overworld"
        if (save / "dimensions/minecraft/overworld/region").is_dir()
        else save
    )
    blocks, biomes, structures, entities = Counter(), Counter(), Counter(), Counter()
    heights = []
    for chunk in chunks(base / "region"):
        if chunk.get("status", chunk.get("Status")) != "minecraft:full":
            continue
        top = -5
        for section in chunk["sections"]:
            biomes.update(map(str, section["biomes"]["palette"]))
            palette = {
                str(b if isinstance(b, str) else b.get("Name", b.get("")))
                for b in section["block_states"]["palette"]
            }
            blocks.update(palette)
            if palette - {"minecraft:air", "minecraft:cave_air", "minecraft:void_air"}:
                top = max(top, int(section["Y"]))
        heights.append(top)
        for key, value in chunk.get("structures", {}).get("starts", {}).items():
            if value.get("id") != "INVALID":
                structures[str(key)] += 1
    for chunk in chunks(base / "entities"):
        entities.update(str(e["id"]) for e in chunk.get("Entities", []))
    result = {
        "chunks": len(heights),
        "top_sections": [min(heights), max(heights)],
        "biomes": biomes,
        "structures": structures,
        "entities": entities,
        "water": blocks["minecraft:water"],
        "caves": blocks["minecraft:cave_air"],
    }
    return result


if __name__ == "__main__":
    for name in sys.argv[1:]:
        root = Path(".run-logs/m1-baseline/runs") / name
        stats = audit(root / "saves/bench")
        (root / "terrain.json").write_text(json.dumps(stats, indent=2))
        print(name, stats)
