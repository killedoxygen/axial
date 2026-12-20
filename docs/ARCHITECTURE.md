# Architecture

Axial is one desktop process: a Tauri shell hosts the Preact interface, which talks to an in-process HTTP API on loopback.

| Path | Role |
|---|---|
| `apps/desktop` | Tauri shell: windows, native sign-in, updater, Discord presence and process lifetime. |
| `apps/api` | Authenticated loopback HTTP API; thin adapters over `core/app`. Also runs headless (`task dev:api`). |
| `core/app` | Application features, one module per feature (`install`, `launch`, `instances`, `content`, `composition`, `accounts`, `settings`, ...). Owns SQLite state, OS-keyring credentials, operation recovery and the public wire types. |
| `core/minecraft` | Minecraft and loader domain: version metadata, downloads, Java runtimes, loader installers and processors, managed game-file publication. |
| `runtime` | Optional in-process game integration. The launch planner selects verified profiles. Java adapters bind shared features to specific game classes. |
| `core/fs` | Capability-scoped filesystem: root/lease admission, staged writes, atomic promotion, observation windows and crash-recoverable file effects. |
| `core/resource` | Process-wide physical work admission (worker and I/O budgets). |
| `frontend` | Preact interface. `frontend/src/generated` holds wire types generated from `core/app` (`task contracts:generate`). |
| `acceptance` | Fixtures and fake providers used by integration tests. |
| `scripts` | Build, release, dependency-policy and asset-provenance tooling. |

## Key rules

- Each behaviour, piece of state and wire contract has one owner module. HTTP routes do not contain product logic.
- All game-file writes go through `core/fs` capabilities: stage, verify, then promote. Interrupted operations are settled on the next start from their durable records.
- Wire types are generated from Rust; the frontend never hand-mirrors backend state.

## Game integration

The [launch selector](../core/app/src/launch/integration.rs) admits exact vanilla releases with managed Java, automatic JVM settings and instance optimization enabled. A loader or custom runtime keeps its own launch path. The installer publishes the bundled bridge with the verified native files. Plain and enhanced launches have separate cache entries and the session retains the same directory receipt through exit.

The selector and the [Java adapter](../runtime/src/Target.java) share one [release table](../runtime/releases.tsv). The launcher checks the client, entry point and Java generation. The [build compiler](../runtime/compiler/Client.java) generates menu drawing adapters from this table. It can rediscover the drawing bindings from verified clients without loading game code. The bridge still connects the game's callbacks at runtime, checking each class against its loader, digest and expected edits. See the [runtime decision](RUNTIME.md) for the remaining migration.

The bridge shortens the initial exit animation after resource loading completes. Only releases that build block-face caches at startup get the registry optimization. Its temporary cache is released before play. The menu draws without taking input.

Minecraft owns resource discovery, decoding, reload scheduling and publication. The bridge sizes read buffers, skips redundant font lookups for known preloaded providers and reduces repeated work when generating cutout mipmaps.

The [model adapter](../runtime/src/Baking.java) binds version-specific registration, dependency traversal and face collection to the current reload. Shared unbaked roots are identified by object identity. Each block state keeps its own binding and Minecraft owns the final baked objects. The bridge holds no global resource cache. See [building and verifying the bridge](../runtime/README.md).
