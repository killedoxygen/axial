# Measuring startup and gameplay

Use a separate Axial profile and the release API. The driver installs and starts real games. It stops each one through Axial and waits until the process tree and its output have ended and the session has a report. Use a copy of a world. Keep the JSONL in the ignored run logs, because it can contain instance names and game logs.

Use the same physical machine, power mode, game release, loader, display settings, pack set and world copy in each pair. Keep the profile ID stable across builds. Record storage type, available RAM, CPU, GPU, OS, power state, cache state and network conditions with each run. Restricting a JVM on a powerful machine only simulates the processor and heap constraints.

| Profile | Hardware | Workloads |
|---|---|---|
| windows-hdd | Low core count, mechanical storage, 8 GB or less | Cold install, interrupted transfer, repair, direct world |
| windows-igpu | Shared graphics memory, mobile CPU | Warm launch, idle launcher, frame and tick tails |
| mac-arm | Apple Silicon with local storage | Cold install, native libraries, menu, direct world |
| desktop-nvme | High core count and dedicated graphics | Throughput, parallel verification, menu, direct world |

Use a fresh output file for every invocation. The Python driver works with the local browser API. PowerShell also supports instance listing and ordinary launch on Windows. Shut the API down after each run.

```sh
python3 acceptance/bench/measure.py --base "$BASE" --profile "$MACHINE" \
  --case clean-26.4.1 --install 26.4.1 --output .run-logs/clean.jsonl
python3 acceptance/bench/measure.py --base "$BASE" --profile "$MACHINE" \
  --case world-26.4.1 --instance "$INSTANCE" --world bench --launches 20 \
  --output .run-logs/candidate.jsonl
python3 acceptance/bench/compare.py .run-logs/baseline.jsonl .run-logs/candidate.jsonl
```

For clean runs start with a new profile, including empty Java and download caches. Repeating an install on an existing profile measures repair. Measure interrupted transfers separately and compare bytes actually fetched. For warm runs first complete one launch and wait for settlement. Alternate control and candidate, keep cold and warm runs in separate files, and use at least 20 matching samples for a tail comparison. Each instance measurement includes the HTTP request. A request to prepare an instance can be put off, which the comparison prints separately. An answer without a retry delay doesn't prove that every cache was filled.

For a player who clicks Play immediately, restart the API with an already installed instance. Use its recorded ID with `--instance "$INSTANCE" --immediate --launches 1` and a separate case name. This skips preparation, list and detail requests. Each run needs a fresh process. Quick Play still requires a detail response to select the installed version.

Pass `--baseline .run-logs/baseline.jsonl` to the Python driver to compare after the last session. Keep the hardware profile, world, observation mode, heap and performance mode identical. Launcher metrics retain their noise floors and default 10% tolerance.

The API records when the game has started and how long the process took to appear. It can't tell whether the player is in the world. For Quick Play, use a copy of a save and allow sufficient time with `--settle-seconds`. The optional `--launcher-pid` sample measures launcher CPU and RSS after that delay. It requires psutil.

## Minecraft baseline on Apple Silicon

Use a copy of a test library and a graphical session, and run nothing else that needs the processor. Start from the repository root. The games run with a made-up offline player, a home folder of their own and no network. The launcher is not part of this measurement.

The runner needs an Axial library at `.run-logs/rc-matrix/test-games` and a sibling `test-games.fixture` containing its absolute path. It reads two materialized Minecraft 1.21.1 manifests, Fabric 0.20.1 and NeoForge 21.1.268. The [fixture reader](game/fixtures.py) checks their exact digests, the declared library bytes, logging files, client, asset indexes and Java versions. The existing NeoForge materialization supplies the patched client. Fabric populates its remap cache on first launch.

Supply the vanilla benchmark inputs under `.run-logs/performance`. Each of `26.4.1.json` and `1.21.1.json` contains an absolute path to the managed Java executable in `java`, the absolute macOS classpath with the verified client last in `cp`, and the numeric asset index in `index`. Include the corresponding `assets` tree and Mojang's client mappings in `mappings/1.21.1.txt`. Don't commit these files or the JARs made from them.

The [mod lock](game/mods.lock) pins each Modrinth file by URL and SHA-512. Content profiles include Waystones, Farmer's Delight, YUNG's Better Mineshafts, libraries and utilities. The plus profiles add Sodium, Lithium, FerriteCore and ModernFix. Fetching these fixtures downloads the locked files from Modrinth into the ignored lab.

```sh
bench=acceptance/bench/game
python3 -B "$bench/prepare.py" --fetch --packages
python3 -B "$bench/play.py" v26 create terrain26
python3 -B "$bench/play.py" v21 create terrain21
python3 -B "$bench/matrix.py" cold
python3 -B "$bench/matrix.py" menu
python3 -B "$bench/matrix.py" world
python3 -B "$bench/matrix.py" profile
python3 -B "$bench/matrix.py" reopen
python3 -B "$bench/report.py"
```

All commands require Python 3.11 or newer. For a terrain inventory install nbtlib and run `python3 -B acceptance/bench/game/terrain.py terrain26 terrain21`. Run each phase serially. Use fresh run IDs and preserve failed saves and ownership files. The runner refuses to overwrite a run. Reuse an existing successful run with `--resume` only with the same inputs and driver.

[Play.java](game/Play.java) calls the entry point of the game, waits for its client loop and runs actions on the game's threads. The menu trial activates Options and waits for its screen. The world trial uses the manifest's singleplayer argument and a new copy of the closed survival world. It presses forward and jump and turns the camera. Then it pauses, resumes, saves and quits. Reopen runs use the same loader and mods, because a modded save needs them.

Use the same closed saves throughout a comparison. Seed 42 supplies the inlet and beach used by the 62-second route. Initial spawn, mobs and collisions can vary. Check the positions in `trace.tsv`, the distance and chunk span. Report shorter traversals even if they clear the three-boundary minimum. The first 35 seconds cover the approach to the bank.

The constrained trials compare the signed install with a signed repack, unsigned DEFLATED and STORED archives, a whole-package overlay and direct native reuse. Reopen uses the original signed client for all six variants. Never distribute the test archives, because they contain Mojang's code.

The trace separates first observed client loop, initial reload completion, title readiness, Options response and world control. `reload_done` comes from the overlay's reload future. If `reload_late` is set, the future had already completed when it was first seen, and the time is only an upper bound. The click handler returns at `click_handled`. Report elapsed time in dispatch separately from the wait for the next screen observation. Report the interval from reload to Options separately so that changing a transition cannot count as faster resource processing.

The times exclude the launcher, the display and the input device. The first menu run starts with empty instance caches. OS file caches, installed libraries and pre-existing NeoForge materialization remain warm. Fabric warm trials verify the remapped JAR digest and modification time. A JVM with two visible processors and a 1,536 MiB heap still shares the full host scheduler.

The standalone 26.4.1 driver sets a 128 MiB initial metadata threshold. Managed Play checks memory headroom first, and Vanilla JVM mode omits the setting even with automatic optimization enabled. `metadata_prior` counts metadata-triggered young collections before Options or world entry. Check G1's resize decisions in `pauses.log` before attributing a change in `entry_capacity` to those collections.

The isolated driver gives each trial a fresh Java temporary directory. On macOS, LWJGL can take long to load newly extracted libraries. To measure a repeated launch, keep one directory for each arm across its trials and report those trials separately.

The game records frame intervals after limiting. The driver reads the original frame and tick rings and checks interval coverage. Early samples end at eight seconds. Count raw gaps above 16.67 and 33.33 ms separately. At a 60 FPS cap, small timing variations can cross the first threshold without losing an entire frame. CPU seconds and peak RSS cover the child process through shutdown.

The first tick count depends on how long the loading overlay stayed up. The driver recovers the earlier ticks from the game's ring. `tick` keeps its original meaning and covers the ticks after that first count. `join` covers ticks below 30 and `sustained` covers ticks 30 to 1,229. Compare those two between arms, because the overlay cannot shorten them. `join` is missing if the trace does not begin at tick 1.

`first_frame_ms` and `first_frame_nanos` place frame time zero on the wall clock and on `System.nanoTime()`. The GC log uses the same wall clock. `frame_33_gc` counts the frames above 33.33 ms that overlap a collection, and `entry_delay` is the time from `world` to frame time zero. `crossing_peak` averages the longest frame around each chunk border and `crossings` counts the borders.

The runner samples the wall clock every 10 ms into `supervisor.json`. Gaps of 40 ms or more during the traversal mean that the whole host stalled. `host_gaps` lists the start, the length and the longest overlapping frame of each one, for every arm. A trial with a gap stays in the medians. Report it with the result.

JFR trials run separately. [Profile.java](game/Profile.java) reads execution samples, weighted allocation samples and GC pause sums. [report.py](game/report.py) maps obfuscated stack owners and assigns each stack to the first matching category. CPU shares cover sampled Java execution, excluding native driver time and waiting. Allocation weights are estimates. Check unmatched stacks, raw counts and separate worker-thread work before choosing a subsystem. Two repeats only show where to look.

Read `.run-logs/m1-baseline/timings.json` for medians of individual trials and `runs/<id>/metrics.json` for per-run counters or JFR categories. Frame and tick percentiles use nearest ranks in milliseconds. GC counters distinguish the first JVM young pause (`young`) from the first during play (`first_pause`). The inclusive JAR verification counters overlap the startup categories.
