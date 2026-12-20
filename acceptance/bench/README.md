# Measuring startup and gameplay

Use an isolated Axial profile and the release API. The driver installs or starts real software. It stops each game through the session owner and requires process-tree settlement, output drainage and a report from that session. Use a disposable copy of a world. Keep raw JSONL in the ignored run logs because it can contain instance names and sanitized game logs.

Use the same physical machine, power mode, game release, loader, display settings, pack set and world copy in each pair. Keep the profile ID stable across builds. Record storage type, available RAM, CPU, GPU, OS, power state, cache state and network conditions with each run. Restricting a JVM on a powerful machine only simulates the processor and heap constraints.

| Profile | Hardware | Workloads |
|---|---|---|
| windows-hdd | Low core count, mechanical storage, 8 GB or less | Cold install, interrupted transfer, repair, direct world |
| windows-igpu | Shared graphics memory, mobile CPU | Warm launch, idle launcher, frame and tick tails |
| mac-arm | Apple Silicon with local storage | Cold install, native libraries, menu, direct world |
| desktop-nvme | High core count and dedicated graphics | Throughput, parallel verification, menu, direct world |

Use a fresh output file for every invocation. The Python driver works with the local browser API. PowerShell also supports instance listing and ordinary launch on Windows. The driver reads the bootstrap response in memory. Keep the API process under its existing owner and shut it down after each run.

```sh
python3 acceptance/bench/measure.py --base "$BASE" --profile "$MACHINE" \
  --case clean-26.4.1 --install 26.4.1 --output .run-logs/clean.jsonl
python3 acceptance/bench/measure.py --base "$BASE" --profile "$MACHINE" \
  --case world-26.4.1 --instance "$INSTANCE" --world bench --launches 20 \
  --output .run-logs/candidate.jsonl
python3 acceptance/bench/compare.py .run-logs/baseline.jsonl .run-logs/candidate.jsonl
```

For clean runs start with a new profile, including empty Java and download caches. Repeating an install on an existing profile measures repair. Measure interrupted transfers separately and compare bytes actually fetched. For warm runs first complete one launch and wait for settlement. Alternate control and candidate, keep cold and warm runs in separate files, and use at least 20 matching samples for a tail comparison. Each instance measurement includes transport and projection. An idle preparation request is opportunistic. The comparison prints each deferral separately. A response without a retry delay measures API time and does not prove that every cache was populated.

For a player who clicks Play immediately, restart the API with an already installed instance. Use its recorded ID with `--instance "$INSTANCE" --immediate --launches 1` and a separate case name. This skips preparation, list and detail requests. Each run needs a fresh process. Quick Play still requires a detail response to select the installed version.

Pass `--baseline .run-logs/baseline.jsonl` to the Python driver to compare after the final session settles. Each launch requires a live boot observation, settlement and a report from the same session. Keep the hardware profile, world, observation mode, heap and performance mode identical. Launcher metrics retain their noise floors and default 10% tolerance. Gameplay timing has no such allowance. Comparisons flag any increase in the median or nearest-rank p95 and require 20 independent sessions for gameplay. A flag calls for a repeat and investigation before rollout.

Ordinary `--world` runs wait for world entry. To sample 200 client frame intervals and 100 client ticks, start the API with `AXIAL_GAMEPLAY_DIAGNOSTICS=1` and add `--diagnostics` to the driver. Compare only like modes. These short diagnostic samples cannot establish gameplay parity.

## Independent gameplay runs

[play.py](play.py) runs a pinned vanilla 26.4.1 client with a [test observer](Play.java) in both arms. Use Python 3.11+ with psutil, the ASM 9.9.1 jar used for bridge builds, an installed JDK 25 and the game's matching local assets and libraries. Supply a local JSON file with `java` pointing to the Java executable, `cp` containing the platform-separated classpath of jars and `index` naming the installed asset index. For world runs use a closed disposable save. Only `--travel` requires creative flight and clear space above the player. The driver takes one copy and restores a fresh world and options for each process.

```sh
python3 acceptance/bench/play.py --game "$GAME" --assets "$ASSETS" --asm "$ASM" \
  --world "$FIXTURE" --travel --seconds 90 --cache warm --pairs 20 --gate \
  --output .run-logs/travel-warm
```

By default the control has no Axial bridge. Use `--reference` for a previous bridge jar and `--bridge` for a candidate. The JVM uses default compilation thresholds. This isolates bridge effects from launcher preflight and JVM policy. Repeat with `--small` for two JVM-visible processors and 1536 MiB, and without `--travel` for stationary play. The preparation modes are `off` (default), `cold` (empty exchange) and `warm` (reuse one snapshot from a separate primer per build). Each pair reverses order from the last. Use `--gate` for a 20-pair regression check. Even a passing result covers only this fixture. Creative flight and direct JVM launches cannot qualify the [runtime release](../../docs/RUNTIME.md#release-gates).

The probe records the first return from surface presentation, the first loaded frame without an overlay, two consecutive playable frames and the response to opening and closing the pause screen. Travel holds forward in flight and measures time to the first presented frame with horizontal displacement. This excludes physical input, scanout and panel latency. The first eight seconds and sustained play have separate frame intervals, render work, missed deadlines and integrated server tick distributions. The host delay is a 100 ms timer's overshoot on the observing process. It includes OS timer coalescing. Raw samples, build identities, the input save and session summaries stay in the output directory. Failed sessions retain their private saves.

Both disposable profiles limit inactive rendering only when minimized because simulated key states do not reset Minecraft's physical input timer. A change to the frame limit during sampling invalidates the run. The gate also flags increases in the worst observed pause across sessions. Review the raw timestamps in `gameplay.tsv`, `host.tsv` and `pauses.log` together before attributing a stall to a change.

After each world run the driver writes `stalls.jsonl`. Each row records a gap longer than one 60 Hz frame and the JVM safepoints near it. The game clock and the JVM log have millisecond resolution, so the comparison allows one millisecond at either edge. A nearby pause can explain part of a gap. It does not establish causality. All gaps count toward the gate.

The paired median is the median of candidate minus control within each pair. The report also counts how often the candidate was higher. These diagnostics leave the release thresholds unchanged. Separate runs of the launcher benchmark have no pairing.

`host.tsv` records sample time in epoch milliseconds, resident bytes, cumulative process CPU seconds, timer wake time in epoch milliseconds and overshoot in milliseconds. Use samples bracketing each milestone to bound CPU time. The JVM processor limit leaves other cores available to the OS scheduler, compiler and collector. Two CPU seconds of work per second of elapsed time would saturate two real cores.

After the process exits, the driver checks the final server shutdown, all three dimension save messages, fresh level metadata, persisted player data and the player's departure count. A world gate also reopens a copy of the final candidate save with stock Minecraft. That extra session must finish the same route, save again and advance the same player's history. It stays out of the timings.

Run the same world with `--from-title` to test ordinary Play separately. The observer clicks Singleplayer, waits for the isolated world list and calls the selected entry's join action. Both title and world signals are required from an instrumented client. Without this option the driver uses Quick Play and requires only the world signal. Compare like routes.

### Menu response

Use `--menu` in place of `--world` and omit `--travel`. The probe waits for a presented title with no overlay, clicks the active Options button through the screen's mouse handler and waits for a presentation with Options open. `menu_ms` starts before process creation. `click_ms` starts at dispatch. These measurements exclude launcher preflight and physical input latency.

```sh
python3 acceptance/bench/play.py --game "$GAME" --assets "$ASSETS" --asm "$ASM" \
  --menu --cache warm --pairs 2 --output .run-logs/menu-warm
```

### Native libraries and JVM settings

On Apple Silicon, add `--prepared-natives` to reproduce the launcher's flat LWJGL directory from the trusted benchmark jars. Both arms get the directory on the JNI search path. The candidate also uses it directly and omits the eleven native classifiers from its classpath. The run fails if the candidate extracts new dynamic libraries. Use the same bridge on both sides to isolate this change. The launcher's separate native fixture test checks admission against the installed manifest.

Use `--managed` instead to compare clients under the same launcher settings. Both arms use the [Java 25 metadata collection threshold](../../core/app/src/launch/jvm.rs) and on Apple Silicon both use the prepared LWJGL directory directly. Keep the profile fixed across comparisons. The benchmark still launches Java directly and excludes launcher preflight.

## Interpretation

- The webview records User Timing entries named `axial.play.feedback` and `axial.play.readiness`. The first is a rendering opportunity after Play and the second is the selected launch-action lookup. Their goals are under 16 ms and 2 ms. Neither measures the duration of a complete filesystem inspection. API-only runs cannot measure these UI events.
- The API measures request receipt to spawn on a monotonic clock. A UI request can also include the elapsed time before API receipt, estimated from the client wall clock. The warm Play-to-spawn target is under 100 ms. Java discovery includes provisioning if needed, so only existing-runtime samples qualify for the under 5 ms goal.
- Boot log detection, first title draw and an interactive menu are separate events. Request-to-world combines process creation and the independently measured time until the player is present without a menu or overlay. When an actual UI click was recorded, play-to-world also includes the client interval. A direct world run that visits the title screen fails even if the player subsequently enters a world.
- For a local world run, pass the release API process ID with `--launcher-pid` and install `psutil` in the measurement environment. After the gameplay milestone the driver pauses its own polling for five seconds and records the original process's CPU time per second and ending RSS. Set `--idle-seconds` to an identical interval on both builds. A replaced process or exited game invalidates the run. This excludes separate webview processes, the JVM, GPU work and input latency. The launch report separately records preparation memory.
