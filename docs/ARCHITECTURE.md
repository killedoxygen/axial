# Architecture

Axial is one desktop process: a Tauri shell hosts the Preact interface, which talks to an in-process HTTP API on loopback.

| Path | Role |
|---|---|
| `apps/desktop` | Tauri shell: windows, native sign-in, updater, Discord presence and shutdown. |
| `apps/api` | The loopback HTTP API over `core/app`. Also runs without the desktop app (`task dev:api`). |
| `core/app` | Application features, one module per feature (`install`, `launch`, `instances`, `content`, `accounts`, `settings`, ...). Also holds the SQLite database, the sealed sign-ins (their key is in the system keyring), the recovery of interrupted work and the wire types. |
| `core/minecraft` | Minecraft and its loaders: version metadata, downloads, Java runtimes, loader installers and processors, the installation of game files. |
| `runtime` | The [compiler](../runtime/README.md) that makes games start faster, and the Java code that runs in the game. |
| `core/fs` | Files: who may use a folder, staged writes and atomic moves. |
| `core/resource` | Limits for work on the processor and the disk, shared by the whole process. |
| `frontend` | Preact interface. `frontend/src/generated` holds wire types generated from `core/app` (`task contracts:generate`). |
| `acceptance` | Test fixtures, a fake Java and [benchmarks for the launcher and the game](../acceptance/bench/README.md). |
| `scripts` | Release packaging and the app icons. |

## Key rules

- Each behaviour, piece of state and wire type belongs to one module. HTTP routes contain no product logic.
- A game file is right when its hash is. An installation leaves what is right, downloads the rest beside the library and moves it to its place, and records the version last. An interrupted one goes on at the next start.
- A stored record names an instance's folder by its ID. It never holds a disk or file number: a copy, a restored backup and sometimes a restart change those. Only caches may compare them, because they are rebuilt.
- Wire types are generated from Rust, and the frontend doesn't copy them by hand.

## Starting a game

The [launch coordinator](../core/app/src/launch/coordinator.rs) gets the account, the files, the Java and the native libraries ready and builds the command. The files of the command are checked again right before the start. When an instance is selected, most of this can happen ahead of Play. The native libraries stay until the process and its output have ended.

The [guard](../core/app/src/guard/mod.rs) looks at every mod file once before any Java reads it, for Play, for launches that are prepared ahead and for test starts. It never runs the file. A file that does what stealers do and that nobody published on Modrinth waits until the player allows or disables it.

[Quick Play](../core/app/src/launch/quick_play.rs) uses the arguments that the installed version knows. Axial doesn't learn whether the player reached the world.

With `Optimize automatically` on, Axial [prepares a faster start](RUNTIME.md) in the background. The original command is always built too. If the prepared files no longer fit, the game starts with the original command. If a file of the original command is wrong, the launch is refused. When a prepared game crashes before its title, [the session](../core/app/src/launch/supervise.rs) starts it once more with the original command.
