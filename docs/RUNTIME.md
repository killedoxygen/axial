# Game runtime

Axial builds a **Minecraft compatibility compiler** that turns write-once subsystem implementations into direct, verified executable code for both **vanilla** and **modloaders** (Fabric, Quilt, Forge, NeoForge).

> **RC 1 is on hold.** The API and desktop share [automatic enrollment](../core/app/src/launch/delivery/enrollment.rs) when built with the [pinned compiler](../runtime/README.md#build-and-test). Default builds omit it. The [M6 measurements](#m6-launcher-qualification) show faster launch and lower sampled allocation alongside worse frame pacing and higher constrained memory use.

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
- [x] **M3 — Delivery backends and launcher adoption for qualification.** The [delivery owner](../core/app/src/launch/delivery.rs) checks pinned receipts, revalidates input bindings and falls back before spawn. Seven targets reproduced byte-for-byte, and 13 isolated world launches saved and exited cleanly. See [verified coverage and limitations](#m3-verification-scope). M6 adds automatic enrollment to bundled builds.
- [ ] **M4 — RC 1 initialization and preparation.** [The qualification build](#m4-verification-scope) reaches Options sooner on vanilla and four packs. The three-second target, consistent modpack workload savings and gameplay parity remain open.
- [ ] **M5 — Profile-proven gameplay subsystems.** [The qualification build](#m5-verification-scope) cuts palette allocation, but frame and server tick regressions remain.
- [x] **M6 — Launcher integration.** Verified compiler packaging, background preparation, native reuse, fallback, loader coexistence and stock save reopens on Apple Silicon.
- [ ] **M6 — RC qualification.** The [launcher matrix](#m6-launcher-qualification) failed the gameplay gate. Keep release and legacy expansion paused.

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

**M4 qualification.** These measurements used the Rust delivery driver, isolated game directories and a local compiler artifact. They excluded desktop account and intent admission.

- The [delivery owner](../core/app/src/launch/delivery/compiler.rs) verifies a pinned receipt with a revision witness for every input and the compiled artifact. Unknown or changed evidence requires hashing. Admission and final selection still check the exact files. Local vanilla artifacts store class entries uncompressed. The signed installation stays intact.
- The [loader guard](../runtime/link/Guard.java) checks required members against [pending and applied Mixins](../runtime/link/Conflicts.java) and access changes. [Live method comparison](../runtime/link/Members.java) still rejects changed bodies and same-owner helpers. Unknown selectors and opaque plugins cause refusal. Fabric 13 linked 15 capabilities and NeoForge 12 linked 21. Their expanded packs linked 10 and 9 respectively. A Fabric bootstrap redirect still prevents bootstrap and dependent wall changes.
- [State geometry](../runtime/compiler/Geometry.java) reuses the order of support types in a private read-only loop and evaluates the original bounds predicate directly. Minecraft builds each state's cache and owns every collision shape and support array. Both expanded packs modified this owner and kept their own implementation.
- [Speech](../runtime/compiler/Speech.java) is independent of pack selection. With narration enabled, the device check still precedes pack opening. Explicit availability queries initialize the real device. Automatic screen narration can avoid native setup while disabled.
- ZIP enumeration and multipart predicates now share the [initial preparation lifetime](../runtime/support/Preparation.java) with model, font, pixel, shader and winding data. Completion clears the active reference and joins the exchange worker. No VM archive, custom worker pool or direct native dispatch path is enabled.

#### Apple Silicon observations

The 2026-12-20 M4c run alternated three warm pairs per profile with stable native paths for both arms. Values are median milliseconds from the outer command, stock → candidate. The constrained profile exposes two processors and 1,536 MiB to Java on the same host. The initial transition is shorter after a successful reload. Only the reload column measures gains up to resource completion.

| Profile | Reload completed | Options opened | World control |
|---|---:|---:|---:|
| 26.4.1 | 4,673 → 3,342 | 6,911 → 3,956 | 8,378 → 6,060 |
| 26.4.1 constrained | 5,263 → 3,774 | 7,408 → 4,334 | 8,976 → 6,721 |
| 1.21.1 | 3,746 → 2,779 | 5,847 → 3,057 | 6,201 → 4,834 |
| Fabric 13 | 5,226 → 4,810 | 7,333 → 5,088 | 7,708 → 6,939 |
| NeoForge 12 | 5,936 → 5,208 | 8,015 → 5,480 | 8,407 → 7,904 |
| Fabric 17 | 5,049 → 5,122 | 7,151 → 5,402 | 7,688 → 7,235 |
| NeoForge 16 | 6,263 → 6,263 | 8,342 → 6,550 | 8,873 → 8,960 |

Neither vanilla release reached Options under three seconds. A separate 26.4.1 trace spent 465 of 589 post-reload milliseconds in a native Vulkan binding. Fabric 17 regressed at reload and NeoForge 16 regressed at world entry. Startup allocation estimates fell by 40% on 26.4.1, 53% on 1.21.1, 13% on Fabric 13 and 16% on NeoForge 12. Each estimate uses one JFR per arm.

#### Correctness and gameplay

All seven builds reproduced the same artifacts and receipts. Stock and selected JVMs with full verification matched on registry transitions, collision and cached occlusion bounds, wall outlines, support flags, texture mipmaps, font decoding and all three model passes with pack overrides removed and restored. A separate forced reload failure removed the test pack and produced matching baked models after one retry on all seven targets. Eight narration-enabled launches opened the real speech engine before reload. The tests cover these exact clients and loaders.

All 21 pairs ran 62-second non-flat survival traversals. All seven optimized saves reopened, saved again and exited under the corresponding stock client. The mod file sets, digests, inodes and modification times stayed unchanged.

**Gameplay does not pass.** Gaps above 33.33 ms rose from 51 to 55 and gaps above 50 ms rose from one to three. On constrained 26.4.1, tick p99 rose from 13.18 to 15.27 ms and cumulative GC pauses from 332 to 382 ms. Both increased in every pair despite a smaller heap at entry. On the full host, median GC pauses were nearly equal but tick p99 rose from 15.77 to 18.96 ms. NeoForge 12 tick p95 increased in two pairs and fell in one. These results leave M4 unqualified for automatic selection.

## M5 verification scope

**M5 qualification.** The [compiler](../runtime/compiler/Methods.java) binds complete methods after checking signatures, invocation kind, destination access and ownership. Only [packing and uniform enumeration](../runtime/template/Storage.java) remain in gameplay qualification. The game owns palette reads, mutations, growth, copying, collision queries, iteration and motion. The compact writer keeps one-based identity IDs in primitive arrays and retains the generic path for foreign storage.

M5 originally specialized live access and three collision systems. Its Fabric 13 tick p99 increased in every pair. M5b removed those replacements. In a separate two-pair comparison, a direct full-block contact test changed weighted vanilla collision allocations from 629 to 626 MiB while process CPU and tick p99 increased in both pairs. Both real modpacks declined that test because of entity mixins. The prototype was discarded before qualification.

On 2026-12-20 all seven targets reproduced their artifacts and passed full JVM verification against stock, including registry and shape observations, [palette and collision comparisons](../runtime/proof/Gameplay.java), twelve saved sections, three model passes and forced reload rollback. All seven optimized saves reopened and saved in stock clients. The four clean loaders linked storage. Fabric 17 and NeoForge 16 yielded it on structural conflicts.

### M5b results

Three interleaved pairs per profile used a closed, non-flat survival save and a 62-second route on one Apple Silicon Mac. The constrained JVM saw two processors and a 1.5 GiB heap. It shared the host scheduler. Options measures the outer qualification command to an observed screen change. This includes presentation changes and excludes desktop Play. Values are medians except for cumulative frame counts.

| Stock → M5b | Warm Options, s | Tick p99, ms | GC pauses, ms | Frames over 33.33 ms | Peak RSS, MiB |
|---|---|---|---|---|---|
| 26.4.1 | 6.89 → 3.92 | 18.07 → 16.35 | 181 → 174 | 2 → 0 | 1540 → 1393 |
| 26.4.1 constrained | 7.51 → 4.31 | 14.76 → 13.54 | 372 → 342 | 0 → 0 | 1360 → 1287 |
| 1.21.1 | 5.78 → 3.09 | 19.38 → 18.43 | 238 → 204 | 16 → 13 | 1668 → 1578 |
| Fabric 13 | 7.31 → 5.02 | 18.46 → 18.79 | 216 → 222 | 15 → 8 | 1780 → 1737 |
| NeoForge 12 | 8.03 → 5.58 | 24.27 → 20.35 | 259 → 247 | 14 → 9 | 1832 → 1786 |
| Fabric 17 | 7.09 → 5.37 | 17.31 → 17.75 | 192 → 183 | 4 → 4 | 1513 → 1579 |
| NeoForge 16 | 8.23 → 6.54 | 18.28 → 18.80 | 204 → 222 | 2 → 8 | 1572 → 1525 |

Separate gameplay recordings showed 59–82% lower sampled palette allocation and 5–17% lower total allocation across the five profiles using storage. Peak RSS fell in 14 of their 15 timing pairs. One 26.4.1 candidate traversed 110 blocks against 160 on stock. The primary table retains it.

Stock and M5b have the same 25-byte indexed read on every target. Fabric 13 and NeoForge 12 still recorded 121 and 101 additional worker samples attributed to palette methods. Of those increases, 121 and 98 occurred on stacks containing `BiomeManager`. Total samples through that caller fell on both packs. Sampling alone cannot establish extra CPU time or a JIT cause. In four interleaved NeoForge rounds, median paired reload completion was 15.5 and 21 ms later than M4c on the 12- and 16-mod packs. The earlier cross-session differences of 121 and 130 ms did not reproduce as a consistent penalty.

**Gameplay does not pass.** Fabric 13 and NeoForge 16 tick p99 rose in all three pairs. A separate comparison against M4c improved Fabric 13 tick p99 twice and worsened it once, leaving the cause unresolved. NeoForge 12 had an early 52.4 ms frame. The expanded packs showed regressions even though they retained their own storage. Keep automatic selection off. The local reports at `.run-logs/m5-gameplay/report.md` and `.run-logs/m5b-gameplay/report.md` retain the individual observations, comparisons and limitations.

## M6 launcher qualification

On 2026-12-20 the local API handled installation and launch through the shared production coordinator. An isolated release build added the same observer to both arms after selection. The caller set the instance preference and used normal launch intents, including a version-bound Quick Play destination for traversal. This covers the launcher from the API request onward. Desktop rendering and account sign-in time are outside the measurement.

**Delivery passed on the test host.** A cold request used the installed game. The background owner waited for idle time, verified the inputs and published the artifact and receipt. Median warm lookup took 5–10 ms. The full pre-JVM interval remained above 100 ms. Stock selection excluded all staged game code, additional native properties and the preparation exchange. Replacing the composed 1.21.1 JAR caused original selection and refused publication over the conflicting bytes. With the file moved aside, the next cold run reproduced the artifact in 2.162 s and the following Play selected it. Runtime choice and fallback reason are recorded in the existing launch report.

**Correctness passed for the seven tested targets.** Vanilla 1.20.1, 1.21.1 and 26.4.1, Quilt 0.30.2 and Forge 47.4.28 on 1.20.1, and Fabric 0.20.1 and NeoForge 21.1.268 on 1.21.1 matched stock under full JVM verification. Checks covered registry transitions, wall and support geometry, occlusion, palette storage, saved sections, network and NBT, resource overrides, model output and forced reload rollback. All seven gameplay profiles reopened and saved in stock. Installed clients, metadata and per-trial mod JAR identities, bytes and timestamps were unchanged. The expanded packs yielded palette storage to an access widener or access transformer. Platform naming tests cover x86-64 and ARM64 on macOS, Windows and Linux. Live native dispatch was tested only on Apple Silicon.

Elapsed times below start at the launch request, in seconds. Each row compares stock → bundled over three interleaved pairs per endpoint. Gameplay used three pairs of 62-second non-flat survival traversals at a 60 FPS cap. Tick p99 and peak RSS are medians, gaps are totals. The ×2 JVM had two visible processors and a 1.5 GiB heap on the same host. Traversal distance varied, particularly on 26.4.1. All runs are retained in the comparison.

| Profile | Reload | Options | World | Tick p99 ms | Gaps >33.33 ms | Peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1.21.1 | 3.790 → 2.679 | 5.892 → 2.947 | 6.221 → 4.579 | 18.11 → 15.00 | 9 → 5 | 1593 → 1588 |
| 26.4.1 | 4.721 → 3.329 | 6.947 → 3.906 | 8.231 → 6.050 | 15.73 → 15.58 | 0 → 1 | 1542 → 1425 |
| 26.4.1 ×2 | 5.354 → 3.682 | 7.558 → 4.239 | 8.913 → 6.492 | 13.44 → 13.44 | 0 → 5 | 1356 → 1542 |
| Fabric 13 | 5.024 → 4.569 | 7.114 → 4.841 | 7.606 → 6.725 | 16.50 → 17.68 | 11 → 8 | 1764 → 1743 |
| NeoForge 12 | 5.803 → 5.076 | 7.884 → 5.352 | 8.295 → 7.591 | 17.78 → 18.87 | 7 → 10 | 1866 → 1761 |
| Fabric 17 | 4.901 → 4.893 | 7.009 → 5.176 | 7.557 → 7.132 | 15.64 → 15.11 | 1 → 0 | 1510 → 1480 |
| NeoForge 16 | 6.131 → 6.074 | 8.206 → 6.373 | 8.714 → 8.715 | 17.62 → 17.35 | 1 → 4 | 1604 → 1568 |

**Gameplay failed.** Gaps above 33.33 ms rose from 29 to 33. The only gap above 50 ms occurred with the constrained candidate. Two selected runs entered the world with 885–887 MiB of heap capacity, against 512–553 MiB on stock. The five constrained gaps had no logged GC pause ending in their intervals within 2 ms. The cause remains unresolved. Separate JFR pairs showed lower sampled palette allocation in all five profiles using the replacement. That result cannot establish frame or tick parity. Expanded packs gained most of their visible time after reload. Only vanilla 1.21.1 reached a sub-three-second median from request to Options. The individual times were 3.013, 2.944 and 2.947 seconds. All three reached Options within three seconds of the JVM spawn boundary.

## Release gates

Compare stock against candidate with matched JVM settings, visuals, packs, hardware, and input probes.

- **Launch:** material, repeatable warm Play-to-interactive improvement on both vanilla (~3 s class without AOT) and real modpacks (warm loader remap caches). Report cold launch, preparation, and rebuild costs separately. Shorter animations and work deferred into gameplay earn no credit.
- **Gameplay:** zero regressions on real non-flat survival and traversal workloads with realistic frame pacing across first input, early and sustained frame gaps, server ticks, CPU, and peak memory on both low-end and high-end hardware. Every gameplay replacement must prove a measured net win; a startup gain never offsets a gameplay regression.
- **Correctness & compatibility:** exact registry IDs, state transitions, shapes, resource/pack override and reload-failure recovery, save/reopen parity in stock Minecraft, clean coexistence with popular optimization and content mods, untouched `mods/` and signed installs, and verified fallback when disabled or unsupported. See [acceptance benchmarks](../acceptance/bench/README.md).
