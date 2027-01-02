# How launching works

Axial contains a compiler that rewrites parts of Minecraft so that it starts faster. It runs on the player's computer, in the background after an install or a change of mods, and reads the installed files. Axial contains nothing of Mojang's code.

- **Without a loader** the compiler writes a changed copy of the client beside the installation, which stays as Mojang signed it.
- **With a loader** the installed loader runs once ahead of Play, with every mod, and Axial keeps the classes that it made. The compiler changes those. Code that a mod changed is left alone, except for edits that only concern one call. Nothing is written to the player's `mods` folder.

The compiler finds each place by the structure of the code, never by a version number, an obfuscated name or a list of known mods. If a place is missing or ambiguous, that change is left out.

## When the original command runs

- **`Optimize automatically` is off.**
- **The release needs a Java older than 21.** [Of the older releases](../core/app/src/launch/coordinator.rs), only 1.8.9 without mods and Forge 1.20.1 get a prepared start for now. The compiler can prepare the others too, but on Windows plain 1.12.2, Forge 1.16.5 with 8 mods, plain 1.20.1 and Fabric 1.20.1 with 42 mods then drew fewer or longer pictures in a world.
- **The player chose a Java or added Java arguments.**
- **Nothing is prepared yet, or something has changed since.** The start doesn't wait. Preparation follows once no game runs. A new Minecraft release can be played at once, whether the compiler knows it or not.
- **The prepared game failed.** If it crashes before its title, the same Play starts it once more with the original command.

## Tried and dropped

- **Storing parsed models** was slower than parsing on Java 8 and saved 19–25 ms of processor time on later clients. Storing fonts, pixel masks, culled faces and face winding saved 11 ms or less each.
- **Replacing block reads and collisions** made the slowest server ticks longer on Fabric with 13 mods.
- **`Bootstrap` beside the creation of the window.** Both write the same static fields.
- **JNA beside LWJGL.** If LWJGL fails to load, its crash report reaches JNA, and two initializers wait for each other. So JNA starts first.
- **Log4j at the entry point** on 1.8.9 and 1.12.2. The game needs its first logger almost at once, so 1.8.9 became 40 ms slower.
- **Training runs and starting the game ahead of Play.** The first Play has to be fast, without a hidden start before it.
- **A Java agent in Play.**

## Build

The compiler needs Python 3.10 or newer and a JDK 21 in `JAVA_HOME`. Local builds of Axial leave it out unless the variable is set.

```sh
python3 -B runtime/build.py test
python3 -B runtime/build.py bundle
export AXIAL_RUNTIME_COMPILER="$PWD/.run-logs/m2-compiler/compiler.jar"
```

`runtime/compiler.sha256` pins the result. `runtime/proof.py` compares a changed client with the original one.

## Measurements

Seconds until the last texture atlas of the title screen, with `Optimize automatically` on and off. On an M4, from the request:

| Installation | First Play | Later Plays | Optimization off |
| --- | --- | --- | --- |
| Vanilla 1.21.11 | 2.0 s | 1.9 s | 4.1 s |
| Vanilla 26.4.1 | 2.3 s | 2.0 s | 4.6 s |
| Fabric 1.21.1, mods | 2.5 s | 2.5 s | 5.0 s |
| Quilt 1.21.1, mods | 3.8 s | 3.8 s | 5.9 s |
| NeoForge 1.21.1, mods | 3.1 s | 3.1 s | 5.8 s |
| NeoForge 1.21.1, 268 mods | 21.7 s | 21.1 s | 26.4–27.2 s |

On GitHub's hosted machines with 2 cores, from the start of Java, with the processor time in brackets:

| Installation | Windows: optimization off | On | Linux: optimization off | On |
| --- | --- | --- | --- | --- |
| Vanilla 26.4.1 | 8.4 s (25) | 2.7 s (7) | 8.8 s (26) | 2.8 s (8) |
| Fabric 1.21.1, 13 mods | 15.1 s (46) | 4.5 s (9) | 9.6 s (30) | 3.2 s (6) |
| NeoForge 1.21.1, 12 mods | 25.4 s (81) | 8.6 s (18) | 10.0 s (33) | 3.2 s (6) |

## Open points

- **The first seconds in a world.** An earlier compiler (`8f0381b0`) had slightly longer frames there on 26.4.1: in eight of ten runs, by a median of 1.41 ms in the slowest hundredth. The cause is not known.
- **Large packs.** The 268-mod NeoForge pack still takes 21 s. What remains is serial work: block models, setup events of the mods, repeated work of the loader and log filters.
- **Forge 1.14.3** can't be installed.
- **Minecraft 26.4.1** waits for Mojang's account server inside its constructor, between 0.1 and 1.3 s.
- **Quilt Loader** needs about 1.5 s for its own scan before the first class.
- **Letters outside ASCII on Windows.** For a user or folder name such as `Größe`, Java 17 and 21 misread the address of each archive, so the image of vanilla before 26.1 holds only the platform. Loaders keep their table and are not affected.
- **Not tested:** Intel Macs, computers with a hard disk, and a real mouse on 1.0–1.5.2.

## Release gates

Compare with the original game, with the same Java settings, packs, hardware and input.

- **Launch:** less than 3 s from Play to the title screen, 2 s where possible, on every version and loader and from the first Play. Report cold starts and the time for the preparation separately. Shorter animations and work that only moves into the game don't count.
- **Gameplay:** no regression in frames, server ticks, processor time or memory, on slow and fast computers, in real worlds and while travelling. A faster start never makes up for a worse game. Every change to gameplay code must show a measured gain.
- **Correctness:** the same registry IDs, state transitions, shapes and resources, also with packs and after a failed reload. The original game opens the saved worlds. Mods and signed files stay as they were. The benchmarks are in `acceptance/bench`.
