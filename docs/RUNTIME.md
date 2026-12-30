# Game runtime

Axial builds a **Minecraft compatibility compiler** that turns write-once subsystem implementations into direct, verified executable code for both **vanilla** and **modloaders** (Fabric, Quilt, Forge, NeoForge).

> **Qualification is specific to the compiler build.** The current pin adds [linking ahead of Play](#m9-linking-ahead-of-play), which was measured on one Apple Silicon Mac and on [hosted Windows and Linux machines](#windows-and-linux). Compiler `8f0381b0` passed the [M8.7 offline checks](#offline-checks-for-m87) and reached Options sooner in all 33 clean [managed Play pairs](#m87-managed-play) there. **Gameplay qualification remains open.** [M8.5 resource readback](#m85-managed-play) used an older compiler. The [candidate workflow](../.github/workflows/release.yml) embeds the [pinned compiler](../runtime/README.md#build-and-test). Local builds omit it by default. Gameplay on Windows and Linux, Intel Mac runs, physical low-end hardware, online authentication, multiplayer and desktop presentation remain unverified.

The [mapped release expansion](#m7a-mapped-releases) and [historical discovery](#m7b-historical-releases) use structural checks. The compiler recognized all 105 releases in the tested catalog. The JDK accepted the signatures on 79 for local delivery.

## Core architecture

Three clean layers separate game algorithms, version translation, and delivery. A fourth step, [linking](#m9-linking-ahead-of-play), runs the loader itself ahead of Play and keeps the classes that it made:

### 1. Write-once subsystems

- Write each game subsystem **once** against a small, typed internal contract owned by that subsystem: exchanged data, valid lifetime, thread ownership, and failure semantics.
- Keep concrete types inside each subsystem. Never put Minecraft version numbers, obfuscated names, loader branches, or instruction-pattern patching in subsystem code.
- A subsystem owns its initialization, storage, updates, reload, and disposal. Replace tightly coupled owners together.
- Every replacement must work with the old implementation absent—through first load, pack reload, dimension change, save, and clean shutdown.
- Java is the first implementation language. Keep boundaries coarse (for example, changed sections with lighting, neighbors, and resource generation) so future native Rust subsystems—such as a full renderer or mesher—plug behind the same contracts without per-block, per-vertex, or per-draw FFI crossings.

### 2. Compatibility compiler

Separate what ships in Axial from what runs locally:

- **Ships in Axial (release-time):** the compiler, structural discovery rules, and write-once subsystem templates. Never distribute Mojang-derived bytecode.
- **Runs locally (preparation-time):** indexes the verified installed client and its dependencies **without loading game classes**. It uses no mappings.
- **Map each verified build once:** resolve symbols from types, inheritance, and structural relationships, sharing resolutions across every subsystem. No hand-maintained per-version TSVs or hardcoded per-build class hash lists.
- **Compile direct calls:** emit direct bytecode calls for mechanical name/signature differences and use shared source adapters only where semantics or ordering genuinely differ. Require unique resolution and behavioral tests before approving a binding.
- **Independent capability selection:** if a prerequisite is missing, ambiguous, or changed, exclude only that capability and its dependents. Unaffected subsystems compile and link independently. Every active operation has exactly one owner.

### 3. Two ways to the game from the same compiled subsystems

- **Vanilla — local deterministic composition:** during optional preparation, link the selected compiled subsystems into an immutable, content-addressed local executable with an Axial entry point. Leave the signed Minecraft installation untouched. Verify linkage, binary contracts, reflective and serialized identities, services, native bindings, and signer rules before atomic publication through `core/fs`. Keep the executable separate from credentials, preferences, saves, and disposable cache data. Run with no runtime `-javaagent` transformer.
- **Modloaders (Fabric, Quilt, Forge, NeoForge) — changes after the mods:** the loader runs unchanged and does all its work first, ahead of Play, with every mod. The compiler then changes [the classes that came out](../runtime/README.md#changes-after-the-mods). Nothing joins the loader's pipeline and **nothing writes to the user's `mods/` directory**.
  - Code that no mod changed → the compiled subsystem replaces it.
  - Code that a mod changed → only edits that keep everything around one call apply. Every other one yields.
  - Never infer safety from a list of known mods or from checks run after exit.

## Launcher ownership and fallback

Rust owns installation, authorization, compilation, publication, invalidation, launch receipts, process lifetime, and crash recovery.

- Native library reuse and diagnostics follow the selected runtime’s capabilities. Initial reload data stays in the game process.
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
- Releases before official client mappings and loader layouts without a verified delivery contract.

### Abandoned — hard guardrails

- Keeping, extending, or maintaining compatibility with the old `runtime/bridge.jar` / `releases.tsv` bridge.
- Training runs, starting the game ahead of Play and any launch gain that only looks faster. The first Play has to be fast, and gameplay may only improve.
- External `-javaagent` modloader injectors, hand-pinned SHA-256 TSVs, or post-exit safety checks.
- Flat-world creative flyovers, uncapped-FPS callback counts, unprofiled micro-tweaks, exotic GC tuning, or autonomous multi-wave subagent swarms without an approved target.

## Milestones

Execute sequentially. Stop and review with the owner at each milestone boundary before starting the next.

- [x] **M1 — Clean slate and real-workload baseline.** Commits `ec48db26`, `1c9e21b6` and `56c14d17` retained verified installation, preflight and UI work, retired the bridge and added the [game benchmark](../acceptance/bench/README.md#minecraft-baseline-on-apple-silicon). The 2026-12-20 Apple Silicon run covered 78 launches including 24 survival traversals and 12 reopens on vanilla and Fabric and NeoForge packs. Signing work and the phase of the first gameplay GC differed across layouts. The JVM rejected mixed signers in one package. Two trials per layout cannot establish gameplay parity. Keep packaging qualification in M3 and M6.
- [x] **M2 — Compatibility compiler core.** On 2026-12-20, all five [contracts](../runtime/compiler/Families.java) resolved on each of seven inputs. The [state implementation](../runtime/template/StateSpace.java) produced identical class and manifest bytes on repeat compilation per input. The [registry probe](../runtime/proof/Registry.java) matched stock under `-Xverify:all` on each target JVM. See the [reproduction steps](../runtime/README.md#registry-proof) and coverage below.
- [x] **M3 — Delivery backends and launcher adoption for qualification.** The [delivery owner](../core/app/src/launch/delivery.rs) checks pinned receipts, revalidates input bindings and falls back before spawn. Seven targets reproduced byte-for-byte, and 13 isolated world launches saved and exited cleanly. See [verified coverage and limitations](#m3-verification-scope). M6 adds automatic enrollment to bundled builds.
- [x] **M4 — Initialization and preparation.** [Managed Play](#m6c-apple-silicon-qualification) reached Options in 2.968 s on 1.21.1. Reload improved on vanilla and the content packs and was nearly flat on the expanded packs.
- [x] **M5 — Gameplay.** [Palette storage](#m5-verification-scope) reduced sampled allocation on the five profiles using it. See [frame and tick results](#m6c-apple-silicon-qualification) for the limits of this finding.
- [x] **M6 — Launcher integration.** Verified compiler embedding, background preparation, native reuse, fallback, loader coexistence and stock save reopens on Apple Silicon.
- [x] **M6 — RC qualification.** [Apple Silicon qualification](#m6c-apple-silicon-qualification) covers seven correctness targets and seven performance profiles. Legacy expansion remains separate.
- [x] **M7a — Mapped releases.** [Catalog and launcher checks](#m7a-mapped-releases) cover the compatibility expansion. Gameplay qualification remains limited to the evidence below.
- [ ] **M7b — Historical releases.** [Structural discovery](#m7b-historical-releases) covers all 59 earlier clients. Delivery remains unavailable for 26.
- [ ] **M8 — One semantic pipeline.** [Every capability](#m8-semantic-pipeline) resolves from the structure of the client. Call edits can survive unrelated Mixins, and startup classes load ahead of use. [Compiler `8f0381b0`](#offline-checks-for-m87) passed the catalog offline. [M8.7](#m87-managed-play) covers five launch and five traversal profiles. The wider [M8.6 launch matrix](#m86-managed-play) used the previous pin. Resolve the frame, tick and memory differences before qualifying gameplay.

- [ ] **M9 — Linking ahead of Play.** [Every loader](#m9-linking-ahead-of-play) from 1.17 to 26.4.1 links in the background after an install or a change of mods, and vanilla from 1.13 gets a class image. Only releases for Java 21 and later [start that way](../core/app/src/launch/coordinator.rs) for now. The compiler can link the older ones as well, but on Windows plain 1.12.2, Forge 1.16.5 with 8 mods, plain 1.20.1 and Fabric 1.20.1 with 42 mods drew fewer or longer pictures in a world than after their original start. The times below for older releases are from before that decision. The owner reopened class archives and the target of 2 s for this milestone on 2026-12-22. Large packs still spend most of their start in serial work of their mods. [Play by hand](#play-by-hand) worked on 26 installations. Launches also ran on [hosted Windows and Linux machines](#windows-and-linux). Frame and tick measurements, gameplay there and Intel Macs remain open.

### M2 verification scope

| Game | Tested profiles | JVM | Block / fluid states | Transitions | Cached collision shapes | Missing-property errors |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 26.4.1 | Vanilla | 25 | 37,840 / 33 | 587,044 | 37,601 | 2,628 |
| 1.21.1 | Vanilla, Fabric 0.20.1, NeoForge 21.1.268 | 21 | 26,684 / 37 | 425,566 | 26,505 | 2,130 |
| 1.20.1 | Vanilla, Quilt 0.30.2, Forge 47.4.28 | 17 | 24,135 / 37 | 390,700 | 23,956 | 2,016 |

Counts are per profile. Vanilla used isolated registry bootstrap. Each loader ran its own startup through the title screen with an empty mod folder. The compiler replaces state enumeration, creation and transition wiring. Minecraft owns property codecs, state accessors and collision-cache initialization. The probe compares registry order and IDs, property domains, transition identity, missing-property behavior and raw collision-box coordinates. It normalizes the per-process object identity embedded in fluid exception text.

At M2 only state construction emitted bytecode. The other four families resolved contracts. The M2 refusal cases used observed class differences as compiler inputs.

### M3 verification scope

The [delivery owner](../core/app/src/launch/delivery.rs) prepares immutable artifacts through the managed library. The launcher retains account, installation, Java and process admission. A build without a compiler keeps the original command regardless of the optimization preference.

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

- The [delivery owner](../core/app/src/launch/delivery/build.rs) verifies a pinned receipt with a revision witness for every input and the compiled artifact. Anything unknown or changed is compiled again. Admission and final selection still check the exact files. Local vanilla artifacts store class entries uncompressed. The signed installation stays intact.
- The loader guard of that time checked required members against pending and applied Mixins and access changes. A comparison of the live methods rejected changed bodies and same-owner helpers. Unknown selectors and opaque plugins caused refusal. Fabric 13 linked 15 capabilities and NeoForge 12 linked 21. Their expanded packs linked 10 and 9 respectively. A Fabric bootstrap redirect still prevents bootstrap and dependent wall changes.
- State geometry reused the order of support types in a private loop. `state_shapes` replaced it.
- [Speech](../runtime/compiler/Speech.java) is independent of pack selection. With narration enabled, the device check still precedes pack opening. Explicit availability queries initialize the real device. Automatic screen narration can avoid native setup while disabled.
- ZIP enumeration and multipart predicates now share the [initial preparation lifetime](../runtime/support/Preparation.java) with shader stages. [M8](#m8-semantic-pipeline) removed the model, font, pixel and winding data that also used it. Completion clears the active reference and joins the exchange worker. No VM archive, custom worker pool or direct native dispatch path is enabled.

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

**M4c missed the gameplay gate.** Gaps above 33.33 ms rose from 51 to 55 and gaps above 50 ms rose from one to three. On constrained 26.4.1, tick p99 rose from 13.18 to 15.27 ms and cumulative GC pauses from 332 to 382 ms. Both increased in every pair despite a smaller heap at entry. On the full host, median GC pauses were nearly equal but tick p99 rose from 15.77 to 18.96 ms. NeoForge 12 tick p95 increased in two pairs and fell in one. M4c did not qualify for automatic selection.

## M5 verification scope

**M5 qualification.** The [compiler](../runtime/compiler/Template.java) binds complete methods after checking signatures, invocation kind, destination access and ownership. Packing and uniform enumeration remained in gameplay qualification. M8 kept only [packing](../runtime/template/Storage.java). The game owns palette reads, mutations, growth, copying, collision queries, iteration and motion. The compact writer keeps one-based identity IDs in primitive arrays and retains the generic path for foreign storage.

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

**M5b missed the gameplay gate.** Fabric 13 and NeoForge 16 tick p99 rose in all three pairs. A separate comparison against M4c improved Fabric 13 tick p99 twice and worsened it once, leaving the cause unresolved. NeoForge 12 had an early 52.4 ms frame. The expanded packs showed regressions even though they retained their own storage. Automatic selection stayed off at M5b. The local reports at `.run-logs/m5-gameplay/report.md` and `.run-logs/m5b-gameplay/report.md` retain the individual observations, comparisons and limitations.

## M6 launcher qualification

On 2026-12-20 the local API handled installation and launch through the shared production coordinator. An isolated release build added the same observer to both arms after selection. The caller set the instance preference and used normal launch intents, including a version-bound Quick Play destination for traversal. This covers the launcher from the API request onward. Desktop rendering and account sign-in time are outside the measurement.

**Delivery passed on the test host.** A cold request used the installed game. The background owner waited for idle time, verified the inputs and published the artifact and receipt. Median warm lookup took 5–10 ms. The full pre-JVM interval remained above 100 ms. Stock selection excluded all staged game code, additional native properties and the preparation exchange. Replacing the composed 1.21.1 JAR caused original selection and refused publication over the conflicting bytes. With the file moved aside, the next cold run reproduced the artifact in 2.162 s and the following Play selected it. Runtime choice and fallback reason are recorded in the existing launch report.

**Correctness passed for the seven tested targets.** Vanilla 1.20.1, 1.21.1 and 26.4.1, Quilt 0.30.2 and Forge 47.4.28 on 1.20.1, and Fabric 0.20.1 and NeoForge 21.1.268 on 1.21.1 matched stock under full JVM verification. Checks covered registry transitions, wall and support geometry, occlusion, palette storage, saved sections, network and NBT, resource overrides, model output and forced reload rollback. All seven gameplay profiles reopened and saved in stock. Installed clients, metadata and per-trial mod JAR identities, bytes and timestamps were unchanged. The expanded packs yielded palette storage to an access widener or access transformer. Platform naming tests cover x86-64 and ARM64 on macOS, Windows and Linux. Live native dispatch was tested only on Apple Silicon.

**M6 missed the gameplay gate.** Three interleaved pairs per profile used Vanilla JVM mode on both arms. Constrained 26.4.1 entered two selected worlds at 885–887 MiB of heap capacity. Long frames rose from zero to five on that profile. None coincided with a logged GC pause within 2 ms.

### M6b Managed Play

The same Mac repeated the seven profiles with Managed JVM mode on both arms. The table compares `Optimize automatically` Off → On. Selected launches also logged capability decisions. Reload, Options and playable world times are median seconds from the API request. Tick p99 and peak RSS are medians. Gap counts are totals. Each endpoint used five interleaved pairs per profile, three for Fabric 17 and NeoForge 16. The 62-second non-flat survival traversals used a 60 FPS cap. The ×2 JVM saw two processors and a 1.5 GiB heap on the same host. Every route is included.

| Profile | Reload | Options | World | Tick p99 ms | Gaps >33.33 ms | Peak MiB |
|---|---|---|---|---|---|---|
| 1.21.1 | 3.730 → 2.702 | 5.817 → 2.966 | 6.242 → 4.581 | 17.74 → 16.14 | 10 → 15 | 1811 → 1605 |
| 26.4.1 | 4.697 → 3.275 | 6.905 → 3.792 | 8.368 → 5.749 | 15.65 → 14.32 | 2 → 3 | 1562 → 1406 |
| 26.4.1 ×2 | 5.268 → 3.701 | 7.471 → 4.256 | 8.953 → 6.390 | 13.41 → 14.12 | 0 → 0 | 1364 → 1253 |
| Fabric 13 | 5.234 → 4.667 | 7.334 → 4.939 | 7.673 → 6.662 | 18.75 → 17.00 | 10 → 10 | 1819 → 1719 |
| NeoForge 12 | 5.839 → 5.168 | 7.928 → 5.441 | 8.298 → 7.603 | 19.05 → 18.76 | 12 → 11 | 1829 → 1747 |
| Fabric 17 | 5.082 → 5.194 | 7.181 → 5.490 | 7.518 → 6.858 | 15.31 → 15.35 | 1 → 1 | 1503 → 1494 |
| NeoForge 16 | 6.300 → 6.238 | 8.374 → 6.527 | 8.750 → 8.718 | 16.93 → 17.58 | 1 → 3 | 1636 → 1593 |

**JVM policy explains the different metadata collections.** The 26.4.1 artifact matched M5b byte for byte. M5b explicitly set a 128 MiB initial metadata threshold. M6 omitted it. [Managed Play](../core/app/src/launch/jvm.rs) applies it only with sufficient [memory headroom](../core/app/src/launch/resources.rs). The constrained recordings confirmed it on both arms. The full-host recordings omitted it. All five constrained selected runs entered at 512 MiB with one metadata-triggered young collection before entry. Switching back to Vanilla mode reproduced 884 MiB and two long frames once in two controls.

Eight separate runs varied JVM mode and native dispatch. Both native paths recorded five pre-entry metadata collections in Vanilla mode and one in Managed. G1 logged a smaller resize in one control. The original 887 MiB resize reason remains unverified. A control also had a long frame at 512 MiB. No change to JVM overrides, native selection or process supervision was justified.

**M6b decision.** The seven equivalence, rollback and stock reopen checks passed again. Vanilla 1.21.1 reached reload in 2.563 s from JVM spawn and 2.702 s from the request. Fabric 17 reached reload 112 ms later from the request despite faster Options. Across the 31 traversal pairs, gaps above 33.33 ms rose from 36 to 43 and server ticks above 50 ms rose from two to six. Constrained tick p99 also rose. The small sample cannot establish the cause or certify parity. M4, M5 and RC qualification remained open at M6b.

**Packaging.** The macOS desktop and API release binaries each contained one exact copy of the pinned JDK 21 bundle. Rebuilding with `AXIAL_RUNTIME_COMPILER` unset omitted it from both. The candidate workflow checks the final executable on each platform. Native Linux, Windows and Intel Mac runs remain unverified.

### M6c Apple Silicon qualification

On 2026-12-20, Managed Play ran 29 alternating Off → On pairs per endpoint on one Mac. Each vanilla profile had three pairs and each pack had five. The ×2 JVM saw two processors and a 1.5 GiB heap on the same host. The menu observer opened Options after the first reload. The world observer traversed a non-flat survival save for 62 seconds at a 60 FPS cap. All trials count.

Times below are median seconds from the API request. Tick p99 and peak RSS are medians per run. Gaps are totals.

| Profile | Reload | Options | World | Tick p99 ms | Gaps >33.33 ms | Peak MiB |
|---|---|---|---|---|---|---|
| 1.21.1 | 3.696 → 2.696 | 5.771 → 2.968 | 6.206 → 4.625 | 17.55 → 15.09 | 8 → 6 | 1663 → 1582 |
| 26.4.1 | 4.754 → 3.284 | 6.978 → 3.815 | 8.349 → 5.774 | 15.21 → 14.80 | 1 → 1 | 1578 → 1391 |
| 26.4.1 ×2 | 5.303 → 3.691 | 7.401 → 4.268 | 9.000 → 6.531 | 14.06 → 13.03 | 0 → 0 | 1354 → 1265 |
| Fabric 13 | 5.136 → 4.643 | 7.242 → 4.920 | 7.622 → 6.708 | 17.45 → 17.94 | 15 → 14 | 1787 → 1749 |
| NeoForge 12 | 5.907 → 5.174 | 7.995 → 5.456 | 8.382 → 7.696 | 19.16 → 18.82 | 13 → 12 | 1914 → 1767 |
| Fabric 17 | 4.915 → 4.894 | 7.022 → 5.186 | 7.535 → 6.954 | 15.33 → 14.36 | 1 → 0 | 1566 → 1486 |
| NeoForge 16 | 6.042 → 6.056 | 8.122 → 6.327 | 8.706 → 8.705 | 16.30 → 16.72 | 2 → 3 | 1578 → 1586 |

**Initialization.** Measured from JVM spawn, reload finished 32.1% sooner on 26.4.1 and 31.3% sooner on ×2. Fabric 13 saved 510 ms and NeoForge 12 saved 755 ms. Including admission gives 493 and 733 ms. The expanded packs saved 37 and 4 ms from spawn. Most of their Options gain came after reload, including a shorter transition. Building a missing artifact took 1.78–3.05 s in the background after the original launch exited.

**Loader verification.** The guard of that time rechecked live bytes before sharing verified declarations. All four loaders made the same observed decisions as M6b. Two menu recordings per compiler estimated verifier allocations at 4.81 → 1.99 MiB on Fabric 17 and 2.09 → 3.38 MiB on NeoForge 16. The samples cannot establish a general allocation saving from this change.

**Gameplay.** All three optimized ×2 traversals entered at 512 MiB. Across all profiles, gaps above 33.33 ms fell from 40 to 36, with the first eight seconds rising from 9 to 16. Gaps above 50 ms fell from three to zero. Ticks above 50 ms fell from five to one. The remaining 98.83 ms tick occurred near entry on full-host 26.4.1. Its cause is unresolved. Separate recordings showed lower sampled palette allocation on all five profiles using the replacement.

Fabric 13 tick p99 rose 0.49 ms this round. Across ten M6b and M6c pairs its median was 17.73 → 17.19 ms. Including three M5b driver pairs gives 18.00 → 17.94 ms, with 40 → 32 long gaps. We judged this consistent with parity. NeoForge 16 merits continued attention. Total process CPU rose in all eight Managed pairs, and its median tick p99 rose from 16.61 to 17.24 ms. Both expanded packs yielded storage. Their qualification covers coexistence and startup, with no demonstrated gameplay gain.

**Reliability.** All 200 games and 22 API sessions exited cleanly. The seven M6 targets matched stock under full JVM verification and recovered from forced reload failures. Stock reopened and saved all seven gameplay profiles. Signed installs and mod files stayed unchanged. Altered output selected the original runtime. After the test removed the conflict, preparation reproduced the exact artifact. Both macOS release executables contained one pinned compiler and the default rebuild contained none. The local report at `.run-logs/m6c-rc-gate/report.md` retains the comparisons and limitations.

### Apple Silicon platform checks

These checks come from the time of the Intel runtimes. Every version now runs on [native Java](#native-java), and the platform selector described here is gone.

The launcher now matches JNA dispatch to the target JVM and permits normal JNA extraction. With the original Intel runtimes, 1.17.1 and 1.18.2 both returned `NarratorOSX`. This checks initialization only.

The platform selector could use managed ARM Java 17 for the verified vanilla 1.18.2 client. It required automatic optimization, managed defaults, the original Intel installation, an installed Mojang gamma runtime and the 17 matching ARM library inputs from 1.19.4. Play downloads no additional platform dependencies. The compiler and game share the same ordered library set. A cold miss launches the original game and schedules preparation after play. Final selection revalidates the alternative runtime and libraries together. Off keeps the original executable, classpath and native paths.

Three monitored warm Managed Play requests per configuration on one Apple Silicon Mac took 16.906 s with the corrected Intel path and 4.806 s with the ARM platform (median request to Options, M7 compiler). The runs were consecutive within each configuration. This 3.52× ratio excludes installation, compilation, account login and desktop transport.

The ARM and stock runs under full JVM verification matched on the digest of all 20,342 block-state IDs and descriptions. ARM opened and saved a test world. Stock reopened it, saved and exited. The same ARM package failed on 1.13.2, 1.14.4, 1.16.5 and 1.17.1. Three of these exposed the macOS window-icon error. The 1.14.4 crash reporter obscured the original error. Those releases keep their declared runtimes. Sustained frame pacing, server ticks, audible narration and low-end hardware remain unqualified.

#### M8.1 live checks

The first semantic compiler ran on the same Mac through the Managed Play API. Two prepared 1.18.2 ARM launches reached Options in 3.159 s and 2.801 s. A cold compiler miss used the original Intel installation and took 21.761 s. These are smoke checks. They exclude installation, desktop transport and online authentication. The ARM registry still matched all 20,342 stock state IDs and descriptions.

On 1.14.4, 1.16.5 and 1.17.1 the sound device opened on the preparation thread. On 1.18.2 the named device opened on the render thread. All four reported an active macOS narrator and played a silent OpenAL buffer. Audible output, device changes and narration during play remain unverified.

Stock and deferred data fixers produced identical output for 531 records from a 1.16.5 save converted to 1.18.2. Stock reopened the managed upgrade. The live saves agreed on player and world settings and the biomes of 2,025 chunks. Block states differed in 233 of 529 full chunks, compared with 207 between two stock upgrades. The exact conversion check passed. Live world parity and early gameplay remain open.

Two instrumented 1.21.1 launches per pack measured Fabric discovery at 20–21 ms and NeoForge discovery at 188–189 ms, including manifest and signer checks. NeoForge waited 3–4 ms for its parallel scan. On repeat, each pack reused 3,891 bundled model records. Keep mod discovery, dependency selection, signing and Mixin decisions with each loader.

### M7a mapped releases

The launcher checks the installed release, entry point, Java target, verified libraries and mapping inputs. A game below Java 17 can use an already installed, independently verified Java 17+ VM for offline compilation. The game keeps its own runtime. Missing hosts, unsupported loader layouts and disabled optimization leave the original launch available. The [compiler](../runtime/README.md) targets Java 8 for embedded helpers and Knot, and Java 17 for the ModLauncher module service.

On 2026-12-20–21, all 46 official releases from 1.14.4 through 26.4.1 produced identical manifests and JARs on repeat compilation. Each emitted 6–26 capabilities. All changed game classes retained their original classfile versions. The target JVMs verified the emitted classes with `-Xverify:all`. These checks used macOS library sets.

Bootstrap, state construction, first-load preparation, splash exit and title handling resolved throughout. Discovery distinguishes six state layouts, including the original factory without codecs, and follows the queued initial reload where the normal full reload runs later. Model recipes emitted on 28 releases, speech on 26 and palette storage on 31. Every capability still needs a matching contract. A loader can yield a contested capability at definition time.

#### Managed Play on Apple Silicon

**Correction from the December 21 audit.** The optimized 1.17.1 and 1.18.2 runs below used host-architecture JNA dispatch with translated Java. The narrator failed on 1.18.2. Exclude both rows from release qualification. The [platform checks](#apple-silicon-platform-checks) cover the corrected launches.

The table gives median seconds from the local API request to the Options screen after a successful click. Timings include presentation transitions. They measure the complete path and cannot isolate CPU savings. The original client reopened each optimized save. The first enabled launch used the original installation while the launcher prepared the next launch after exit.

| Profile | Pairs | Off | On | Block states compared |
|---|---:|---:|---:|---:|
| Vanilla 1.14.4 | 3 | 16.110 | 14.214 | 11,271 |
| Vanilla 1.16.5 | 3 | 22.063 | 18.799 | 17,112 |
| Vanilla 1.17.1 | 3 | 18.772 | 14.860 | 20,342 |
| Vanilla 1.18.2 | 3 | 19.969 | 15.603 | 20,342 |
| Vanilla 1.19.4 | 3 | 5.457 | 3.024 | 23,725 |
| Vanilla 1.20.4 | 3 | 5.807 | 2.873 | 26,644 |
| Vanilla 1.21.1 | 15 | 5.822 | 2.998 | 26,684 |
| Vanilla 1.21.4 | 3 | 5.883 | 3.003 | 27,866 |
| Vanilla 26.4.1 | 3 | 6.983 | 3.894 | 37,840 |
| Fabric 1.16.5 | 3 | 22.298 | 21.126 | 17,112 |
| Fabric 1.21.1, 13 mods | 3 | 7.215 | 4.872 | 26,684 |
| NeoForge 1.21.1, 12 mods | 3 | 7.895 | 5.433 | 26,684 |

The 1.21.1 median was 3.028 s in the first three pairs. We added twelve pairs and retained all observations. Eight of fifteen enabled runs finished below three seconds, ranging from 2.976 to 3.428 s. This supports a roughly three-second median. Individual launches can take longer.

The older Intel VMs ran under translation. Managed 1.17.1 used Java 16 as declared in the manifest. In three additional pairs the test driver ran the same classfiles on Java 17, measuring 17.993 → 14.036 s. All 20,342 state IDs matched Java 16 and the original client reopened the save. Removing the prepared client from this fixture triggered a stock launch, a successful rebuild after exit and optimized selection on the next launch.

A standalone cache round trip passed on Java 8, 16, 17, 21 and 25. The test sandbox rejected Java 8 dual-stack loopback in timed runs. A separate Java 8 verification run enabled IPv4 in the test driver. The launcher leaves the game's network settings alone.

All 15 managed profiles passed the final receipt and registry checks, including vanilla, Quilt and Forge 1.20.1. The seven M6 correctness targets passed forced reload recovery. Additional era probes compared block-state order and IDs and tested save reopening. All 30 installed version files retained their identities, modification times and digests.

The compiler passed 115 checks on each of JDK 17 and 21. The Rust workspace and frontend suites passed. Both macOS release executables contained exactly one copy of the pinned compiler. The default local builds omitted it. Windows and Linux packaging checks covered build-script behavior on macOS only.

**Gameplay remains a limited sample.** Three paired 62-second travel runs per vanilla profile gave median world entry of 6.222 → 4.481 s on 1.21.1 and 8.271 → 5.810 s on 26.4.1. Frame gaps above 33.33 ms totaled 8 → 4 and 1 → 2 respectively. One optimized 1.21.1 run had three ticks over 50 ms, versus none in its controls. Fabric and NeoForge had one paired traversal each. These checks cannot establish zero gameplay regressions across the expanded catalog.

### M7b historical releases

The [launcher](../core/app/src/launch/delivery/discover.rs) recognizes vanilla Main and LaunchWrapper installations. The compiler resolves each capability independently.

On 2026-12-21, all 105 official releases from 1.0 through 26.4.1 produced repeatable compiler output using macOS libraries. All 59 historical clients resolved archive lookup. State construction resolved from 1.8, speech from 1.12, and queued reload, multipart and splash handling from 1.14. Only the earliest texture clients needed the memory-backed ImageIO reader.

**Delivery passed for 79 releases.** The 33 newly eligible clients passed Java 8 verification. All 46 M7a clients produced byte-identical JARs to M7a. Across both groups, repeated composition produced identical manifests and JARs. The target JVMs verified every emitted class with `-Xverify:all`. Changed classes retained their original classfile versions.

**26 signed clients stayed on the original path.** On this host the compiler JDK returned no verified class signer for 1.0 through 1.7.5 and 1.7.7 through 1.7.9. Both 1.7.6 and 1.7.10 passed. For the refused releases we compared offline compiler output, checked bytecode with ASM and verified only Axial helpers on Java 8. No local executable was published for them. The per-release evidence is in `.run-logs/m7b-all-releases/report.md`.

#### Historical Managed Play on Apple Silicon

Median seconds from API Play to the Options screen with translated Java 8. The observer clicked Options at the title screen. All 18 paired launches were faster with the composed client. The game created a new world and saved it on each profile. The original client reopened and saved the same world.

| Vanilla | Pairs | Off | On | Block states | Transitions |
|---|---:|---:|---:|---:|---:|
| 1.7.10 | 3 | 2.470 | 2.022 | — | — |
| 1.8.9 | 6 | 4.433 | 3.894 | 1,394 | 15,068 |
| 1.12.2 | 3 | 6.606 | 5.145 | 1,681 | 16,879 |
| 1.13.2 | 3 | 10.725 | 8.580 | 8,599 | 133,773 |
| 1.14.3 | 3 | 14.635 | 11.556 | 11,271 | 178,538 |

Registry order, IDs, transition results and reverse identity matched stock. The narrator reported the same active status on 1.12.2, 1.13.2 and 1.14.3. We also exercised 1.0, 1.2.5, 1.5.2 and 1.6.4 with both preference settings. All four used the original installation for launch, save and reopen. These checks cover startup and basic world entry. They do not establish audio quality or sustained gameplay performance.

The initial 1.8.9 build regressed from 4.436 to 4.790 s. Reusing the exact powers for byte channels in mipmap blending reduced CPU work but still left a 129 ms median delay. When optional JNA dispatch was absent, the launcher kept publishing the same mandatory native files. Fallback now shares the existing publication lock and revalidates the ordinary directory before reuse. The table shows fresh pairs after both fixes.

The mipmap capability resolved on 12 deliverable clients from 1.7.6 through 1.8.9. The six distinct rewritten classes matched stock across 12 million packed pixel results on Java 8. This comparison isolated the blend functions from graphics initialization.

#### Modern launch checks

| Managed Play profile | Pairs | Off (s) | On (s) |
|---|---:|---:|---:|
| Vanilla 1.21.1 | 15 | 5.861 | 2.994 |
| Vanilla 26.4.1 | 3 | 6.939 | 3.914 |
| Fabric 1.21.1, 13 mods | 3 | 7.507 | 5.088 |
| NeoForge 1.21.1, 12 mods | 3 | 8.122 | 5.440 |

Nine of fifteen enabled 1.21.1 launches reached Options in under three seconds. All 48 installed version files retained their identities, modification times and digests. Both packs retained their mod files during launch. The seven vanilla artifacts matched the offline catalog digests. These modern spot checks cover startup only. The gameplay limits recorded in M6c and M7a still apply.

### M8 semantic pipeline

Every client now follows the same path from [inputs](../runtime/compiler/Inputs.java) through the [program model](../runtime/compiler/Program.java), [facts](../runtime/compiler/Facts.java) and [flow](../runtime/compiler/Flow.java) to a [pass](../runtime/compiler/Pass.java). No pass relies on a local slot or an adjacent instruction. The only game name used is the launcher's entry point, which every client keeps. The older role tables, named contracts and hand-written methods are gone.

Counts cover the 105 cataloged releases. Outside its range, a client has no matching code.

| Capability | Releases | Range |
|---|---:|---|
| `archive_index` | 105 | 1.0–26.4.1 |
| `texture_io`, including mipmap blending | 52 | 1.0–1.12.2 |
| `atlas_slots` | 91 | 1.5.1–26.4.1 |
| `asset_lookup` | 61 | 1.6.1–1.19.2 |
| `startup` | 89 | 1.6.1–26.4.1 |
| `state_construction` | 77 | 1.8–26.4.1 |
| `processor_name` | 67 | 1.8.8–26.3 |
| `speech` | 56 | 1.12–26.4.1 |
| `lazy_dfu` | 26 | 1.13–1.19.3 |
| `glyph_pages` | 25 | 1.13–1.19.2 |
| `audio_init` | 50 | 1.14–26.4.1 |
| `splash_exit`, `initial_title`, `first_reload`, `model_priority`, `reload_barrier` | 50 | 1.14–26.4.1 |
| `model_roots` | 50 | 1.14–26.4.1 |
| `state_geometry` | 47 | 1.14.3–26.4.1 |
| `wall_geometry` | 42 | 1.16–26.4.1 |
| `reload_frames` | 38 | 1.15–1.21.11 |
| `face_support` | 40 | 1.16.2–26.4.1 |
| `screen_narration` | 36 | 1.17–26.4.1 |
| `palette_storage` | 34 | 1.18–26.4.1 |
| `preparation_cache`, `pack_reads` | 28 | 1.19.3–26.4.1 |
| `glyph_warmup`, `glyph_digits` | 26 | 1.20–26.4.1 |
| `parent_chains` | 14 | 1.21.5–26.4.1 |
| `atlas_upload` | 8 | 1.21.11–26.4.1 |
| `cutout_coverage` | 8 | 1.21.11–26.4.1 |
| `shader_stages` | 2 | 26.4–26.4.1 |

`model_roots` holds all edits of the block models. Each one applies where a release has its code: conditions and parts of multipart models and model dependencies (1.14–1.21.4), materials (1.14–1.19.2), variants, states and their colours (1.14–1.21.4), and faces that idle threads bake ahead (1.15–1.21.1).

#### Added in the second stage

- **Startup overlap.** The entry point's classes are defined and linked on another thread. Initializers run there only where the compiler can prove that they touch nothing the main thread is using. Everything else keeps its original order. A full `Bootstrap` beside window creation failed that proof because it replaces the output streams and reads options that the window also needs. It stays sequential.
- **Edits that survive Mixins.** A call edit now depends on the call and its operands instead of the whole method. The [guard](../runtime/link/Members.java) repeats it in the final method and declines it when that code changed.
- **Data fixers on 1.13–1.13.2.** The held-back work starts when the game's own start returns, because these clients have no later title signal.

The previous guard could link `speech` on Fabric or Quilt while silently removing a MixinExtras `@WrapOperation` around the same call. ModernFix has one. The guard now runs after every other Mixin extension and declines that edit.

#### Offline checks

These checks passed on 2026-12-21 against compiler `805fc9b1` with macOS libraries. The offline verifier checked frames and class loading. The first live launch exposed a method descriptor that the JVM only resolves when the call executes.

- **Names cannot influence a match.** 24 passes read the 46 mapped releases without mappings and named 804 sites. Every site agreed with an answer key built from Mojang's names. The seven 26.x clients carry no mappings, so their names were scrambled first. The key has no entry for texture reads, mipmap blending or the 1.13 trigger, because no mapped release contains them.
- **Output verified on the game's own Java.** Repeat compilation was identical for all 105 releases. Java 8, 16, 17, 21 and 25 accepted all 2,498 emitted classes with `-Xverify:all`. The 26 clients without a verified signer stay on the original path, so their classes were checked in a disposable unsigned copy.
- **Game results match stock.** The registry proof matched on 1.20.1, 1.21.1 and 26.4.1, including shapes, walls and packed palettes. A state and transition comparison matched on 1.8, 1.8.9, 1.9.4, 1.10.2, 1.12.2, 1.13.2, 1.14.4, 1.16.5, 1.17.1 and 1.18.2. Cutout coverage matched on 6,000 random images for each of its eight releases. Parent chains matched on 20,000 random graphs for each of its 14 releases.
- **Movable edits.** They were replayed on 718 classes across all 105 releases. An unchanged class gave exactly the compiled code. Code injected elsewhere in the method survived, and a removed call always declined the edit.
- **Loaders.** Fabric 1.21.1, Quilt 1.20.1, Forge 1.20.1 and NeoForge 1.21.1 requests resolved the same 17 capabilities as the vanilla request and repeated their companions byte for byte. Fabric's real Mixin and MixinExtras also ran offline on 1.21.1. All 17 capabilities linked with no mods. Content mods left 16 linked. Adding ModernFix, Lithium and Sodium declined the state, shape, palette and speech edits that those mods also change.

The compiler suite passed 94 checks on each of JDK 17 and 21. The pinned bundle comes from JDK 21. One pass over 26.4.1 took about 2.2 s and 1.21.1 about 1.0 s.

#### Headless costs

These approximate figures came from a shared machine and exclude the window, so they are not launch times.

| Work | Before | After |
|---|---:|---:|
| 1.21.1 entry point through `Bootstrap` | 1,780 ms | 1,420 ms |
| 26.4.1 entry point through `Bootstrap` | 1,965 ms | 1,735 ms |
| 1.8.9 texture decoding, Java 8 | 150 ms | 75 ms |
| 1.12.2 texture decoding, Java 8 | 196 ms | 85 ms |

An old-world conversion before the warmup finishes costs about the same as stock. With 1.5 s of warmup, the first request on 1.16.5 fell from about 1.45 s to 0.63 s. Pausing the warmup during a request was no faster, so it has no pause.

#### Removed

- **Model recipes.** Reading a record back was slower than parsing on Java 8 (178 against 137 ms) and no faster on 1.14.4. Later clients saved 19–25 ms of CPU spread over the reload workers. This also ends the 1.14.4–1.18.2 case where a preparation cache was offered but never hit.
- **Font records, pixel masks, transparent-pixel fill, ZIP buffers, culled faces and face winding.** Each saved about 11 ms of CPU or less.
- **Uniform section enumeration.** Stock already answers `count` from one value, and 26.4.1 never calls `getAll`.
- **Separate reload start.** Lazy speech removed the wait that it bypassed.

At M8, only path listings persisted between launches. They saved about 14 ms of CPU on 1.21.1 and 26.4.1 without a demonstrated wall-clock gain.

#### M8.3 Managed Play

The first 1.21.1 launch failed when a model helper returned `Predicate` and the generated caller expected `Object`. The same rule affected shader calls returning `ByteBuffer`. Compiler `b7eef487` keeps Java return descriptors and checks public static helper signatures before publication. The [regression tests](../runtime/test/TestPasses.java) execute a compiled selector.

On 2026-12-21 one Apple Silicon Mac completed 59 warm pairs across ten vanilla releases and five modded profiles. The offline driver measured the Play API request to the first observed reload completion and to the Options screen after a menu click. Drivers through 1.13.2 observe only the menu endpoint. Each profile also saved a disposable world and reopened it with optimization off.

| Client | Pairs | Reload off → on, ms | Options off → on, ms |
|---|---:|---:|---:|
| 1.21.1 | 5 | 3,737 → 2,461 | 5,824 → 2,726 |
| 26.4.1 | 5 | 4,686 → 3,223 | 6,900 → 3,739 |
| 1.18.2, Intel → ARM | 5 | 17,616 → 2,375 | 20,011 → 2,662 |
| Fabric 13 | 5 | 5,139 → 4,644 | 7,238 → 4,920 |
| Fabric 17 | 5 | 5,002 → 4,883 | 7,092 → 5,160 |
| NeoForge 12 | 5 | 5,814 → 5,105 | 7,894 → 5,377 |
| NeoForge 16 | 5 | 6,108 → 6,164 | 8,196 → 6,456 |
| Forge 1.20.1 with five mods | 3 | 5,653 → 5,618 | 7,730 → 5,924 |
| 1.17.1 | 3 | 16,531 → 7,914 | 18,749 → 8,237 |
| 1.16.5 | 3 | 19,305 → 7,750 | 21,450 → 8,086 |
| 1.14.4 | 3 | 13,693 → 7,677 | 15,791 → 7,967 |
| 1.13.2 | 3 | — | 10,237 → 7,512 |
| 1.12.2 | 3 | — | 6,630 → 4,868 |
| 1.8.9 | 3 | — | 4,475 → 3,744 |
| 1.7.10 | 3 | — | 2,490 → 1,798 |

The table gives medians. Another 15 pairs overlapped monitored activity and were repeated in the same order. Counting every pair gives 2,762 ms for optimized 1.21.1 and 3,764 ms for optimized 26.4.1. The filter can also catch Metal compiler processes serving the game.

Fabric and NeoForge ran 1.21.1. Adding Sodium, Lithium, FerriteCore and ModernFix to each base pack let the guard exercise its conflict checks. Both larger packs linked screen narration and yielded the changed speech call. Without an Axial narrator, the [screen helper](../runtime/support/Speech.java) invokes the original operation. Forge also yielded the speech call. The guard declined contested model, state and palette changes on all three packs. NeoForge 16 completed reload 56 ms later at the median. Its earlier Options screen came from presentation.

**Isolated ARM diagnostic.** On macOS with Mojang ARM64 Java 17 and LWJGL 3.3.1, calling `glfwSetWindowIcon` with the error callback temporarily detached produced GLFW 65548 on 1.17.1, 1.16.5, 1.14.4 and 1.13.2. Cocoa rejects icons on regular windows. Skipping that call in the test driver allowed three warm launches per client to reach Options in median times of 2,628, 2,281, 2,069 and 2,752 ms respectively. The original Intel clients reopened all four saves. These results include a platform change. Earlier clients still use their original platform in production.

#### Added in the third stage (M8.4)

Compiler `3315fb83` adds the passes below. No game was launched for this stage. Its times are headless and approximate, and the estimates need live runs.

- **Generated lambda classes.** 26.4.1 loads about 18,000 classes before its registries are ready, and the JVM spins 8,700 of them for lambdas while the main thread waits. The compiler now writes those classes into the composed vanilla client. This is ordinary bytecode, not a JVM archive. Loaders define classes themselves, so modded profiles do not get it. The 26.4.1 client grows to 88 MiB, under the 96 MiB limit. A larger one would be composed without them.
- **Still sprites.** The Vulkan trace at `.run-logs/m8-compiler/vulkan-26.md` tied the long submission on 26.4.1 to 9,570 image copies in one atlas upload. Drawing still sprites in memory cuts the block atlas from 9,315 copies to 2,975, from 1,864 textures to 595 and from 6,615 draws to 270. The animated sprites account for the rest. No pipeline was created in that submission, so nothing suggests that a pipeline cache would help.
- **Startup overlap.** From 26.4 the client writes and discards a crash report before `Bootstrap`. It now follows the data fixers on the worker, under the same proof. `Bootstrap` itself still fails that proof because both sides write the same static fields. It stays sequential.
- **Audio by name.** Clients from 1.18 ask for a device by name. Preparation follows the game's own read of the default name. A player who configured another device pays for one extra open and close.
- **Game files on Java 8.** One index answers the resource requests that the platform would otherwise repeat for every archive. Images from a large folder decode ahead on up to three threads.
- **Window icon.** On macOS, `window_icon` skipped an unsupported Cocoa call that ends the game on LWJGL 3.3. A [small library](../runtime/libraries/README.md) now does this for every launch, so the pass is gone.
- **Fewer conflicts.** `Bootstrap` is no longer a dependency of `startup`, `wall_geometry` or `face_support`. A Mixin on it no longer declines them.

Two earlier defects were corrected. Since the helper signature check, `wall_geometry` had been refused as `UNVERIFIED` on the 14 releases from 1.21.5, including 26.4.1, so the live runs above did not include it. An edit that adds a branch also counted as movable. The guard could not repeat it, and only `atlas_upload` was affected.

Each “before” is the same optimized client without the new pass, not stock.

| Headless work | Before | After |
|---|---:|---:|
| 26.4.1 `Bootstrap` with generated lambda classes | 825–881 ms | 540–569 ms |
| 26.4.1 entry point before `Bootstrap`, crash report on the worker | 952–1,098 ms | 819–916 ms |
| 1.12.2 models and textures, Java 8 | 2,129 ms | 1,236 ms |
| 1.8.9 models and textures, Java 8 | 1,337 ms | 1,152 ms |

On this evidence 26.4.1 should reach Options in roughly 3.0–3.1 s, 1.12.2 in 4.0 s and 1.8.9 in 3.6 s. None of these estimates meets its target. The rest of the legacy time is spread across model parsing, baking, textures and `Bootstrap`. Reordering the class path, disabling verification and disabling the JVM's own archive made no difference there.

##### Offline checks

These checks passed on 2026-12-21 against the pinned compiler with macOS libraries.

- **Names cannot influence a match.** 27 passes named 916 sites on the 46 mapped releases without mappings. Every site agreed with the answer key. The seven 26.x clients were scrambled first.
- **Output verified on the game's own Java.** All 105 releases compiled to the same bytes twice. Java 8, 16, 17, 21 and 25 linked and verified 591,582 classes with `-Xverify:all`, of which 478,308 are generated. All 1.7 million references from changed and generated classes resolved, including method descriptors that the JVM only checks when a call runs. The 26 clients without a verified signer were checked in a disposable unsigned copy and stay on the original path.
- **Game results match stock.** The registry proof matched on 1.21.1, 1.21.11 and 26.4.1, including states, shapes, wall outlines, face flags and packed palettes. The probe now also reads the clients that gained the newer layout before Java 25.
- **Resources match stock.** 56,269 lookups on 1.8.9, 1.12.2 and 1.16.5 returned the same URLs and bytes as the Java 8 loader. Baked models and atlases were identical on 1.8.9. They were also identical on 1.12.2 once identity hashes were fixed. Without that, stock itself orders some quads differently between runs.
- **Atlases match stock.** A simulated graphics device drew the 26.4.1 block, item and painting atlases in five combinations of mip level and anisotropy. Every texture level was identical. One combination exceeded the 64-million-pixel limit and kept the original path. See M8.5 for live readbacks.
- **Movable edits.** They were replayed on 901 classes across all 105 releases without a failure.
- **Delivery.** The pinned bundle delivered all 79 signed releases, and the results met the launcher's own acceptance rules. The other 26 reported `UNSIGNED_CLASS`. Fabric 1.21.1, Quilt 1.20.1, Forge 1.20.1 and NeoForge 1.21.1 companions resolved the same 19 capabilities as vanilla 1.21.1 and repeated byte for byte.

The compiler suite passed 99 checks on each of JDK 17 and 21. The pinned bundle comes from JDK 21. One delivery takes about 8 s on 26.4.1 and 4 s on 1.21.1. The offline run with real Mixin and MixinExtras from the second stage was not repeated. The guard itself is unchanged.

#### M8.5 Managed Play

**Startup improved on this Mac. The gameplay gate remains open.** On 2026-12-21 the release API with a test driver exercised compiler `3315fb83` in an isolated offline profile. Times below are medians in milliseconds from the Play API request, with optimization off → on. Reload ends at the initial reload callback or the return from a synchronous reload. Options includes title presentation and handling the driver's click. A shorter fade affects only the second endpoint.

| Client or pack | Pairs | Play to reload | Play to Options |
|---|---:|---:|---:|
| 26.4.1 | 5 | 4680 → 2780 | 6903 → 3084 |
| 1.21.11 | 3 | 4049 → 2643 | 6117 → 2923 |
| 1.21.1 | 5 | 3696 → 2259 | 5780 → 2524 |
| 1.21.4 | 3 | 3677 → 2224 | 5757 → 2484 |
| 1.20.4 | 3 | 3715 → 2246 | 5785 → 2507 |
| 1.19.4 | 3 | 3418 → 2083 | 5486 → 2344 |
| 1.18.2 | 3 | 17876 → 2261 | 20197 → 2554 |
| 1.17.1 | 3 | 16042 → 2329 | 18330 → 2609 |
| 1.16.5 | 3 | 19136 → 1977 | 21316 → 2250 |
| 1.14.4 | 3 | 14095 → 1790 | 16210 → 2048 |
| 1.13.2 | 3 | 3811 → 858 | 9602 → 1903 |
| 1.12.2 | 3 | 2490 → 2166 | 6489 → 3935 |
| 1.8.9 | 3 | 2202 → 1879 | 4526 → 3494 |
| 1.7.10 | 3 | 1484 → 1162 | 2506 → 1733 |
| Fabric 13 | 5 | 5076 → 4377 | 7181 → 4646 |
| Fabric 17 | 3 | 4902 → 4867 | 7005 → 5145 |
| NeoForge 12 | 5 | 5757 → 5042 | 7830 → 5327 |
| NeoForge 16 | 5 | 6091 → 6005 | 8161 → 6281 |
| Forge 5 | 3 | 5565 → 5484 | 7648 → 5777 |

Each series used a first preparation and warmups before alternating order. Six pairs overlapped with other host work and were replaced in the same order. Options improved in 67 of 67 retained pairs and reload in 65. NeoForge 16 improved reload in four of five pairs across both orders. The first pair was 99 ms slower. Counts after loader names are mod counts. Forge ran 1.20.1, Fabric and NeoForge ran 1.21.1. All five optimized Fabric 13 samples linked `startup`, `wall_geometry` and `face_support`.

**26.4.1** reached Options below three seconds once in five optimized runs (2,992–3,188 ms). Median times from Play were 157 ms just before spawn, 2,097 ms at loop entry, 2,780 ms at reload completion, 3,037 ms at title and 3,084 ms at Options. In one separate instrumented pair, bootstrap took 1,288 → 562 ms, the largest Vulkan submission carried 11,639 → 3,290 buffer-to-image copies and took 121.48 → 33.25 ms. The longest semaphore wait was 323.41 → 68.90 ms. These measurements overlap other work. First preparation used stock and reached Options in 7,371 ms on 26.4.1 and 6,408 ms on 1.21.1.

**Compatibility.** All five 1.13.2–1.18.2 samples selected ARM64 Java and libraries through the production guard. Their gains include the switch from Intel emulation. Stock reopened saves on all five, both newer survival clients and all five packs. Checks preserved mod contents, identities and timestamps and all 50 installed version files. A modified disposable 1.21.1 artifact selected stock. Once the bad file was removed, preparation reproduced the original bytes. All 363 launches settled. Two observer runs were excluded and corrected, one with a verifier failure and one with an invalid overlay lookup.

**Resources.** On 1.21.11 and 26.4.1, live GPU readbacks matched by sprite for static blocks, items and paintings before and after the reload used by F3+T. Checks covered no mips, four mip levels, anisotropic filtering and a pack replacing stone. Differences were confined to animated sprites sampled at different times. On 1.8.9 and 1.12.2, texture, sound and language bytes matched, including a texture override. Silent OpenAL playback passed with default and missing configured devices on 1.18.2, 1.21.1 and 26.4.1.

**Survival.** Each 62-second traversal used a fresh copy of the same non-flat world at a 60 FPS cap. The constrained JVM saw two CPUs and a 1.5 GiB heap on the same host. Values are medians of the per-run measurements. Entry starts at Play and ends at the player probe. Early frames cover the first eight seconds. Frame and integrated-server tick p99 are in milliseconds.

| Profile | Pairs | Entry ms | Early frame p99 | Frame p99 | Tick p99 | Peak MiB |
|---|---:|---:|---:|---:|---:|---:|
| 1.21.1 | 3 | 6421 → 3994 | 27.50 → 26.53 | 19.32 → 18.82 | 17.34 → 16.04 | 1645 → 1810 |
| 26.4.1 | 3 | 8565 → 4796 | 22.68 → 24.02 | 22.75 → 22.56 | 15.92 → 16.63 | 1584 → 1408 |
| 26.4.1 constrained | 3 | 8992 → 5801 | 23.03 → 22.44 | 22.67 → 22.59 | 13.75 → 12.89 | 1399 → 1208 |
| Fabric 13 | 5 | 7719 → 6455 | 26.19 → 28.38 | 19.87 → 19.78 | 17.29 → 16.75 | 1794 → 1739 |
| NeoForge 12 | 5 | 8489 → 7629 | 26.39 → 28.76 | 20.12 → 20.63 | 20.17 → 19.11 | 1837 → 1803 |

The host monitor flagged 24 of 43 pairs, mainly during Spotlight activity. The 19 retained pairs had no frame gap over 50 ms. The higher early frame p99 on 26.4.1 and Fabric 13, higher tick p99 on 26.4.1 and higher peak memory on 1.21.1 also appeared in the original series before exclusions. NeoForge's early result changed direction. These small samples leave causation unresolved. Keep the release gate open. Local traces, exclusions, cold runs and build evidence are indexed in `.run-logs/m8-compiler/m85-final.md`.

#### M8.6 launcher changes

Managed vanilla launches use the same verified metadata collection threshold with optimization off and on. The host needs 2 GiB available and 2 GiB of capacity beyond reserved heaps. The launcher and client no longer exchange reload data over a socket. Sharing ends with the process.

#### Remaining gaps

- Physical low-end hardware, sustained multiplayer, audible output on a second real device and frame-synchronized animated sprite comparisons remain unverified.
- On 26.x each animated sprite still uploads its frames through its own texture.
- A resource pack that replaces the sprite animation shader no longer affects still sprites on 1.21.11–26.4.1. Sprites and their images from packs are unaffected.
- Generated lambda classes add one frame to a stack trace.
- The median exceeded 2.5 seconds on 1.21.1. Reduced presentation time counts only toward the menu endpoint.
- From 26.2, a signed-in player on a slow network may wait for account properties before the first reload. The removed reload start may have hidden that wait.

#### M8.6 startup and legacy states

Compiler `8ad2fe0f` adds the changes below. No game was launched for this stage. Every time below is headless and needs live runs.

- **Window bridge.** On macOS its native library loads beside the registries. The proof follows below.
- **Crash report.** From 26.4 the report that the client writes and discards has its own thread. It used to follow the data fixers. The proof now separates it from them as well as from the native libraries. An error of the native libraries still comes first, then one of the fixers, then one of the report.
- **Transition rows.** On 1.8–1.12.2 states that differ in one property share a row of neighbours in place of a table for each state. Every row is ready when the constructor returns. 1.13–1.16.5 keep the game's own tables. A loader accepts or declines each class on its own, and this edit needs two.
- **First reload.** Results stay within one launch. The socket that offered them to the next one is gone, together with its thread and format.

| Headless work, medians | Before | After |
|---|---:|---:|
| 26.4.1 entry point through `Bootstrap` and the first use of the bridge | 1,319 ms | 1,171 ms |
| Bridge on the entry thread, 1.20.1 / 1.21.1 / 26.4.1 | 175 / 178 / 165 ms | 25 / 31 / 31 ms |
| 1.8.9 `Bootstrap`, Java 8 | 1,272 ms | 723 ms |
| 1.12.2 `Bootstrap`, Java 8 | 1,504 ms | 1,146 ms |
| 1.8.9 live heap after `Bootstrap` | 27.6 MiB | 11.4 MiB |
| 1.12.2 live heap after `Bootstrap` | 21.4 MiB | 10.4 MiB |
| 1.8.9 one random transition | 80 ns | 68 ns |
| 1.12.2 one random transition | 83 ns | 78 ns |

“Before” is compiler `3315fb83`. Loading the bridge beside `Bootstrap` slows `Bootstrap` by about 20 ms, which the first row includes.

**What is left on 1.8.9 and 1.12.2.** Log4j setup takes about half of the remaining `Bootstrap`. Starting it at the entry point made 1.8.9 about 40 ms slower and saved at most 30 ms on 1.12.2, because the game needs its first logger almost at once. Models and textures take about 1.2 s on each. Roughly half of that is parsing models, a third is textures, and mipmaps are about 20%. No single general pass there reached 150 ms, so none was added.

##### Offline checks for M8.6

- All 105 releases compiled to the same bytes twice. Java 8, 16, 17, 21 and 25 linked and verified 591,572 classes with `-Xverify:all`. All 1,688,454 references resolved.
- 28 passes named 978 sites on the 46 mapped releases, with 26.x scrambled. All agreed with the answer key.
- On all 24 releases from 1.8 to 1.12.2, every state, transition, way back, refusal and error message matched stock on Java 8. That includes copies of the current value, null and values of another property.
- The registry proof matched on 1.20.1, 1.21.1, 1.21.11 and 26.4.1.
- Movable edits were replayed on 932 classes of all 105 releases and on 44 classes of the four loader requests without a failure.
- The pinned bundle delivered all 79 signed releases under the launcher's own rules. The other 26 reported `UNSIGNED_CLASS`. Companions for Fabric 1.21.1, Quilt 1.20.1, Forge 1.20.1 and NeoForge 1.21.1 kept their 19 capabilities and repeated byte for byte.
- The compiler suite passed 99 checks on each of JDK 17 and 21.

##### Window bridge on macOS

The 31 releases from 1.19 to 26.4.1 set the window icon or the window menu through `java-objc-bridge` 1.1. Its first use extracts and loads a native library on the entry thread. `Startup.bridge` moves only the initializer of `ca.weblite.objc.RuntimeUtils` to another thread, for these reasons:

- **It cannot deadlock or race.** Once JNA and `ca.weblite.objc.Runtime` have started on the entry thread, `Overlap.isolated` finds that this initializer starts no other initializer, reads only final fields, writes no field outside its own class and reaches no game class. Failure paths are included. It holds on all 31 releases.
- **It sends nothing to AppKit.** All 31 use one archive, SHA-256 `77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332`. Its native library has no static initializer, no Objective-C `+load` and no `JNI_OnLoad`. Its setup stores the JVM pointer and calls `NSSetUncaughtExceptionHandler`, nothing else. The pass accepts no other archive.
- **It ends as before.** AppKit replaces that handler when it creates the application, so the game's first use of the library runs the setup again on the entry thread. The JVM initializes the class once, and an early use waits for it. A failure appears at the first use with its original error.

A native check compared the original order with the moved one on GLFW 3.3.1, 3.3.3 and 3.4.1 (1.19, 1.20.1, 1.21.1, 1.21.11, 26.1) and SDL 3.4.3 (26.3, 26.4.1). It opened a hidden window and repeated the game's icon or menu messages. The icon, menu items, activation policy, exception handler, number of loaded copies and error output were identical. That also held when the window opened at once and when the library could not be extracted. The console was locked, so nobody saw these windows. Apple's Main Thread Checker was not available.

A client that uses the library only for fullscreen (1.17–1.18.2) keeps its order. Modded profiles kept it too until [M8.7](#m87-startup-under-loaders).

#### M8.6 Managed Play

**Faster entry, gameplay still on hold.** On 21 December 2026 a release API with a test driver exercised compiler `8ad2fe0f` in isolated offline instances on one Apple Silicon Mac. Play starts at the API request. These measurements exclude the frontend and downloads. Off uses the original game. On uses the compiler. Each arrow compares medians in milliseconds.

##### Warm menus

After preparation and priming, On reached Options sooner in all 84 pairs. The table excludes eight pairs with concurrent CPU activity. On 26.4.1 nine of ten launches reached Options in under three seconds. The median passed, but the nearest-rank p95 of **3,088 ms** missed the target. Reload measures the initial completion callback or synchronous return. Options includes presentation and handling the driver's click.

| Profile | Pairs | Play to reload | Play to Options |
|---|---:|---:|---:|
| 26.4.1 | 10 | 4607.5 → 2642 | 6828.5 → 2952.5 |
| 1.21.11 | 3 | 4314 → 2562 | 6394 → 2819 |
| 1.21.4 | 3 | 3664 → 2245 | 5727 → 2508 |
| 1.21.1 | 5 | 3693 → 2171 | 5789 → 2434 |
| 1.20.4 | 3 | 3794 → 2253 | 5877 → 2518 |
| 1.19.4 | 3 | 3426 → 2058 | 5507 → 2321 |
| 1.18.2 | 3 | 19243 → 2402 | 21547 → 2662 |
| 1.17.1 | 3 | 16253 → 2392 | 18487 → 2655 |
| 1.16.5 | 3 | 19446 → 2041 | 21617 → 2316 |
| 1.14.4 | 3 | 14106 → 1789 | 16195 → 2048 |
| 1.13.2 | 3 | 4254 → 860 | 10034 → 1885 |
| 1.12.2 | 5 | 2560 → 1844 | 6834 → 3684 |
| 1.8.9 | 5 | 2229 → 1337 | 4634 → 2949 |
| 1.7.10 | 3 | 1464 → 1177 | 2515 → 1715 |
| Fabric 13 | 5 | 5093 → 4364 | 7187 → 4635 |
| Fabric 17 | 3 | 4948 → 4951 | 7051 → 5224 |
| NeoForge 12 | 5 | 5857 → 5028 | 7933 → 5307 |
| NeoForge 16 | 5 | 6138 → 6049 | 8217 → 6326 |
| Forge 5 | 3 | 5497 → 5569 | 7570 → 5874 |

Fabric 17 and Forge 5 reached Options earlier despite slower reloads. Click to Options rose by 1–2 ms on 1.21.1 and both Fabric profiles. The legacy driver lacks an equivalent click timestamp. Against historical M8.5 runs, optimized reload fell by 542 ms on 1.8.9 and 322 ms on 1.12.2. These separate series cannot isolate the effect of transition rows or removal of the socket.

The five profiles from 1.13.2 through 1.18.2 include the move from Intel emulation to ARM64. Stock Intel Java reopened all five saves. On 1.17.1 the first stock launch exited normally but optional preparation failed once for an unknown reason. It succeeded on the next launch. An earlier 26.4.1 stock launch lacked a usage sample and was excluded. All five packs passed stock reopen. Installed version files and mod identities matched before and after the checks.

A separate 26.4.1 trace placed 264 ms of crash report preparation inside the 409 ms startup load and 108 ms of Objective-C initialization inside the 486 ms registry bootstrap, on separate workers. On 1.21.1 and 26.4.1 AppKit reported matching Dock icon bytes and Window menu actions, successful hide and restore, and clean exit. The console was locked. Visual review remains open.

##### Survival

On reached the active player probe sooner in all **63 ordinary pairs**. Each run used a clone of a non-flat world, 62 seconds of traversal at a 60 FPS cap, pause, resume, save and quit. Stock reopened an optimized save on every profile. Travel distances varied. The constrained profile exposes two CPUs and a 1.5 GiB heap on the same Mac.

The table includes **all attempts**. Clean counts exclude a pair if another process met the CPU interference rule. Frame and tick columns count gaps over 33.33 ms across runs. Repeated Spotlight activity limited the clean sample. After 1.21.1, the target changed from eight clean pairs to six with a maximum of twelve attempts. These samples cannot close the 20-pair release gate.

| Profile | Clean / all | Play to player | Peak RSS MiB | Frames | Server ticks |
|---|---:|---:|---:|---:|---:|
| 1.21.1 | 8 / 15 | 6211 → 3798 | 1675 → 1645 | 46 → 29 | 11 → 17 |
| 26.4.1 | 3 / 12 | 8355.5 → 4386.5 | 1521 → 1461 | 21 → 19 | 23 → 30 |
| 26.4.1 constrained | 5 / 12 | 8886 → 5771.5 | 1366 → 1197 | 1 → 3 | 1 → 2 |
| Fabric 13 | 6 / 12 | 7714 → 6497 | 1788 → 1724 | 17 → 36 | 21 → 10 |
| NeoForge 12 | 1 / 12 | 8447 → 7763.5 | 1852 → 1762 | 17 → 34 | 30 → 26 |

- **Memory.** Both arms used a 64 MiB metadata threshold on vanilla Java 21 and 128 MiB on Java 25. Loaders kept their defaults. In the eight clean 1.21.1 pairs, median peak RSS fell from 1669 to 1662 MiB and peak observed G1 capacity from 841 to 835 MiB. Neither triggered the Java 21 sensitivity test. The one-sided 95% upper bound still allows a 32 MiB RSS increase.
- **Gameplay.** The clean 1.21.1 and 26.4.1 pairs also had more long server ticks. Constrained 26.4.1 had an 83 ms optimized frame gap where stock had none over 50 ms. Fabric had more long frames in every clean pair, five in total Off and 21 On. NeoForge had three server ticks over 50 ms On and zero Off across all attempts.
- **Diagnostics.** Of 55 separate triples, 42 matched JVM age at entry within 150 ms. Four on 1.21.1 and two on Fabric also passed the CPU check. Neither 26.4.1 profile had a clean match. NeoForge entered 294–652 ms early in all eight held runs. Across the six matched full-host 26.4.1 triples, early frame p99 remained higher after the hold when aligned to server ticks 30–189. These controls cannot establish the cause or override the ordinary results.

#### M8.7 startup under loaders

Compiler `8f0381b0` lets a loader use the startup overlaps that were limited to vanilla. The headless times below end at the client constructor, before a window opens. [Managed Play](#m87-managed-play) measures the full client.

- **Proofs.** An overlap records every class whose code it read. The companion carries those names with one digest per proof. The guard refuses the proof when a Mixin, access widener, access transformer or refused group reaches one of them. A background thread then compares the bytes that the loader serves. Without a match the original order runs.
- **Window bridge.** It now starts early on all four loaders when its proof holds. Forge and NeoForge run the registries on another thread, so the bridge starts on the entry thread before that handoff.
- **Crash report.** On 1.21–1.21.11 it is built beside the data fixers, on vanilla and on Fabric.
- **Native access.** From 26.4 JNA starts with the entry point. The native libraries load after it has ended.
- **Launcher.** It looks for an installed Java runtime during the installation check. The result counts only if the verified version needs that component and major version. The search never downloads or repairs anything, and it is skipped for a custom Java path or when fewer than three workers are free. New stages name the remaining work before the process starts: `admission`, `capture`, `java_early`, `game_libraries`, `delivery`, `session`, `acceptance` and `spawn`.
- **LWJGL hash.** Managed vanilla launches set `org.lwjgl.util.NoHashChecks` when the launcher staged the natives from archives that matched their published digests. LWJGL 3.3.6 and later read it as `Configuration.DISABLE_HASH_CHECKS`. Older versions ignore it. Loaders, fallback launches and launches without the compiler never get it.

**JNA cannot run beside LWJGL.** `Overlap` rejects that pair. A failed LWJGL load builds a crash report that reaches JNA, whose `Native` and `NativeLibrary` initializers wait for each other. The order of errors would also change. Starting JNA before LWJGL avoids both.

**Where the crash report gains nothing.** 1.20.x prepares no fixers before the report, so Forge and Quilt 1.20.1 have nothing to overlap. On NeoForge 1.21.1 a failure of the fixers builds a crash report, so the proof fails. A Mixin in the measured 13-mod Fabric pack changes a fixer class, so that pack keeps the original order.

| Headless medians | Rounds | M8.6 | M8.7 |
|---|---:|---:|---:|
| Fabric 1.21.1, wait for the bridge | 3 | 130 ms | 0 ms |
| NeoForge 1.21.1, wait for the bridge | 6 | 146 ms | 0 ms |
| Forge 1.20.1, wait for the bridge | 6 | 135 ms | 0 ms |
| Vanilla 1.21.1, entry point to client | 14 | 1,236 ms | 1,163 ms |
| 26.4.1, entry point through the native libraries, first launch | 12 | 814 ms | 786 ms |
| 26.4.1, entry point through the native libraries, repeat launch | 12 | 712 ms | 718 ms |

The 26.4.1 rows use the launcher's native arguments. A first launch gets a new native folder, as after a launcher restart. M8.7 was faster in 10 of those 12 rounds, with a paired median of 46 ms. A repeat launch showed no change, and neither did the whole entry point in either case. Skipping the LWJGL hash gave no measurable gain on top. Alone, the native load took about 20 ms less with it. Other programs were using the CPU during these runs.

The loader rows use no mods. Entry point to client also fell in the longer loader runs, by 66 ms on NeoForge and 34 ms on Forge. Single runs there varied by up to 280 ms, so neither change is established.

##### Offline checks for M8.7

- All 105 releases compiled to the same bytes twice. Java 8, 16, 17, 21 and 25 linked and verified 591,572 classes with `-Xverify:all`. All 1,688,454 references resolved.
- 30 passes named 994 sites on the 46 mapped releases, with 26.x scrambled. All agreed with the answer key.
- Movable edits were replayed on 934 classes of all 105 releases and on 44 classes of the four loader requests without a failure. The replay first refused `Main` on Forge and NeoForge. A repeated instruction now adds no requirement, because it already runs in the live method.
- Companions for Fabric 1.21.1, Quilt 1.20.1, Forge 1.20.1 and NeoForge 1.21.1 repeated byte for byte.
- The compiler suite passed 99 checks on each of JDK 17 and 21.
- Real loaders ran 12 test mods. A Mixin in the bridge or in the class that uses it kept the original bridge order. A Mixin in a fixer class, a report class or `Main`, or an access widener on a class of that proof, kept the original report order. A redirect and a MixinExtras wrap of the registry call left `Main` to the loader. A fixer class that throws gave the same trace with and without the companion.

#### M8.7 managed Play

The Mac ran compiler `8f0381b0` through the offline launcher API. Off and On shared the launcher, including early Java search. The driver timed Play through the first resource reload and through an unobscured Options screen after a title click. The latter includes fades. These comparisons measure the entire optimized path against stock. They cannot isolate gains over M8.6. Arrows mean Off → On and times are milliseconds.

| Warm profile | Clean pairs / attempts | Reload median | Options median | Options p95 and max |
|---|---:|---:|---:|---:|
| 26.4.1 | 10 / 11 | 4626 → 2629.5 | 6826.5 → 2931.5 | 6975 → 3361 |
| 1.21.1 | 5 / 5 | 3768 → 2191 | 5861 → 2452 | 5886 → 2527 |
| Fabric 13 | 6 / 8 | 5265.5 → 4348.5 | 7366.5 → 4618.5 | 7453 → 4703 |
| NeoForge 12 | 6 / 7 | 5832 → 4960.5 | 7907.5 → 5234.5 | 7994 → 5565 |
| Forge 5 | 6 / 7 | 5573.5 → 5456 | 7653 → 5744.5 | 7957 → 5887 |

Nearest-rank p95 equals the maximum at these sample sizes. Nine of ten clean optimized 26.4.1 runs finished below three seconds. The replacement pair after an API restart included a 577 ms pre-spawn interval, with 335 ms checking the installation and 136 ms preparing natives. Median Play to spawn was 144.5 → 161.5 ms. The early Java search took 33.5 → 34.5 ms alongside the installation check. Later Java discovery reported 0 ms in both arms. The first request on every profile used stock while preparation was pending.

In separate Java Flight Recorder runs, the window bridge initialized on the main thread Off and on a worker On. The workers ran for 97, 94 and 114 ms on Fabric, NeoForge and Forge respectively. Worker time alone cannot establish wall time saved. An external phase probe failed before startup on stock Fabric. AppKit icon and Window menu captures matched on Fabric, NeoForge and 26.4.1, including hide and restore. Vanilla 1.21.1 overlapped the crash report and data fixers for about 180 ms. On 26.4.1 JNA finished before LWJGL began, OpenAL played on the default device and the narrator reported available. Only optimized vanilla received `NoHashChecks`. The 50 installation files and mod inventories held. Stock Forge reopened the optimized save.

The [pre-spawn test](../core/app/src/launch/prepare.rs) accepted the verified native tree and refused a one-byte change of the same length before the launcher selected a runtime. Both bundled macOS executables contained exactly one copy of the pinned compiler. Both ordinary local builds omitted it.

##### Survival with a common clock

Each profile ran ten pairs of 62-second traversals on cloned non-flat terrain at a 60 FPS cap. The two-processor setting changes JVM ergonomics on this Mac. The host still has spare cores. Stock reopened the first optimized save from each profile. The clean set excludes pairs that overlapped another JVM, builds, filesystem searches or high CPU activity elsewhere. **No profile reached three clean pairs per order within the cap.** Keep the all-attempt results alongside the clean ones.

The first server observation varied from tick 9 to 25. All 100 runs recovered tick 1 from the ring, separating the 29 join ticks from ticks 30–1229. Frame zero differed from the active-world marker by a median 66.5 ms. The corrected GC alignment uses the actual first frame. A separate raw uptime sample agreed within 1.37 ms in 98 runs. The first pair had only a later comparison within 4.7 ms. One 48 ms host sampling gap overlapped a 54.63 ms constrained optimized frame. The frame still counts.

| Clean profile | Off first / On first | Play to active player | Sustained tick p99 | Early frame p99 | Peak RSS (MiB) | Frames over 33.33 ms |
|---|---:|---:|---:|---:|---:|---:|
| 1.21.1 | 2 / 2 | 6267 → 3826.5 | 15.66 → 11.49 | 25.45 → 27.07 | 1616 → 1647 | 11 → 4 |
| 26.4.1 | 1 / 2 | 8197 → 4385 | 11.57 → 12.11 | 24.88 → 25.87 | 1516 → 1416 | 3 → 0 |
| 26.4.1 ×2 | 3 / 2 | 8863 → 5668 | 11.73 → 11.89 | 23.49 → 22.52 | 1358 → 1223 | 0 → 1 |
| Fabric 13 | 3 / 1 | 7675 → 6306.5 | 16.82 → 13.66 | 28.36 → 26.06 | 1800 → 1721 | 7 → 10 |
| NeoForge 12 | 2 / 2 | 8347.5 → 7460.5 | 19.34 → 17.74 | 27.86 → 27.44 | 1832 → 1992 | 10 → 11 |

Counts are totals. Other values are medians of per-run measurements. Early covers the first eight seconds. Across all 50 attempts, sustained ticks over 33.33 ms fell from 18 to 15 and those over 50 ms fell from two to zero. Join ticks over 50 ms fell from 39 to 30. Neither arm had a frame over 50 ms in the clean pairs. Each had two across all attempts.

##### Open points for M8.7

- **Frames.** Early frame p99 rose in eight of ten 26.4.1 attempts, a median paired increase of 1.41 ms. Frames over 33.33 ms rose 9 → 14 on that profile and 0 → 4 when constrained. Fabric had 21 → 22. Fabric's mean chunk-crossing peak rose by a paired median of 0.71 ms clean and fell 0.39 ms across all attempts.
- **Memory.** The clean peak RSS increases on 1.21.1 and NeoForge reversed across all attempts. The two largest clean NeoForge increases coincided with G1 capacity growing by 516 and 356 MiB. The cause remains open.
- **Coverage.** Repeat on a quiet host, real low-end hardware and the remaining platforms. The wider pack matrix, Quilt, signed delivery across 79 releases and resource readback were not repeated with this pin. LWJGL still unpacks natives into temporary storage.

### M9 linking ahead of Play

A loader reads, remaps and transforms every class of the game at each Play, and it makes the same classes each time. Axial now lets the installed loader do this once, in the background after an install or a change of mods. Play then reads the finished classes. The first Play is as fast as any later one, and no game runs before it.

1. **Link.** The [launcher](../core/app/src/launch/linking.rs) runs the original command in a private copy of the game folder with one [changed loader archive](../runtime/compiler/Loaders.java). The loader finds its mods, starts Mixin and stops where it would enter the game. [Link](../runtime/load/Link.java) gives every class in every archive to the loader's own transformers and records the bytes that they return. It defines no game class, opens no window and names no account.
2. **Table.** [Linked](../runtime/compiler/Linked.java) turns that record into one mapped file and adds the lambda classes. [Table](../runtime/load/Table.java) serves it in the same changed loader. A class without an entry takes the loader's own path. The table also keeps what a loader otherwise [learns](../runtime/load/Learned.java) from the same files at each start: the packages of each archive and the annotations of each mod on Forge and NeoForge, what their core mod scripts and access files change, and the settings, names and patches that Fabric and Quilt read. An archive only [opens](../runtime/load/Unions.java) once something in it is needed. From Forge and NeoForge 1.17 on, the table also keeps Java's own answer to [which module reads which](../runtime/load/Modules.java). Every mod is a module that reads all others, and Java follows that for each pair of them. Building the layer from that answer writes final fields of Java, which Java 26 begins to refuse. There Java works the graph out itself, and only the gain is gone.
3. **Class image.** For Java 17 and later, the game's own VM writes a static class archive for the finished classes, the libraries and the platform. The list comes from class files alone. It leaves out what this Java can't load, together with everything that builds on it, because the VM ends at the first class that names such a one: a class for a newer Java, one whose parent is missing, or one that implements what is a class in this version of a library. Vanilla gets such an image as well. It is mapped at one fixed address, which took 261 MB off the memory of Fabric 26.4.1, because the VM otherwise copies the image to a random address. The VM also ignores an image that was made for another object layout, so ZGC and 32 GB of memory or more get their own, and one whose archives carry another time, so a replaced archive leads to a new image. Java 17 on Windows [refuses](https://github.com/openjdk/jdk17u/blob/master/src/hotspot/share/cds/classListParser.cpp) every list that names a class of another loader. A [second run](../runtime/load/Image.java) loads them there, without running any, and writes them on top of the first image. That one only holds what Java's own loader has, because the VM otherwise refuses to add to it as soon as the [entry point](../runtime/start/axial/start/Main.java) is among the classes of Java itself. Up to Java 21 the VM looks for a module, and for the archive of a class on the class path, under an address instead of a path. In that address Java 17 [leaves](https://github.com/openjdk/jdk17u/blob/master/src/hotspot/share/classfile/classLoader.cpp) a space as `%20`, as in the usual folder on macOS. There the image leaves the modules out, which costs little, because the classes of the game, the loader and the mods come from elsewhere. For the class path, [Origins](../runtime/compiler/Origins.java) gives the same archives plain addresses during that one run, so vanilla keeps its classes.
4. **Play.** [Admission](../core/app/src/launch/linking.rs) checks the instance, mods, installation, compiler, arguments and settings, and the revisions of all files. Any difference starts the original command. Right before the game starts, the process owner checks the code files and compares the mods once more. Sounds and textures are most of the files, and they are checked once per Play.
5. **Loading.** The game runs most of its loading code once. Java's thorough compiler took half of the processor time of a slow computer there and was rarely done in time to help. [The entry point that Axial puts first](../runtime/start/axial/start/Main.java) keeps it back until no new classes arrive or a world starts. With 13 mods this halves the processor time and starts the game 12 % sooner. A game with more than 40,000 classes gets it back early, because it loads for so long that thorough code pays off meanwhile: a pack with 268 mods took 26 s without it and 21 s with it. Java 8 starts without the entry point, which made none of its games faster. The entry point is one of Java's own classes, so the class path stays the one of the game. As Java starts, the launcher also reads the prepared files ahead, because a cold start otherwise waits for each part of them.
6. **Beside the first thread.** The table also knows the [order](../runtime/compiler/ClassOrder.java) in which the game reaches its classes, so [two threads](../runtime/load/Ahead.java) load them ahead without running any. Mods run code where a class takes the loader's own path, so these threads never go there: a class that needs such a one waits for the game to ask. Forge up to 1.12.2 goes without them: its mods add Mixin configs and transformers after the game began, and its loader takes one class at a time. Without a loader, the first reload gives the models and the images that they need [priority](../runtime/support/Order.java) and finishes texts, sounds, fonts and shaders before all others are ready, which saves 0.6 s of 5.8 s on slow cores. With a loader it keeps the order of the game, because mods rely on it: Tinkers' Construct reads the pictures of its modifiers at the start, long before the first model gets its faces. Idle threads [bake the faces](../runtime/support/Quads.java) of the game's own models ahead of the thread that owns them. None of these threads [ends](../runtime/load/Threads.java) in the first ten minutes, nor the one that keeps the compiler back. LWJGL 3 before 3.4 brings the game down on Windows when any thread ends while its library loads. In the first reload the mods of Forge and NeoForge [set themselves up](../runtime/support/Setup.java) one after another, because two of them writing to the same plain table of the game could end a start. Forge also [creates](../runtime/compiler/Library.java) them one after another for the same reason, which costs 0.15 s of 8.9 s with 12 mods on slow cores and 0.9 s of 40 s with 39. NeoForge already lets a mod wait there for those that it depends on. The game reads the files of its models meanwhile, but makes the models only once all mods are set up, because some models ask their mod for what it sets up there.

Every loader gets compiled game code. The compiler [changes the classes](../runtime/README.md#changes-after-the-mods) that the loader made, after all mods, and writes the result into the table. A change of mods links again. If a game fails with its linked classes, it starts the plain way until its mods change.

#### When a linked class is not used

- **Settings.** A mod can choose its changes from any file. A [watched copy of three platform classes](../runtime/watch) reports every path that the link looked at. At Play each of those paths must still be in the state that it had before or after the link. The report tells whether a file was read or only looked for, so a changed game option does not matter to a mod that only asks whether `options.txt` exists. Caches, logs and locks do not count. A first game can leave files that the link did not have. The launcher then links again after that game ends.
- **Translated mods.** Sinytra Connector translates Fabric mods for Forge and gives some classes random names, so each translation is a different one. The copy therefore gets the ones that the instance has. If the link had to translate another mod, its result is thrown away: the next start does that work itself, and the link after it finds it. A record names every translated file, and one that changed or is gone means an ordinary start and a new link.
- **Mixin.** Mixin chooses most configs in its last phase, and mods with a connector load a few classes before it. Those take the loader's own path. At the first class after them, [Decisions](../runtime/load/Decisions.java) asks the config plugins of the mods again. The same answers let the table serve without the rest of Mixin's preparation. Other answers start Mixin in full and compare what it chose. If that differs, no linked class is served.
- **Mods that keep notes.** The config plugin of a mod can store something about each class that Mixin changes, and so can a transformer. Such code never meets a linked class, so what it stores would be missing. [Hooks](../runtime/compiler/Hooks.java) reads this code when the table is made. If a plugin does more than change the class that it got, its classes take the loader's own path. If a transformer does, the whole game starts the plain way. Code that cannot be judged counts as more. The link prints a line for each.
- **Late configs.** MixinBooter and UniMixins let mods add Mixin configs after the game started. [Configs](../runtime/load/Configs.java) sends their targets down the loader's own path.
- **Generated classes.** Mixin and MixinExtras number their classes anew at each start. The table keeps its own copies under other names. A class with an added reference that nobody can resolve keeps the loader's path.
- **Signed classes** get no generated neighbours, because those would have no signers. ModLauncher before it used modules checks the bytes of the archive. Later ones check the bytes that they define, so a class that a transformer or a remapper changed counts as unsigned there. The table also keeps the manifests and who signed which linked class. [Signatures](../runtime/load/Signatures.java) reads an archive again only when somebody asks for more.
- **Failures.** A launch that fails to link twice is left alone until its inputs change. If only its image fails, it keeps the table. A linked game that never starts, crashes within five minutes or crashes on a missing class is not linked again. Forge or NeoForge giving up on its window does not count, because then the graphics driver came too late or not at all. If a prepared game crashes before its title, the same Play starts it once more with the original command. That needs a crash report, an error in the output or an end that the system forces on a broken program, so a game that somebody ends stays ended. Forge and NeoForge show a page about failed mods instead of crashing. Axial ends a prepared game there itself, once the loader has written its report. The page of an ordinary start stays open.
- **Little memory.** If [less than 2,000 MB](../core/app/src/launch/resources.rs) of the computer's memory is left beside the heaps and the prepared files, and the disk is slow, the game starts the ordinary way. It needs nearly that much beside its heap, and otherwise the disk brings parts of the game back while somebody plays. On Linux with 4 GB, Java 17 and later also get [options](../core/app/src/launch/jvm.rs) that let the heap grow only when it is full and that give the system back what nobody uses. Without them a game that came up fast stood still for minutes after it entered a world.
- **Slow disk.** A start asks for thousands of small parts of its files, and a disk with moving parts finds about a hundred of them a second. If the disk is slow, the launcher [reads ahead](../core/app/src/launch/disk.rs) the archives of the game as well, prepared or not, and on Linux also Java's largest library and the mods. On Windows nobody could replace a mod while it is read, but the OpenGL driver is read, because a game is the first to load it there and Forge gives up on a window that takes longer than ten seconds. On macOS reading ahead does nothing yet.

#### Test starts

The [search for a broken mod](../core/app/src/faults/search.rs) starts private copies of the game with some of its mods, each of them once. Linking such a set first would take longer than the start.

- **Classes of another set.** A [test start](../core/app/src/launch/bench.rs) reads the table that shares the most mods with it. `axial.others` names a file with every class that a differing mod brings or changes. The loader makes those itself. When Mixin has chosen, [Decisions](../runtime/load/Decisions.java) compares its choices target by target instead of as a whole, and every target with another choice joins them. If the table knew mods that are not there, a class without an archive takes the loader's own path as well, which ends as if the table had never had it. Java works out the modules of such a set itself.
- **Small starts first.** The time of a start grows with its mods. In a large pack the mod that the crash points at starts first with only what it needs. If it fails there in the same way, that is the answer. The start without it follows and still has to prove it.
- **Trust.** A new failure that only a start with linked classes shows does not count until one without them shows it too. If the failure names a mod, a small start is enough. If it was theirs, the search goes on without them.
- **Companion.** An [agent](../runtime/libraries/Trial.java) hides the window, reports a call that ends the game with its stack, and writes one empty line for every picture that the game draws. For this, the class image leaves out the two classes that open windows (`GLFW` and `SDLVideo`), which costs 1–2 ms in a normal Play.
- **Short lives.** Starts with fewer than 100 mods run with the first compiler only (`-XX:TieredStopAtLevel=1`), which made them 6–20 % faster. A large pack needs the second one: Java orders its modules in a loop that took 8 s without it and 2 s with it (268 mods).

#### Repairs on the way

- The launcher could install only 36 of the 87 official Forge and NeoForge installers that were checked. It now installs 86. Forge 1.14.3 is still refused.
- Forge 1.3.2–1.4.4, 1.5 and 1.5.1 could not install, because only one of Forge's three [library lists](../core/minecraft/src/loaders/game_libraries.rs) was known and because 1.5 and 1.5.1 have no installer. Forge 1.5.2 and 1.6.1–1.6.4 failed on libraries that they repeat without a source.
- Forge 1.20.3 never found its libraries outside Mojang's folder layout.
- Current updates of Java 8 broke Forge 1.6.4 (signature of the game archive), 1.7.2 (order of its tweakers) and 1.16.1–1.16.4 (a changed constructor). All three are repaired for every launch, with or without optimization. The last one gets ModLauncher 8.1.3, in which Forge fixed this itself. For 1.7 Axial adds a [small tweaker](../runtime/libraries/Tweaks.java).
- Forge 1.6.2–1.7.10 loads its sounds a second time after the mods. The faster the start, the more often the first sound system was still opening then, and the game stayed silent. The second one now [shares its device](../runtime/compiler/Sound.java).
- The first Play of 1.0–1.5.2 copies 749 sounds into the instance. They now share one flush of the disk instead of two each, so the game process starts after 1.2–2.2 s instead of 8.8 s.

#### Native Java

No version needs an Intel Java on Apple Silicon any more, and nothing asks for Rosetta.

- **Java 8** comes from [Azul Zulu](../core/minecraft/src/runtime/zulu.rs) on every system, as one pinned release with a digest for each of the six packages. Mojang has no Java 8 for Apple Silicon and stopped at an old update elsewhere. Amazon Corretto was the first choice. Its Java 8 stops compiling code on Apple Silicon after a while, in 12 of 12 starts of 1.12.2, which leaves the game to the interpreter. Zulu does not have this fault and offers a package without the developer tools (40 MB instead of 98 MB). From 1.13 a prepared client on Java 8 [starts with more memory](../core/app/src/launch/plan.rs): 1,024 MB and a fifth of what its maximum has above that. Java 8 only takes more while cleaning costs a tenth of the time, which happens during an ordinary start of 1.16.5 but not during a fast one. With the usual 512 MB it then marked the whole heap again and again in the world, which cost 11 to 14 % of the pictures on Windows.
- **Java 17** replaces Java 16 on Apple Silicon for 1.17, because Mojang has no native Java 16.
- **A newer Java for 1.13–1.17.1.** It belongs to a prepared start, which these releases don't get for now. Vanilla then runs on Java 17 with managed settings, on [every system](../core/app/src/launch/newer.rs), because a class image needs it. With mods, only 1.17 and 1.17.1 do, on Fabric, Quilt and the Forge builds that support it. Their mods are [checked](../runtime/compiler/Newer.java) once in the background for anything that Java 17 no longer has. Until then, and after a failed start, the game uses the Java of its release.
- **Libraries.** Mojang publishes no arm64 libraries before 1.19. The [replacements](../core/minecraft/src/launch/replacements.rs) name LWJGL 2.9.4 or 3.3.1, JNA 5.12.1 and the matching controller library instead. Five small archives that nobody publishes [come with Axial](../runtime/libraries/README.md).
- **Existing installations** of affected versions show Install once instead of Play, because their libraries changed. This takes a few seconds and replaces an Intel Java at the same time. Worlds, mods and settings stay as they are.
- A Java that the player picked for another processor is refused with an explanation.
- A mod that brings its own Intel library cannot load it in a native process.

The table compares both on an M4 with optimization on, from the request to the last texture atlas.

| Installation | Intel Java | Native Java |
| --- | --- | --- |
| Vanilla 1.8.9 | 2.4 s | 0.8 s |
| Vanilla 1.12.2 | 2.7 s | 0.9 s |
| Forge 1.7.10 | 8.8 s | 3.1 s |
| Forge 1.7.10, UniMixins | 14–18 s | 4.5 s |
| Forge 1.12.2, larger pack | 18.6 s | 7.1 s |

#### Managed Play

Release builds on an M4, optimization off compared with on. Times run from the request to the last texture atlas of the title screen. The first Play is the very first one of a new instance. The later ones are the median of four.

| Installation | First Play | Later Plays | Optimization off |
| --- | --- | --- | --- |
| Vanilla 1.7.10 | 0.7 s | 0.6 s | 0.9 s |
| Vanilla 1.8.9 | 0.9 s | 0.8 s | 1.5 s |
| Vanilla 1.12.2 | 1.0 s | 0.9 s | 1.9 s |
| Vanilla 1.16.5 | 2.1 s | 1.7 s | 5.1 s |
| Vanilla 1.20.1 | 1.9 s | 1.9 s | 3.6 s |
| Vanilla 1.21.11 | 2.0 s | 1.9 s | 4.1 s |
| Vanilla 26.4.1 | 2.3 s | 2.0 s | 4.6 s |
| Fabric 1.14 | 2.1 s | 1.9 s | 5.5 s |
| Fabric 1.14.3 | 2.1 s | 1.6 s | 4.5 s |
| Fabric 1.16.5, mods | 2.8 s | 2.4 s | 7.4 s |
| Fabric 1.21.1, mods | 2.5 s | 2.5 s | 5.0 s |
| Fabric 26.4.1 | 2.7 s | 2.5 s | 4.6 s |
| Quilt 1.21.1, mods | 3.8 s | 3.8 s | 5.9 s |
| NeoForge 1.21.1, mods | 3.1 s | 3.1 s | 5.8 s |
| NeoForge 1.21.11, mods | 3.4 s | 3.2 s | 5.6 s |
| Forge 1.16.4 | 6.6 s | 6.6 s | 7.2 s |
| Forge 1.16.5, mods | 5.0 s | 4.9 s | 7.7 s |
| Forge 1.18.2, mods | 4.1 s | 3.9 s | 9.0 s |
| Forge 1.20.1, mods | 3.6 s | 3.4 s | 6.0 s |
| Forge 26.4.1 | 5.0 s | 4.8 s | 5.8 s |
| Forge 1.7.10 | 3.4 s | 3.1 s | 3.7 s |
| Forge 1.7.10, UniMixins | 4.7 s | 4.5 s | 5.5 s |
| Forge 1.12.2, larger pack | 7.5 s | 7.1 s | 8.8 s |
| NeoForge 1.21.1, 268 mods | 21.7 s | 21.1 s | 26.4–27.2 s |

The first Play of ten more NeoForge versions from 1.20.2 to 26.3 took 2.9–3.6 s, and that of 19 more Forge versions from 1.17.1 to 26.3 took 3.2–5.7 s. In all, 62 Forge, 15 NeoForge, 11 Fabric and 4 Quilt versions of Minecraft were linked and started at least once, from Forge 1.1 to 26.4.1.

Existing worlds opened on linked profiles and ran for a minute with the same log messages as without Axial. From the request until the player joined: vanilla 26.4.1 3.3 s instead of 7.9 s, Fabric 1.21.1 with mods 6.7 s instead of 10.1 s, NeoForge 1.21.1 with mods 7.7 s instead of 10.8 s, Forge 1.20.1 with mods 13.0 s instead of 15.5 s.

#### Windows and Linux

Release builds of 24 December 2026 on GitHub's hosted x64 machines: 2 cores with 4 threads, 16 GB, graphics in software. Times run from the start of Java to the last texture atlas, as medians of six starts, with the processor time of the game in brackets. Both kinds took turns on the same machine. The machines differ in speed, and the three slowest had Forge and NeoForge on Windows, so only times in the same row and on the same system compare.

| Installation | Windows: optimization off | On | Linux: optimization off | On |
| --- | --- | --- | --- | --- |
| Vanilla 1.20.1 | 6.8 s (20) | 2.4 s (5) | 6.5 s (20) | 2.2 s (5) |
| Vanilla 26.4.1 | 8.4 s (25) | 2.7 s (7) | 8.8 s (26) | 2.8 s (8) |
| Fabric 1.21.1, 13 mods | 15.1 s (46) | 4.5 s (9) | 9.6 s (30) | 3.2 s (6) |
| NeoForge 1.21.1, 12 mods | 25.4 s (81) | 8.6 s (18) | 10.0 s (33) | 3.2 s (6) |
| Forge 1.20.1, 12 mods | 25.5 s (80) | 8.6 s (18) | 13.0 s (44) | 4.0 s (8) |
| Forge 1.16.5, 8 mods | 26.5 s (99) | 9.3 s (19) | 16.0 s (59) | 4.9 s (10) |

The first Play of each new installation used the preparation and was as fast as the next one. In a vanilla 1.20.1 world, frame rates and tick times stayed within noise of the build before the compiler was kept back. Before the launcher read files ahead, an empty file cache cost vanilla 1.7 s on Windows and Fabric 3.6 s. No machine with a hard disk was measured. Forge 1.12.2 with 12 mods gets no compiled game code and gained little.

An earlier build also installed and started from the folders `Game Files` and `Größe Spiele`, with Quilt as well. Minecraft 26.4.1 asks for an sRGB screen format, which the software graphics of these machines offer to X11 only through EGL. It ran there with `SDL_VIDEO_FORCE_EGL=1`, and also on Wayland, both with the libraries that Axial installs.

A day later, the work above was compared with the build before it. Both took turns eight times on the same machine, from the start of Java to the last texture atlas. Three kinds of machine took part, so only times in the same row compare:

| Windows, 25 December 2026 | Before | After | Processor time |
| --- | --- | --- | --- |
| Forge 1.16.5, 8 mods (EPYC 9V45) | 4.9 s | 2.7 s | 8.5 → 5.3 s |
| Forge 1.18.2, 11 mods (EPYC 9V45) | 6.9 s | 3.2 s | 13.4 → 6.9 s |
| Fabric 1.21.1, 13 mods (EPYC 9V74) | 4.5 s | 3.3 s | 8.2 → 8.9 s |
| Forge 1.20.1, 12 mods (EPYC 7763) | 8.1 s | 5.0 s | 15.2 → 13.9 s |
| NeoForge 1.21.1, 12 mods (EPYC 7763) | 7.1 s | 5.8 s | 13.8 → 16.1 s |

#### A folder with a space

The usual folder on macOS is `~/Library/Application Support`, while the M4 times above come from a folder without a space. There the first version could not link Fabric, and the images of Forge and NeoForge failed, as did vanilla's own classes on Java 17. This compares that version with the current one in a folder of that name, on the same M4, as medians of four later Plays and three without optimization.

| Installation | First Play before | First Play now | Later Plays before | Later Plays now | Optimization off |
| --- | --- | --- | --- | --- | --- |
| Vanilla 1.16.5 | 3.1 s | 2.1 s | 1.9 s | 1.7 s | 5.3 s |
| Vanilla 1.20.1 | 3.1 s | 2.4 s | 2.3 s | 2.1 s | 3.9 s |
| Vanilla 26.4.1 | 4.8 s | 4.8 s | 2.3 s | 2.3 s | 5.0 s |
| Fabric 1.21.1, mods | 6.9 s | 2.9 s | 4.6 s | 2.9 s | 5.4 s |
| Forge 1.20.1, mods | 4.3 s | 4.6 s | 4.3 s | 3.8 s | 6.4 s |
| NeoForge 1.21.1, mods | 4.6 s | 3.6 s | 4.0 s | 3.4 s | 6.1 s |

The first Play is a single start.

#### Play by hand

On 23 December 2026 we played each of these on an M4, once without optimization and once linked. The driver pressed buttons and keys inside the game: create a world, walk, turn, pause, save, leave and quit. Both runs of each installation exited cleanly, and linking added no error to the log of any of them.

- **Vanilla:** 1.0, 1.2.5, 1.5.2, 1.6.4, 1.8.9, 1.12.2, 1.13.2, 1.14.4, 1.16.5, 1.17.1 and 1.18.2.
- **Forge:** 1.5.2, 1.6.4, 1.7.2, 1.7.10, 1.8.9, 1.16.1 and 1.16.4. With mods: 1.7.10 with UniMixins, 1.12.2 with a larger pack and with MixinBooter 8.9 and 12.8, 1.16.4, 1.16.5 and 1.18.2.
- **Fabric:** 1.16.5 with mods.

One fault turned up here. UniMixins casts the list of tweakers to `ArrayList`, which the first version of the small tweaker did not provide. It does now.

Turning with a real mouse on 1.0–1.5.2 is untested, because those versions read the pointer from the system and the driver cannot move it.

#### Costs

- A linked instance takes 350–600 MB, most of it the class image. The 268-mod pack takes 1.1 GB. All tables and images together may use 8 GB, and the launches played last keep theirs. Linking needs 3 GB of free space.
- Preparation takes 15–40 s of background work, and 40 s for the large pack. Linking that pack again after a change took 16 s. Preparation stops when a game starts or an install needs the disk, and the application quits within 0.3 s meanwhile.
- The first Play after a new image reads it from disk, which takes 200–250 ms longer.
- With an image, Java holds so little class data outside it that a game first reaches the usual limit in the world. The collection there made the longest frame of Forge 1.16.5 on new land 252 ms instead of 151 ms. A start with an image therefore gets a limit of 256 MB, which takes no memory, and the frame takes 148 ms.
- Prepared files leave once no instance uses them: after its deletion, after a change of its mods, or with a new compiler. The owner of the work ahead of Play removes them between two preparations. Files that a launch or running game names stay for a later pass, and Play never waits for this. On a used test profile, 247 of 251 files left, about 170 MB.

#### Open points for M9

- **Large packs.** The 268-mod NeoForge pack still takes 21 s. What remains is serial work: block models, setup events of the mods, repeated work of the loader and log filters.
- **Not installable:** Forge 1.14.3.
- **Minecraft 26.4.1** waits for Mojang's account server inside its constructor, between 0.1 and 1.3 s.
- **Quilt Loader** needs about 1.5 s for its own scan before the first class.
- **Assets of 1.6.1–1.7.2.** These versions need their assets under readable names. Play now compares each copy with its last full check and repairs only what changed. With debug builds on an M4, this step fell from 0.8–1.8 s to 0.07–0.12 s, and to 0.18–0.29 s for the first Play after the application starts, because that one hashes every copy once.
- **Letters outside ASCII on Windows.** For a user or folder name such as `Größe`, Java 17 and 21 there misread the address of each archive, so the image of vanilla before 26.1 holds only the platform. On a hosted machine 1.20.1 on Java 17 then took 11.0 s instead of 13.3 s, against 7.7 s instead of 13.1 s in a plain folder. Loaders keep their table and are not affected.
- **Not covered:** gameplay on Windows and Linux, Intel Macs, and a real mouse on 1.0–1.5.2. The removal of old files passes its tests on Windows, but none of them lets a game map a file meanwhile. Such a file should stay for a later pass.

## Release gates

Compare stock against candidate with matched JVM settings, visuals, packs, hardware, and input probes.

- **Launch:** less than 3 s from Play to the title screen, 2 s where possible, on every version and loader and from the first Play. Class images are allowed, because they come from class files alone and no game has to run for them. Report cold launch, preparation, and rebuild costs separately. Shorter animations and work deferred into gameplay earn no credit.
- **Gameplay:** zero regressions on real non-flat survival and traversal workloads with realistic frame pacing across first input, early and sustained frame gaps, server ticks, CPU, and peak memory on both low-end and high-end hardware. Every gameplay replacement must prove a measured net win; a startup gain never offsets a gameplay regression.
- **Correctness & compatibility:** exact registry IDs, state transitions, shapes, resource/pack override and reload-failure recovery, save/reopen parity in stock Minecraft, clean coexistence with popular optimization and content mods, untouched `mods/` and signed installs, and verified fallback when disabled or unsupported. See [acceptance benchmarks](../acceptance/bench/README.md).
