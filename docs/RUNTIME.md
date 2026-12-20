# Game runtime

Axial builds a **Minecraft compatibility compiler** that turns write-once subsystem implementations into direct, verified executable code for both **vanilla** and **modloaders** (Fabric, Quilt, Forge, NeoForge).

> **Current status.** The [offline compiler](../runtime/README.md) emits independent state, initialization, resource and preparation capabilities. Explicit qualification builds can select local vanilla composition or loader-native linking. Normal Play uses the installed client and loader until the performance and compatibility gates pass.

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
- [ ] **M4 — RC 1 initialization and preparation.** [The qualification build](#m4-verification-scope) improves vanilla startup. All four packs launched more slowly through the release driver. Gameplay parity remains unproven.
- [ ] **M5 — Profile-proven gameplay subsystems.** Implement and qualify 1–2 whole gameplay subsystems justified by M1's JFR profiles across Vanilla and all four loaders.
- [ ] **M6 — Full RC qualification.** Pass every release gate below simultaneously across vanilla and modded profiles before cutting the RC.

### M2 verification scope

| Game | Tested profiles | JVM | Block / fluid states | Transitions | Cached collision shapes | Missing-property errors |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 26.4.1 | Vanilla | 25 | 37,840 / 33 | 587,044 | 37,601 | 2,628 |
| 1.21.1 | Vanilla, Fabric 0.20.1, NeoForge 21.1.268 | 21 | 26,684 / 37 | 425,566 | 26,505 | 2,130 |
| 1.20.1 | Vanilla, Quilt 0.30.2, Forge 47.4.28 | 17 | 24,135 / 37 | 390,700 | 23,956 | 2,016 |

Counts are per profile. Vanilla used isolated registry bootstrap. Each loader ran its own startup through the title screen with an empty mod folder. The compiler replaces state enumeration, creation and transition wiring. Minecraft owns property codecs, state accessors and collision-cache initialization. The probe compares registry order and IDs, property domains, transition identity, missing-property behavior and raw collision-box coordinates. It normalizes the per-process object identity embedded in fluid exception text.

At M2 only state construction emitted bytecode. The other four families resolved contracts. The M2 refusal cases used observed class differences as compiler inputs.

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

### M4 verification scope

**Qualification failed on modpack launch time. Gameplay parity remains open.** The compiler emits independent initialization capabilities. The loader [guard](../runtime/link/Guard.java) checks the active definition and its binary dependencies. A conflict excludes that capability and its dependents. Vanilla can compose several owners together. A loader that offers one definition at a time declines a coupled multi-owner replacement.

- The state grid now builds table transitions directly. Indexed states share transition rows. Table layouts share immutable key indices and keep separate mutable cells. Minecraft retains its wall and collision caches. The compiler has no general proof that modded shape functions are pure.
- [Initialization](../runtime/compiler/InitialReload.java) preserves the narration and error branches. Native and data-fixer overlap requires the explicit native bootstrap boundary. It was present on 26.4.1. No fade durations changed.
- [Resource](../runtime/compiler/Resources.java) and [model](../runtime/compiler/Models.java) implementations bind separately. Older mipmap and model layouts keep their original code where the newer contracts do not match. ZIP enumeration reuses the listing of an open archive. It does not index a modloader's virtual filesystem.
- [Preparation](../runtime/README.md#first-reload) uses a receipt-scoped, bounded first-reload exchange. Built-in paths, ordered model trees, glyph rows, visibility masks and winding permutations are disposable. Live objects, registry references, dynamic suppliers and atlas binding stay with the game. A loader conflict can disable the exchange while other operations remain linked.

The Fabric API block-state Mixin targeted a domain class the old constructor contract did not need. The 13-mod profile now links state construction. The 17-mod profile modifies the actual definition and yields. Both NeoForge profiles yield archive enumeration to an access transformer. The 12-mod profile permits state construction. The 16-mod profile yields it.

On 2026-12-20, two compilations per target produced identical artifacts and receipts. Stock and selected runs under `-Xverify:all` matched on all seven M2 targets. The checks covered registry order, transitions, errors, cached collision boxes, six mip levels, Unihex samples and multibyte reader behavior. A model override changed the baked output, removal reversed the change and restoration reproduced it. All three vanilla versions repeated the comparison with warm snapshots.

| Game | Clean loaders checked alongside vanilla | Block states | Quads per pass |
| --- | --- | ---: | ---: |
| 26.4.1 | — | 37,840 | 974,644 |
| 1.21.1 | Fabric, NeoForge | 26,684 | 641,890 |
| 1.20.1 | Quilt, Forge | 24,135 | 590,222 |

These are output comparisons. A link can yield or an input can use the original path. In particular, clean Fabric and Quilt load the model owner before its reader prerequisite. Both retained the original model parser. The content and coexistence packs have separate launch and survival checks.

#### Apple Silicon observations

The table compares M1 stock with the final M4 release driver. Each cell gives stock → M4 median milliseconds to the Options screen after a title click, across two warm launches per arm. The command column includes driver startup and receipt verification. The JVM column uses the first GC timestamp minus JVM uptime as the origin. Desktop Play remains unmeasured.

| Profile | From command | From JVM | Command time change |
| --- | ---: | ---: | ---: |
| 26.4.1 host | 8462 → 7709 | 8448 → 7319 | −8.9% |
| 26.4.1 constrained | 8670 → 8176 | 8656 → 7782 | −5.7% |
| 1.21.1 | 6525 → 6045 | 6511 → 5720 | −7.4% |
| Fabric 13 | 7910 → 8232 | 7896 → 7884 | +4.1% |
| Fabric 17 | 7760 → 8202 | 7746 → 7842 | +5.7% |
| NeoForge 12 | 8504 → 8936 | 8490 → 8438 | +5.1% |
| NeoForge 16 | 8836 → 9546 | 8821 → 9048 | +8.0% |

Verification and process setup took 326–499 ms before the JVM started. None of the four packs admitted initial reload overlap or model recipes. The preparation exchange linked on NeoForge 12 alone among the packs. Even excluding the driver, the modded gains were small or negative.

Separate JFR recordings estimated 16.1–34.7% lower startup allocation on vanilla. The Fabric and NeoForge content packs allocated 9.2% and 11.5% less. The coexistence packs changed by +1.7% on Fabric and −2.6% on NeoForge. Each estimate uses a single recording per arm. On the 26.4.1 host, median response to the injected Options click increased from 35 to 64 ms.

The survival comparison uses one final M4 traversal and two historical stock traversals per profile on the same Mac. Each route covers 62 seconds on non-flat terrain at a 60 FPS cap. The constrained profile limits Java to two processors and 1,536 MiB. This does not reproduce physical low-end hardware.

On 26.4.1, the host recorded two early frame intervals above 50 ms against none in stock. The constrained profile had no intervals above 33.33 ms but its tick p99 rose from 14.7 to 16.0 ms. One run cannot establish causation or certify parity. Direct LWJGL reuse had mixed results in separate trials and remains disabled.

All seven saves reopened, saved again and exited normally with the original client and corresponding mod set. The benchmark checked mod files by digest, inode and modification time. NeoForge 16 also recorded a late frame gap and a server tick above 50 ms. Both measures remained below 50 ms in its stock controls. Keep automatic adoption off until real packs show repeatable launch gains and the gameplay and compatibility gates pass together.

## Release gates

Compare stock against candidate with matched JVM settings, visuals, packs, hardware, and input probes.

- **Launch:** material, repeatable warm Play-to-interactive improvement on both vanilla (~3 s class without AOT) and real modpacks (warm loader remap caches). Report cold launch, preparation, and rebuild costs separately. Shorter animations and work deferred into gameplay earn no credit.
- **Gameplay:** zero regressions on real non-flat survival and traversal workloads with realistic frame pacing across first input, early and sustained frame gaps, server ticks, CPU, and peak memory on both low-end and high-end hardware. Every gameplay replacement must prove a measured net win; a startup gain never offsets a gameplay regression.
- **Correctness & compatibility:** exact registry IDs, state transitions, shapes, resource/pack override and reload-failure recovery, save/reopen parity in stock Minecraft, clean coexistence with popular optimization and content mods, untouched `mods/` and signed installs, and verified fallback when disabled or unsupported. See [acceptance benchmarks](../acceptance/bench/README.md).
