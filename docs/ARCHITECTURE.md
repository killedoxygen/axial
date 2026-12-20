# Architecture

Axial is one desktop process: a Tauri shell hosts the Preact interface, which talks to an in-process HTTP API on loopback.

| Path | Role |
|---|---|
| `apps/desktop` | Tauri shell: windows, native sign-in, updater, Discord presence and process lifetime. |
| `apps/api` | Authenticated loopback HTTP API; thin adapters over `core/app`. Also runs headless (`task dev:api`). |
| `core/app` | Application features, one module per feature (`install`, `launch`, `instances`, `content`, `composition`, `accounts`, `settings`, ...). Owns SQLite state, OS-keyring credentials, operation recovery and the public wire types. |
| `core/minecraft` | Minecraft and loader domain: version metadata, downloads, Java runtimes, loader installers and processors, managed game-file publication. |
| `runtime` | Reserved for the [planned compatibility compiler](RUNTIME.md). Production launches currently use the installed client or loader. |
| `core/fs` | Capability-scoped filesystem: root/lease admission, staged writes, atomic promotion, observation windows and crash-recoverable file effects. |
| `core/resource` | Process-wide physical work admission (worker and I/O budgets). |
| `frontend` | Preact interface. `frontend/src/generated` holds wire types generated from `core/app` (`task contracts:generate`). |
| `acceptance` | Integration fixtures, fake providers, and [launcher and game benchmarks](../acceptance/bench/README.md). |
| `scripts` | Build, release, dependency-policy and asset-provenance tooling. |

## Key rules

- Each behaviour, piece of state and wire contract has one owner module. HTTP routes do not contain product logic.
- All game-file writes go through `core/fs` capabilities: stage, verify, then promote. Interrupted operations are settled on the next start from their durable records.
- Wire types are generated from Rust; the frontend never hand-mirrors backend state.

## Game integration

The launcher starts the installed Minecraft client or its configured loader. The [launch coordinator](../core/app/src/launch/coordinator.rs) owns admission, prepares verified native libraries and revalidates the launch receipt immediately before spawn. Preflight can warm the same native files under the background work budget. A running session retains its receipts through process and output settlement.

[Quick Play](../core/app/src/launch/quick_play.rs) uses the destination arguments advertised by the installed version. A launch request or boot log alone cannot confirm world entry. Existing confirmed destinations remain readable. Ordinary launches supply no in-game timing or world-entry signal.

The [runtime design](RUNTIME.md) describes the planned compiler. The optimization preference is stored independently of catalog availability. Until a compiled implementation qualifies, both settings use the original game path. Download checkpoints and bounded preparation storage remain available without a connection to the game.
