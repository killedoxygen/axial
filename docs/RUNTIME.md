# Game runtime

Axial builds a **Minecraft compatibility compiler** that turns write-once subsystem implementations into direct, verified executable code for both **vanilla** and **modloaders** (Fabric, Quilt, Forge, NeoForge).

> **Current status.** The [offline compiler](../runtime/README.md) resolves five capability families and emits state construction. Explicit qualification builds can select local vanilla composition or loader-native linking. Normal Play uses the installed client and loader until the performance and compatibility gates pass.

## Core architecture

Three clean layers separate game algorithms, version translation, and delivery:

### 1. Write-once subsystems

- Write each game subsystem **once** against a small, typed internal contract owned by that subsystem: exchanged data, valid lifetime, thread ownership, and failure semantics.
- Keep concrete types inside each subsystem. Never put Minecraft version numbers, obfuscated names, loader branches, or instruction-pattern patching in subsystem code.
- A subsystem owns its initialization, storage, updates, reload, and disposal. Replace tightly coupled owners together.
- Every replacement must work with the old implementation absent—through first load, pack reload, dimension change, save, and clean shutdown.
- Java is the first implementation language. Keep boundaries coarse (for example, changed sections with lighting, neighbors, and resource generation) so future native Rust subsystems—such as a full renderer or mesher—plug behind the same contracts without per-block, per-vertex, or per-draw FFI crossings.

### 2. Compatibility compiler

Separate what ships in Axial from what runs locally:

- **Ships in Axial (release-time):** the compiler, structural discovery rules, and write-once subsystem templates. Never distribute Mojang-derived bytecode.
- **Runs locally (preparation-time):** indexes the verified installed client, its dependencies, and available mappings (Mojmap, Intermediary, SRG) **without loading game classes**.
- **Map each verified build once:** resolve symbols from mappings, types, inheritance, and structural relationships, sharing resolutions across every subsystem. No hand-maintained per-version TSVs or hardcoded per-build class hash lists.
- **Compile direct calls:** emit direct bytecode calls for mechanical name/signature differences and use shared source adapters only where semantics or ordering genuinely differ. Require unique resolution and behavioral tests before approving a binding.
- **Independent capability selection:** if a prerequisite is missing, ambiguous, or changed, exclude only that capability and its dependents. Unaffected subsystems compile and link independently. Every active operation has exactly one owner.

### 3. Two delivery backends from the same compiled subsystems

- **Vanilla — local deterministic composition:** during optional preparation, link the selected compiled subsystems into an immutable, content-addressed local executable with an Axial entry point. Leave the signed Minecraft installation untouched. Verify linkage, binary contracts, reflective and serialized identities, services, native bindings, and signer rules before atomic publication through `core/fs`. Keep the executable separate from credentials, preferences, saves, and disposable cache data. Run with no runtime `-javaagent` transformer.
- **Modloaders (Fabric, Quilt, Forge, NeoForge) — loader-native structural linking:** preserve the loader's entry point, mod set, and transformation pipeline. The launcher stages a thin loader-native linker via launch arguments (such as `addMods` on Fabric/Quilt or a ModLauncher transformation service on Forge/NeoForge) and **never writes to or mutates the user's `mods/` directory**. Inside the loader's own pipeline—after remapping and access transforms, with full visibility of Mixins and other transformers—each subsystem checks its structural ownership contract before class definition:
  - Uncontested owner → link the compiled whole subsystem.
  - Contested owner or dependency a later transformer can invalidate → yield that coupled group cleanly to the loader.
  - Never infer safety from a list of known mods or from checks run after exit.

## Launcher ownership and fallback

Rust owns installation, authorization, compilation, publication, invalidation, launch receipts, process lifetime, and crash recovery.

- **One runtime selection:** native library reuse, bounded preparation cache exchange, and diagnostics bind to the selected runtime's capability set—never to version special cases or legacy bridge flags.
- **Zero release lag:** the official [catalog](../core/app/src/catalog/mod.rs) stays independent of compiler coverage. New Mojang releases install and launch immediately on the ordinary path; installation and Play never wait for optional compilation.
- **`Optimize automatically` switch:**
  - **Off:** launch the untouched original client or configured loader with zero Axial game code and zero launcher-staged mod arguments.
  - **On:** the [launch coordinator](../core/app/src/launch/coordinator.rs) admits only a complete, verified compiled artifact bound to exact inputs (client, loader, dependencies, Java target, compiler, and implementation digests) and revalidates it through the launch receipt immediately before spawn. Record actual selection separately from user preference.
  - Any unavailable, unmapped, or invalidated optimization falls back cleanly to an independently admitted original launch with full ordinary account, Java, installation, and file validation. Never switch implementations mid-session or retry a game that already started.

## RC 1 scope and non-goals

### In scope for RC 1

- **Vanilla:** modern active releases (`1.20.1`, `1.21.1`, `26.4.1`, expanding naturally through structural discovery without a legacy 105-release table blocking the design).
- **Modloaders:** Fabric, Quilt, Forge, and NeoForge on modern generations (`1.20.1`, `1.21.1`, and `26.x` as loaders exist).
- **Subsystems:**
  - Startup, registry, and block/fluid state construction (eliminating intermediate state-table churn and duplicate shape/collision storage).
  - Resource reload, pack indexing, model loading/baking, font/texture I/O, and a generalized, content-addressed warm preparation cache across vanilla and modloaders.
  - Generalized launcher-side LWJGL native reuse once verified across platforms and loaders.
  - **1–2 profile-proven whole gameplay subsystems** chosen strictly from real-world and real-modpack JFR profiles (targeting real double-digit frame, tick, or allocation costs).

### Deferred (keep boundaries ready, zero architectural drag)

- Full terrain/world renderer replacement (Sodium-class or native Rust GL/Vulkan renderer).
- Coarse-grained native Rust game subsystems behind the same typed contracts.
- Legacy Minecraft and modloader generations (`1.12.2`–`1.19.4`).

### Abandoned — hard guardrails

- Keeping, extending, or maintaining compatibility with the old `runtime/bridge.jar` / `releases.tsv` bridge.
- JVM AOT/CDS class archives (`--aot`) and chasing sub-2 s launches (~3 s vanilla and multi-second modded launch wins without AOT are the goal).
- External `-javaagent` modloader injectors, hand-pinned SHA-256 TSVs, or post-exit safety checks.
- Flat-world creative flyovers, uncapped-FPS callback counts, unprofiled micro-tweaks, exotic GC tuning, or autonomous multi-wave subagent swarms without an approved target.

## Milestones

Execute sequentially. Stop and review with the owner at each milestone boundary before starting the next.

- [x] **M1 — Clean slate and real-workload baseline.** Commits `ec48db26`, `1c9e21b6` and `56c14d17` retained verified installation, preflight and UI work, retired the bridge and added the [game benchmark](../acceptance/bench/README.md#minecraft-baseline-on-apple-silicon). The 2026-12-20 Apple Silicon run covered 78 launches including 24 survival traversals and 12 reopens on vanilla and Fabric and NeoForge packs. Signing work and the phase of the first gameplay GC differed across layouts. The JVM rejected mixed signers in one package. Two trials per layout cannot establish gameplay parity. Keep packaging qualification in M3 and M6.
- [x] **M2 — Compatibility compiler core.** On 2026-12-20, all five [contracts](../runtime/compiler/Families.java) resolved on each of seven inputs. The [state implementation](../runtime/template/StateSpace.java) produced identical class and manifest bytes on repeat compilation per input. The [registry probe](../runtime/proof/Registry.java) matched stock under `-Xverify:all` on each target JVM. See the [reproduction steps](../runtime/README.md#registry-proof) and coverage below.
- [x] **M3 — Delivery backends and launcher adoption for qualification.** The [delivery owner](../core/app/src/launch/delivery.rs) checks pinned receipts, revalidates input bindings and falls back before spawn. Seven targets reproduced byte-for-byte, and 13 isolated world launches saved and exited cleanly. See [verified coverage and limitations](#m3-verification-scope). Automatic production enrollment remains disabled.
- [ ] **M4 — RC 1 initialization & preparation subsystems.** Implement and qualify the whole startup/registry/state, resource/model/preparation cache, and generalized LWJGL native-reuse subsystems across Vanilla and all four loaders.
- [ ] **M5 — Profile-proven gameplay subsystems.** Implement and qualify 1–2 whole gameplay subsystems justified by M1's JFR profiles across Vanilla and all four loaders.
- [ ] **M6 — Full RC qualification.** Pass every release gate below simultaneously across vanilla and modded profiles before cutting the RC.

### M2 verification scope

| Game | Tested profiles | JVM | Block / fluid states | Transitions | Cached collision shapes | Missing-property errors |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 26.4.1 | Vanilla | 25 | 37,840 / 33 | 587,044 | 37,601 | 2,628 |
| 1.21.1 | Vanilla, Fabric 0.20.1, NeoForge 21.1.268 | 21 | 26,684 / 37 | 425,566 | 26,505 | 2,130 |
| 1.20.1 | Vanilla, Quilt 0.30.2, Forge 47.4.28 | 17 | 24,135 / 37 | 390,700 | 23,956 | 2,016 |

Counts are per profile. Vanilla used isolated registry bootstrap. Each loader ran its own startup through the title screen with an empty mod folder. The compiler replaces state enumeration, creation and transition wiring. Minecraft owns property codecs, state accessors and collision-cache initialization. The probe compares registry order and IDs, property domains, transition identity, missing-property behavior and raw collision-box coordinates. It normalizes the per-process object identity embedded in fluid exception text.

Only state construction emits bytecode. The other four families resolve contracts. The M2 refusal cases used observed class differences as compiler inputs.

### M3 verification scope

The [delivery owner](../core/app/src/launch/delivery.rs) prepares immutable artifacts through the managed library. The [qualification driver](../core/app/examples/delivery.rs) uses that same command selection and pre-spawn digest check on isolated fixture arguments. The ordinary launcher retains account, installation, Java and process admission. Only a build with `test-support` can supply a compiled receipt to the launch coordinator. Normal builds retain the original command regardless of the optimization preference.

The 2026-12-20 Apple Silicon checks used the M2 profiles. Two preparations per target produced the same artifact and receipt digests. The compiler ran on managed Java 17, 21 and 25. The signed installation remained unchanged.

| Profile | Observed selection |
| --- | --- |
| Vanilla 26.4.1 and 1.21.1 | Composed client, followed by original-client save reopen |
| Vanilla 1.20.1 | Composition and selection only |
| Fabric, Quilt, Forge and NeoForge with empty mod folders | Linked |
| Fabric with 13 content mods | Yielded to a Mixin |
| Fabric with 17 mods | Yielded to a Mixin |
| NeoForge with 12 content mods | Linked |
| NeoForge with 16 mods | Yielded to an access transformer |
| Fabric with optimization off | Original loader and unchanged command |

Both expanded packs added Sodium, Lithium, FerriteCore and ModernFix. A yield records the first observed conflict in the coupled state contract. It does not identify a responsible mod. The loader adapters depend on access to loader and Mixin metadata. Unreadable metadata declines the capability. No mod names enter that decision.

The live checks cover world entry, save and normal exit. The 1.21.1 and 26.4.1 profiles used disposable survival saves. Quilt and Forge used existing 1.20.1 test worlds with a registry transcript comparison. These checks cover one host and the listed loader builds. Desktop Play timing, unknown transformer pipelines, sustained gameplay, GC behaviour and performance across devices remain open.

## Release gates

Compare stock against candidate with matched JVM settings, visuals, packs, hardware, and input probes.

- **Launch:** material, repeatable warm Play-to-interactive improvement on both vanilla (~3 s class without AOT) and real modpacks (warm loader remap caches). Report cold launch, preparation, and rebuild costs separately. Shorter animations and work deferred into gameplay earn no credit.
- **Gameplay:** zero regressions on real non-flat survival and traversal workloads with realistic frame pacing across first input, early and sustained frame gaps, server ticks, CPU, and peak memory on both low-end and high-end hardware. Every gameplay replacement must prove a measured net win; a startup gain never offsets a gameplay regression.
- **Correctness & compatibility:** exact registry IDs, state transitions, shapes, resource/pack override and reload-failure recovery, save/reopen parity in stock Minecraft, clean coexistence with popular optimization and content mods, untouched `mods/` and signed installs, and verified fallback when disabled or unsupported. See [acceptance benchmarks](../acceptance/bench/README.md).
