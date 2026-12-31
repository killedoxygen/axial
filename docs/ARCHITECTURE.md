# Architecture

Axial is one desktop process: a Tauri shell hosts the Preact interface, which talks to an in-process HTTP API on loopback.

| Path | Role |
|---|---|
| `apps/desktop` | Tauri shell: windows, native sign-in, updater, Discord presence and process lifetime. |
| `apps/api` | Authenticated loopback HTTP API; thin adapters over `core/app`. Also runs headless (`task dev:api`). |
| `core/app` | Application features, one module per feature (`install`, `launch`, `instances`, `content`, `accounts`, `settings`, ...). Owns SQLite state, the sealed sign-ins (their key is in the system keyring), operation recovery and the public wire types. |
| `core/minecraft` | Minecraft and loader domain: version metadata, downloads, Java runtimes, loader installers and processors, the installation of game files. |
| `runtime` | [Compatibility compiler](RUNTIME.md), subsystem templates, local vanilla assembly and loader-native linking. Automatic activation is disabled during qualification. |
| `core/fs` | Capability-scoped filesystem: root/lease admission, staged writes, atomic promotion, and observation windows. |
| `core/resource` | Process-wide physical work admission (worker and I/O budgets). |
| `frontend` | Preact interface. `frontend/src/generated` holds wire types generated from `core/app` (`task contracts:generate`). |
| `acceptance` | Integration fixtures, fake providers, and [launcher and game benchmarks](../acceptance/bench/README.md). |
| `scripts` | Release packaging and the app icons. |

## Key rules

- Each behaviour, piece of state and wire contract has one owner module. HTTP routes do not contain product logic.
- A game file is right when its hash is. An installation leaves what is right, downloads the rest beside the library and moves it to its place, and records the version last. An interrupted one goes on at the next start.
- A durable record names an instance's folder by its ID. It never holds a disk or file number: a copy, a restored backup and sometimes a restart change those. Only caches may compare them, because they are rebuilt.
- Wire types are generated from Rust; the frontend never hand-mirrors backend state.

## Game integration

The launcher starts the installed Minecraft client or its configured loader. The [launch coordinator](../core/app/src/launch/coordinator.rs) owns admission, prepares verified native libraries and revalidates the launch receipt immediately before spawn. Preflight can warm the same native files under the background work budget. A running session retains its receipts through process and output settlement.

The [guard](../core/app/src/guard/mod.rs) looks at every mod file once before any Java reads it, for Play, for launches that are prepared ahead and for test starts. It never runs the file. A file that does what stealers do and that nobody published on Modrinth waits until the player allows or disables it. That unpublished answer is remembered for a day against the file's exact revision, so waiting costs no re-read, re-hash or new question at each launch; it can only keep a file waiting, never let it start, and a changed file is a new revision that is looked at again.

A content page or plan reuses the proof of a managed file whose stamp has not moved, kept in a cache that is rebuilt by hashing again. The stamp carries the change time, so swapping the bytes and restoring the date is seen. Nothing that moves or deletes a file trusts the cache: a change hashes in full where the proof matters.

[Quick Play](../core/app/src/launch/quick_play.rs) uses the destination arguments advertised by the installed version. A launch request or boot log alone cannot confirm world entry. Ordinary launches supply no in-game timing or world-entry signal.

The [delivery owner](../core/app/src/launch/delivery.rs) keeps the original launch plan intact. Admission checks the optimization preference, loader, version, JVM, exact classpath and managed input revisions. The process owner validates the ordinary launch and rechecks the optional artifact immediately before spawn. If the optional proof fails, it selects the original command. If the ordinary proof fails, it refuses the launch. Selection is logged separately from the preference. The [process owner](../core/app/src/launch/supervise.rs) starts a game a second time only if prepared code was in use and the game crashed before its title, once in each Play and with the original command.

The [compiler](../runtime/README.md) runs offline during explicit preparation. Rust publishes a separate immutable JAR and then its receipt through the managed library and keeps the receipt's digest in the metadata store. Neither file grants itself permission to run. The catalog has no dependency on compiler coverage. Normal builds continue to start the installed game while the [release gates](RUNTIME.md#release-gates) are open.
