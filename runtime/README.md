# Offline compatibility compiler

The compiler resolves each capability independently against verified inputs. Desktop and API use the same [launcher enrollment](../core/app/src/launch/delivery/enrollment.rs). Builds without a compiler use the installed client and loader. See [launcher qualification](../docs/RUNTIME.md#m6-launcher-qualification) for tested targets and remaining limits.

## Build and test

Use Python 3.10+ and a JDK 17 or newer. Set `JAVA_HOME` to the compiler JDK if necessary. Run from the repository root.

The compiler runs on Java 17 or later. The request's `java` field identifies the **game** VM (8 through 25). It controls multi-release library selection and the maximum classfile version for every resolved contract. Emitted owners retain their original major and minor versions. Helpers, the Knot adapter and the classes that serve linked games target Java 8. The adapters for modules require Java 16 or 17.

```sh
python3 -B runtime/build.py test
python3 -B runtime/build.py build
```

[build.py](build.py) checks downloaded dependencies against SHA-256 pins. The compiler JAR includes the templates, loader adapters, ASM, Gson, TinyRemapper and Mapping IO. ModLauncher and Mixin APIs are compile-only. No game classes ship in the bundle. The tests use generated archives with JVM verification.

To build the API and desktop with the qualification bundle, select JDK 21 in `JAVA_HOME` and run

```sh
python3 -B runtime/build.py bundle
export AXIAL_RUNTIME_COMPILER="$PWD/.run-logs/m2-compiler/compiler.jar"
node scripts/cargo-target.mjs run -- cargo build --locked -p axial-api -p axial-desktop
```

Both the bundle task and [Rust build](../core/app/build.rs) check [the pinned digest](compiler.sha256). A supplied missing or mismatched file fails the build. Leave the variable unset to build without the compiler. This setting applies at build time only.

The [candidate workflow](../.github/workflows/release.yml) builds one bundle with JDK 21 on Linux. Each native packaging job embeds that same file and checks the final executable for the exact bytes before signing the handoff. Local builds omit the compiler by default.

## Compile local inputs

```sh
python3 -B runtime/build.py inspect request.json
python3 -B runtime/build.py compile request.json output
python3 -B runtime/build.py verify request.json output
```

The request describes an already trusted installation. Each input must have a path relative to the request or an absolute path, and a lowercase SHA-256 digest from the caller. The compiler checks the bytes against those digests. The caller owns provenance. A minimal request has this shape.

```json
{
  "java": 21,
  "namespace": "official",
  "client": {"path": "client.jar", "sha256": "<64 hex digits>"},
  "patches": [],
  "libraries": [{"path": "library.jar", "sha256": "<64 hex digits>"}],
  "official": {"path": "client-mappings.txt", "sha256": "<64 hex digits>"}
}
```

Supply the full required library set. For split clients, give the base as `client` and the ordered class overlays as `patches`. Later patches take precedence. A library with a conflicting class makes that name ambiguous. The indexer reads the selected Java platform's multi-release entries. It limits each archive to 192 MiB, each class to 8 MiB, and total archive, mapping and inflated bytes to 768 MiB. ZIP64 is outside the accepted input format.

| Namespace | Client | Mapping files |
| --- | --- | --- |
| `named` | Mojang names or an unmapped vanilla client | None |
| `official` | Obfuscated | `official` ProGuard |
| `intermediary` | Signed client remapped in memory during delivery | `official` and `mappings` Tiny v1/v2, official to intermediary |
| `srg` | Remapped base plus patches | `official` and `mappings` SRG, TSRG or TSRG2 |

Every client resolves the same [capability list](compiler/Families.java) without reading a game name. Each [pass](compiler/Pass.java) starts from something that survives obfuscation, such as a library call, a text constant or a JDK type, and follows inheritance, descriptors and data flow from there. Mappings only translate the result into a loader's namespace. Only the verified client supplies candidates. A missing or ambiguous match excludes that capability and its dependents.

The [mipmap adapter](support/Gamma.java) reuses the 256 exact byte-channel powers computed on the game's VM. Minecraft still blends the pixels, handles transparency and converts back to the output color space. Unrecognized inputs use the original calculation.

`inspect` writes JSON to stdout without emitting classes. `compile` creates a new directory, writes `classes/<internal-name>.class` for each output, then writes `manifest.json` last. `verify` independently regenerates the entire result and checks file membership and bytes. Use the same compiler binary and dependencies for both steps. Invalid inputs and failed verification exit nonzero. A valid compilation can contain refusals and zero classes.

The format 2 manifest binds target Java, namespace, ordered input digests and compiler identity. Each capability records its prerequisites, adapter, owned and supporting classes, exact class digests, matched members, the edits that a loader may repeat elsewhere and any typed refusal. A capability is `resolved` or `refused`. Resolving includes emitting and verifying its classes, so a rejected edit reports `UNVERIFIED` and refuses only itself and its dependents. Only `emitted` identifies generated classes. Its `runtime` owner identifies support classes under `axial/runtime`. `packageMembers` lists the other classes to account for when planning complete packages. Never mix signed and unsigned classes in one package.

The three commands above accept an optional final JSON file of observed differences from the verified base. Keys are physical internal class names and values are new digests or null for missing classes. A changed owner or helper refuses the affected capability and its dependents. This is a compiler test input.

## Delivery

When **Optimize automatically** is off, Play uses the original command. When enabled in a bundled build, the coordinator looks for a receipt bound to the admitted installation, compiler, Java major, ordered library inputs and observed mod set. An unsupported client, custom runtime or extra JVM arguments bypasses enrollment. Unreadable or ambiguous mod directories also use the original path.

A missing or stale receipt allows the original game to start immediately. One optional task waits until no game is active, then acquires missing official mappings, rechecks the inventory and managed Java, and runs the compiler. New game activity cancels compilation. Shutdown joins the compiler and pipe worker. The metadata store retains up to 128 receipt pins. A conflicting file at a content address stays untouched and prevents publication until the conflict is resolved.

Preparation uses the game's verified VM when it can run the compiler. For an older game, runtime discovery checks the installed managed VMs for a verified compiler host. If none qualifies, preparation installs Mojang's Java 17 once in the background. It never changes the executable used to play.

The final spawn check validates the selected files again. Only a selected runtime receives native dispatch properties. The launch report's `runtime_selection` stage records `composed`, `linked` or `original` and the fallback reason when applicable. Individual loader capabilities can still yield.

The [Rust preparation owner](../core/app/src/launch/delivery/compiler.rs) verifies a pinned compiler JAR and managed inputs. It runs `java -jar compiler.jar deliver <backend>` offline and supplies the request through stdin. The binary response starts with big-endian manifest and JAR lengths (two unsigned 32-bit integers), then the 32-byte JAR SHA-256, UTF-8 manifest and JAR. The compiler never writes into the installation.

- Use the installed base version's client and mapping SHA-1 and size. [Mapping acquisition](../core/minecraft/src/download/transfer.rs) shares the authenticated loader-processor download contract. Intermediary JARs and MCP config ZIPs can be supplied intact as `mappings`. The archive digest covers the entire input.
- [Vanilla](compiler/Delivery.java) requires one matching signer on every class of a signed archive. Incomplete signatures, mixed signers or a signature the JDK cannot verify leave Play on the original path. Only an authenticated unmapped Java 8 client with no signature files can qualify as unsigned. The separate local JAR preserves the game entry point, checks emitted bytes and class counts, stores classes uncompressed and compresses resources. Signature files are removed only in the derivative.
- [Knot](link/Knot.java) loads a Mixin plugin through `fabric.addMods` or `loader.addMods`. [ModLauncher](link/LaunchPlugin.java) discovers a launch plugin on the classpath. Neither adapter writes to the user's mods directory.
- [Managed publication](../core/minecraft/src/managed/fs.rs) uses create-only staging, synchronization and readback. The receipt binds input digests and the verified output to their filesystem revision witnesses. Reopening requires an independently retained receipt digest and fresh guarded observations. Missing or changed witnesses reject the fast path. Full byte verification runs during background preparation. A change after preparation disqualifies that selection at admission or the final check before spawn.

### Loader decisions

The compiler resolves prerequisites before delivery. The [guard](link/Guard.java) rejects known conflicts, opaque services and unverifiable dependencies. It decides for one class at a time, because a loader exposes one final definition at a time. A class can load before a prerequisite, so consumers also check live evidence when they run.

The [member check](link/Members.java) works on the final class, after every other mod changed it, and applies all of an edit or nothing.

- **Movable edits** depend on one call and its operands. The compiler records the exact straight-line code that each one replaces. The guard repeats the edit in the live method when that code occurs as often as before, no jump or handler range splits it and no variable it reads has a new write. An edit that adds a branch is never movable. Injections elsewhere in the method survive. A redirected, wrapped, removed or repeated call declines the edit, as does a changed argument.
- **Every other edit** replaces its whole method. That method and the same-owner helpers it needs must match the compiler input.

Widened visibility, removed final flags and unrelated members survive. Incompatible layouts and a collision with a generated member decline the replacement.

On Fabric and Quilt the guard runs as the last Mixin extension. MixinExtras applies its wrappers after ordinary injectors, so an earlier check would accept a call that a mod is about to wrap. If another extension still follows, every remaining edit yields.

For dependencies the [conflict check](link/Conflicts.java) compares the compiler's required members with pending and applied Mixin targets in the loader namespace. Unknown selectors, opaque plugins and unreadable targets cause that capability to yield. Enable `-Daxial.diagnostics=true` to see the decision for each encountered owner.

Conflict checks read declarations and Mixin annotations. Only the merge needs full method bodies and expanded frames. The guard keeps up to eight verified inputs of at most 32 KiB each while another undecided group needs them. It reopens each resource and checks exact byte equality before reusing its digest and declarations. Access changes and Mixins are checked again at each definition. The last decision for an input releases it.

### Isolated delivery driver

Build the [isolated driver](../core/app/examples/delivery.rs) with `node scripts/cargo-target.mjs run -- cargo build --locked -p axial-app --features test-support --example delivery`. A fixture specifies a canonical disposable library root, Java executable, verified base version, loader key and build inputs. The build supplies the backend, pinned compiler, signed client, compiler request and any `loader_libraries` FML loads outside the classpath. All archive paths are absolute and inside that library. The classpath must contain the ordered request libraries followed by the signed client.

Use `target/debug/examples/delivery fixture.json check -cp "$CLASSPATH"` to compile, publish and check selection. Retain the printed receipt SHA-256 outside the library and supply its 32 bytes as the fixture's optional `receipt` array to exercise reopening. Modes `on` and `off` take the complete **offline fixture** JVM arguments. The driver appends the `TEST_DRIVER` observer after checking the selection. Never use a player profile or real credentials. This exercises the launcher's delivery code independently of desktop account and intent admission.

## Linking ahead of Play

A loader makes the same classes at every Play. [Linking](../docs/RUNTIME.md#m9-linking-ahead-of-play) lets it make them once, ahead of Play. The compiler JAR then holds these parts.

| Part | Runs in | Purpose |
| --- | --- | --- |
| [Loaders](compiler/Loaders.java) | compiler | Changes one archive of the installed loader so that it can record classes and serve them later. An archive only receives the helpers that its edited classes reach |
| [load](load) | game VM | [Link](load/Link.java) records what the loader's transformers return. [Table](load/Table.java) serves it. One entry class exists per loader design: [Knot](load/Knot.java), [Wrapper](load/Wrapper.java), [Jars](load/Jars.java) and [Layers](load/Layers.java) |
| [watch](watch) | game VM, linking only | Changed platform classes that report every path before anything looks at it, and whether the code asks for its presence, its contents or the names in it. Random identifiers follow a fixed sequence there, so two links return the same bytes |
| [Linked](compiler/Linked.java) | compiler | Writes the table, the lambda classes and the class list of an image |
| [Newer](compiler/Newer.java) | compiler | Tells whether the mods of an old release also run on [Java 17](../docs/RUNTIME.md#native-java) |

The launcher calls `java -jar compiler.jar` with `loader`, `watch`, `newer`, `table` or `image` for these steps. Every step runs offline, and all of them write into a private folder that the [launcher](../core/app/src/launch/linking.rs) owns.

- **Order.** The loader's own transformers do all the work, in their own order. The edits of the compiler run among them, through the same [guard](link/Guard.java) as at Play. [Processor](link/Processor.java) is the adapter for NeoForge without ModLauncher.
- **Decisions.** [Decisions](load/Decisions.java) stores what every Mixin config plugin answered. Equal answers at Play let the table serve before Mixin prepares anything. The first class that has no entry wakes the rest of Mixin.
- **Names.** Classes that Mixin generates carry new numbers in each process. The table keeps its copies under a name that no loader uses.
- **Lambdas.** A linked game never runs Mixin on a class again, so [Lambdas](compiler/Lambdas.java) also writes the lambda classes of the game under every loader.
- **Diagnosis.** The link prints each class that keeps the loader's path. At Play, `-Daxial.diagnostics=true` prints a line once the table serves.

## Implementation

- [Inputs](compiler/Inputs.java) indexes byte snapshots. [Names](compiler/Names.java) translates a logical owner, member and complete descriptor together.
- [Program](compiler/Program.java) answers every type question from bytes, including the JDK's own classes, without defining a game class. [Facts](compiler/Facts.java) indexes constant pools to find candidate classes. [Flow](compiler/Flow.java) computes control and value flow for one candidate method on demand. Matches never depend on local slots or adjacent instructions.
- [Pass](compiler/Pass.java) separates matching from rewriting. `match` reads the pristine program and returns sites. `rewrite` applies one site to a private [copy](compiler/Edit.java) and never searches. No match reports `MISSING`. More than one site where a pass expects one reports `AMBIGUOUS`. Nothing scores or guesses.
- [Emitter](compiler/Emitter.java) writes every edited class. Unedited methods keep their original bytes, frames and line numbers. It keeps the classfile version, computes frames from `Program` and checks the structure of the class and the types in changed methods before accepting it. An edit can repeat a type relation that the installed class already needed from an unlisted loader library. It cannot introduce one.
- [Contracts](compiler/Contracts.java) records the classes and members that a capability matched. [Families](compiler/Families.java) declares the capabilities. [Compiler](compiler/Compiler.java) resolves dependencies, enforces one owner and produces the manifest.
- [Template](compiler/Template.java) binds Java methods that were compiled against [placeholder types](template/Api.java) to what a match found. A placeholder without a binding refuses the edit.
- [StateSpace](template/StateSpace.java) enumerates a Cartesian product in canonical order. [Indexed](template/Indexed.java) shares transition rows. [Tables](template/Tables.java) adapts identity and immutable value maps to the game's table API. [Lookup](template/Lookup.java) delegates neighbour wiring to Minecraft for map storage and for layouts without the grid APIs. The constructor without a codec binds directly to the two-argument factory.
- [Neighbours](support/Neighbours.java) holds the transitions of 1.8–1.12.2. States that differ in one property share its row, and each block keeps one index of its properties and values. The constructor fills every row before it returns, so a lookup never computes or allocates. The original table and the method that filled it go away. Lookups that the table would miss still miss, including a copy of the current value.
- [StateLink](compiler/StateLink.java) replaces the whole constructor. It removes private helpers reachable only through the retired constructor. Minecraft retains its codecs, state accessors and shape caches. The table adapter resolves the verified private neighbor field in the declaring module. A missing handle or a custom population method selects the original wiring path.
- [Geometry](support/Geometry.java) reuses wall factories and pure support comparisons during registry bootstrap. The comparison sites revert to their original targets when bootstrap exits. The [state cache constructor](compiler/Geometry.java) reads one private array of support types and short-circuits the original bounds predicate without a stream. Each state keeps its own collision and support data.
- [Startup](support/Startup.java) defines and links the entry point's classes on another thread without running an initializer. [ClassOrder](compiler/ClassOrder.java) lists them. Where a client loads its natives before it first uses the data fixers, [Overlap](compiler/Overlap.java) proves which initializers can run beside that call and which must come first. The crash report that the client writes and discards to load its reporting classes gets a third thread when the same proof separates it from both. Clients from 1.21 to 1.21.11 load no natives there, so only the report runs beside the fixers. The game continues once all of them have ended, and an error appears where the game first needed the result.
- [Native access](compiler/Startup.java): clients from 26.4 ask for JNA before any other native library. Its initializer starts with the entry point on another thread. `Overlap.apart` shows that it stays in its own package, which the entry point never enters before that request, even on a failure path. The wrapped native load waits for it before LWJGL loads, and its error appears where the game asks for the library. A folder set through `jna.tmpdir` keeps the original order.
- **Proofs under loaders.** [Graph](compiler/Graph.java) gives the overlap analysis dominators, so only work that every path starts counts as done. Each overlap records every class whose code it read. A loader companion carries these names and one digest per proof. The [guard](link/Guard.java) refuses a proof when a Mixin, access widener, access transformer or refused group reaches one of its classes. A background thread then compares the bytes that the loader serves with the digest. Anything short of a match keeps the original order.
- [Window bridge](compiler/Startup.java): on macOS the client sends messages to its window through a library that extracts and loads native code at first use. `Startup.bridge` runs that one initializer beside the registries. `Overlap.isolated` proves that it waits for no other initializer, reads no field that can change and writes none. Native code is outside that proof, so the edit only accepts the archive that was [read by hand](../docs/RUNTIME.md#m86-startup-and-legacy-states). JNA stays on the entry thread because its initializers form cycles. Every message to AppKit also stays there. Opening a window replaces the exception handler that the library installs, so `Startup.bridged` installs it again where the game first used the library. A failed load reports its original error at that point. Under a loader it starts only when the proof holds. On Forge and NeoForge it starts before the entry point hands the registries to another thread.
- [Edges](compiler/Edges.java) holds the passes anchored on library calls. [Fixers](support/Fixers.java) returns the finished data converter at once and holds back the library's optional bulk optimization until the title is up, or until a 1.13 client's start returns, then runs it on one low-priority thread at reduced duty. A conversion needed earlier compiles only its own rule. [Archives](support/PackArchive.java) index one open ZIP to skip definite misses and share its entry listing, both dropped when the ZIP closes. [Audio](support/Audio.java) opens the default device while the game continues loading. Clients from 1.18 ask for a device by name, so preparation uses the default name that the game itself just read. The game receives that device once. If it asks for another, the prepared one closes first. A device that nobody asks for closes after a minute.
- [Speech](compiler/Speech.java) binds the installed narrator API and delays the speech device until something can use it. With narration enabled, Minecraft checks the real device before opening packs. With it off, automatic screen narration can skip that check only where the skipped branch has no other effect. Explicit availability checks and speech requests still initialize the device.
- [Presentation](compiler/Presentation.java) shortens the initial splash exit and title transition after the successful reload callback. Pack recovery, accessibility prompts and subsequent reloads retain the game’s control flow.
- [Lambdas](compiler/Lambdas.java) writes the classes that the JVM would otherwise generate when a lambda first runs. It covers the classes that the entry point starts in the composed vanilla client, and the whole game once a loader is [linked](#linking-ahead-of-play). Each generated class makes the same conversions, passes the structural verifier and keeps the single instance of a lambda without captures. A site that it cannot reproduce stays as it was. The visible difference is one extra frame in a stack trace.
- [Atlas](compiler/Atlas.java) draws the still sprites of an atlas in memory and uploads one image per mip level. Minecraft uploads each sprite to its own texture and draws it into the atlas. The [helper](support/Atlas.java) reads the uniform block that the game wrote for that draw and declines anything other than an unscaled copy. Animated sprites and very large atlases keep the original path. A resource pack that replaces the sprite animation shader no longer changes still sprites.
- [Assets](support/Assets.java) indexes the game files on a Java 8 class path, where the platform searches every archive for each request. It returns the same URLs and bytes. A directory, a linked manifest or another class loader leaves every request with the platform. Once an atlas starts reading a large folder, up to three threads decode its images ahead of the game. Upload order and every graphics call stay on the original thread.
- [Images](support/Images.java) decodes common PNG layouts directly on clients that read textures through ImageIO. Anything unusual goes to ImageIO with the same bytes. [Coverage](support/Coverage.java) repeats Minecraft's cutout scan over rows. [Glyphs](compiler/Glyphs.java) and [Models](compiler/Models.java) skip repeated glyph queries, model roots, parent walks and property predicates.

### First reload

[Preparation](support/Preparation.java) shares what the first reload would compute twice. It starts with the game, ends when that reload completes or fails, and nothing outlives the process.

- [Path listings](support/PackIndex.java) hold at most 48,000 names. They require the built-in archive or its verified read-only loader mount.
- Multipart predicates and [shader stages](support/Shaders.java) need the same condition and state definition, or the same compiler, source and device. Stages use up to 4 MiB and return an independent native buffer per hit. Minecraft owns module creation and disposal.
- With diagnostics enabled, one line reports listing hits and misses, and the predicates and stages reused within the reload.

### Gameplay qualification

[Palettes](compiler/Palettes.java) adds a first attempt to `pack`. [Storage](template/Storage.java) translates built-in local IDs in first-use order without expanding the whole section and declines any other storage, which leaves the original method to run. [Packing](support/Packing.java) compares references directly for up to 16 local IDs. Wider local palettes use an identity index with at most 512 short entries. Minecraft owns reads, writes, growth, copying, the concurrency detector, network and codec boundaries, and collision handling.

## Registry and gameplay proof

Use a fresh directory per proof. The first command below runs vanilla. The second runs the existing isolated Apple Silicon fixture for a loader. It accepts `fabric`, `quilt`, `forge` or `neoforge` and requires the corresponding prepared profile and matching archive request. Run these serially.

```sh
python3 -B runtime/proof.py request.json .run-logs/vanilla-proof --java /path/to/target/bin/java
python3 -B acceptance/bench/game/states.py fabric fabric.json .run-logs/fabric-proof
```

Each proof compares two independent compiles, regenerates the result with `verify`, and runs stock and linked code with `-Xverify:all` on the target JVM. The test fixture uses a private archive copy. Loader trials run offline with empty mod folders, wait for the title screen, inspect registries on the game thread, and request a normal stop. No installed archive is changed.

The [probe](proof/Registry.java) checks that the intended constructor ran. It compares a length-delimited transcript covering registry IDs and keys, every state and property in order, cycle and all forward and reverse transitions, missing-property errors and fallback, and cached collision boxes using raw coordinate bits. A second digest covers wall outlines, face support flags and the large and full collision shape flags. It replaces only the exact JVM identity suffix of an owner in exception text with a stable class reference. Results are comparable within a target. Different namespaces can legitimately produce different exception text.

The registry tests establish state construction equivalence on those fixtures. See the [delivery matrix](../docs/RUNTIME.md#m3-verification-scope) for live coverage. Sustained gameplay and launch performance have separate gates.

[Gameplay](proof/Gameplay.java) compares storage transitions, packed words, network buffers, NBT output, full-state shape bounds and paired motion queries in each JVM. An empty section and a mixed partial-block section exercise `noCollision` with and without a synthetic entity contact. The observer also compares unobstructed results with the block iterator outside suffocation-only queries. The optional `--sections` fixture contains consecutive, uncompressed named NBT compounds, each holding one saved section’s `block_states` payload. Use a trusted local fixture from a closed world. Passing it exercises the game’s codec, section and collision iterator on real block data with a deterministic block view. The default proof skips that fixture. Neither mode measures live frame or tick times.
