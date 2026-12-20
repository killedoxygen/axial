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

Pass `--baseline .run-logs/baseline.jsonl` to the Python driver to compare after the final session settles. Each launch requires a live boot observation, settlement and a report from the same session. Keep the hardware profile, world, observation mode, heap and performance mode identical. Launcher metrics retain their noise floors and default 10% tolerance.

The API records a live boot observation and the interval to process creation. It cannot confirm world entry or input response. For Quick Play, use a disposable save and allow sufficient time with `--settle-seconds`. The optional `--launcher-pid` sample measures launcher CPU and RSS after that delay. It requires psutil.
