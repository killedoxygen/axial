# Offline compatibility compiler

The compiler resolves each capability independently against verified inputs. Desktop and API use the same [launcher code](../core/app/src/launch/delivery/discover.rs) to choose what it compiles. Builds without a compiler use the installed client and loader. See [launcher qualification](../docs/RUNTIME.md#m6-launcher-qualification) for tested targets and remaining limits.

## Build and test

Use Python 3.10+ and a JDK 17 or newer. Set `JAVA_HOME` to the compiler JDK if necessary. Run from the repository root.

The compiler runs on Java 17 or later. The request's `java` field identifies the **game** VM (8 through 25). It controls multi-release library selection and the maximum classfile version for every resolved contract. Emitted owners retain their original major and minor versions. Helpers and the classes that serve linked games target Java 8. Those for loaders with modules need Java 16.

```sh
python3 -B runtime/build.py test
python3 -B runtime/build.py build
```

[build.py](build.py) checks downloaded dependencies against SHA-256 pins. The compiler JAR includes the templates, the classes that go into a loader, ASM and Gson. The ModLauncher and LaunchWrapper APIs are compile-only. No game classes ship in the bundle. The tests use generated archives with JVM verification.

To build the API and desktop with the qualification bundle, select JDK 21 in `JAVA_HOME` and run

```sh
python3 -B runtime/build.py bundle
export AXIAL_RUNTIME_COMPILER="$PWD/.run-logs/m2-compiler/compiler.jar"
cargo build --locked -p axial-api -p axial-desktop
```

Both the bundle task and [Rust build](../core/app/build.rs) check [the pinned digest](compiler.sha256). A supplied missing or mismatched file fails the build. Leave the variable unset to build without the compiler. This setting applies at build time only.

The [candidate workflow](../.github/workflows/release.yml) builds one bundle with JDK 21 on Linux. Each native packaging job embeds that same file and checks the final executable for the exact bytes before signing the handoff. Local builds omit the compiler by default.

## Request

A game without a loader comes to the compiler as a request, which describes an already trusted installation. A game with a loader comes as [the classes that the loader made](#changes-after-the-mods). Each input must have a path relative to the request or an absolute path, and a lowercase SHA-256 digest from the caller. The compiler checks the bytes against those digests. The caller owns provenance. A minimal request has this shape.

```json
{
  "java": 21,
  "client": {"path": "client.jar", "sha256": "<64 hex digits>"},
  "libraries": [{"path": "library.jar", "sha256": "<64 hex digits>"}]
}
```

Supply the full required library set. A library with a conflicting class makes that name ambiguous. The indexer reads the selected Java platform's multi-release entries. It limits each archive to 192 MiB, each class to 8 MiB, and total archive and inflated bytes to 768 MiB. ZIP64 is outside the accepted input format.

Every client resolves the same [capability list](compiler/Families.java) without reading a game name. Each [pass](compiler/Pass.java) starts from something that survives obfuscation, such as a library call, a text constant or a JDK type, and follows inheritance, descriptors and data flow from there. No pass reads Mojang's names. Only the game's own classes supply candidates. A missing or ambiguous match excludes that capability and its dependents.

The [mipmap adapter](support/Gamma.java) reuses the 256 exact byte-channel powers computed on the game's VM. Minecraft still blends the pixels, handles transparency and converts back to the output color space. Unrecognized inputs use the original calculation.

Equal inputs and an equal compiler give equal bytes. Invalid inputs exit nonzero. A valid compilation can contain refusals and zero classes.

A capability is `resolved` or `refused`. Resolving includes emitting and verifying its classes, so a rejected edit reports `UNVERIFIED` and refuses only itself and its dependents. Support classes live under `axial/runtime`. Never mix signed and unsigned classes in one package.

## Delivery

A delivery is the changed client of a game without a loader. When **Optimize automatically** is off, Play uses the original command. When enabled in a bundled build, the coordinator looks for a receipt bound to the admitted installation and the compiler. An unsupported client, a custom runtime or extra JVM arguments rule a delivery out.

A missing or stale receipt allows the original game to start immediately. One optional task waits until no game is active, then hashes the inputs, rechecks the inventory and runs the compiler. New game activity and shutdown end the compiler with its whole process tree. The metadata store retains the digests of up to 128 receipts. A conflicting file at a content address stays untouched and prevents publication until the conflict is resolved. A game that fails on its own with a delivery starts the plain way from then on.

Preparation uses the game's verified VM when it can run the compiler. For an older game, runtime discovery checks the installed managed VMs for a verified compiler host. If none qualifies, preparation installs Mojang's Java 17 once in the background. It never changes the executable used to play.

The final spawn check validates the selected files again. Only a selected runtime receives native dispatch properties. The launch report's `runtime_selection` stage records `composed` for a game with a delivery or `original`, with `_prelinked` for one that starts from [linked](#linking-ahead-of-play) classes, and the fallback reason when applicable.

The [build](../core/app/src/launch/delivery/build.rs) writes the request into the private [workspace](../core/minecraft/src/managed/fs/workspace.rs) and runs `java -jar compiler.jar deliver <request>` offline. The compiler answers on standard output with the length of the JAR as a big-endian 32-bit integer, its SHA-256 and the JAR. It never writes into the installation.

- The signed client must have the SHA-1 and size that the installed base version names.
- [Vanilla](compiler/Delivery.java) requires one matching signer on every class of a signed archive. Incomplete signatures, mixed signers or a signature the JDK cannot verify leave Play on the original path. Only an authenticated unmapped Java 8 client with no signature files can qualify as unsigned. The separate local JAR preserves the game entry point, checks emitted bytes and class counts, stores classes uncompressed and compresses resources. Signature files are removed only in the derivative.
- [Managed publication](../core/minecraft/src/managed/fs.rs) uses create-only staging, synchronization and readback. The receipt names the archive and the filesystem revision of every input. Reopening requires the digest of the receipt from the metadata store and equal revisions of all files. Only background preparation hashes the inputs. A change after preparation disqualifies that selection at admission or the final check before spawn.

## Changes after the mods

Under a loader the same capabilities change the classes that the loader made, after every mod had its turn. Nothing of Axial takes part in the loader's work. The [table](compiler/Linked.java) of a linked launch holds the result, so Play decides nothing any more. The matches look at the classes as they really run, with every change of the mods in them. The link also keeps each class of the game as it was before the mods. By comparing both, [Contracts](compiler/Contracts.java) sees what a mod changed.

- **Movable edits** depend on one call and its operands and keep everything around them, also what a mod added there. They apply wherever the match holds.
- **Every other edit** replaces code. It applies only where that code, what it calls in its own class and what the match rests on are the same as before the mods.
- An edit that takes over every read of a member yields when a mod uses that member too.
- A capability that meets a change of a mod yields alone. The others apply.
- Releases up to 1.12.2 never show the class before the mods. They get the movable edits only.

The link prints one line per capability with its passes or the reason why it yields. The helpers move next to the entry point of the game, because a loader gives every class one owner. When a mod adds Mixin configs at Play that the link did not see, their targets take the loader's own path. If one of them was changed together with other classes, all of these do.

## Linking ahead of Play

A loader makes the same classes at every Play. [Linking](../docs/RUNTIME.md#m9-linking-ahead-of-play) lets it make them once, ahead of Play. The compiler JAR then holds these parts.

| Part | Runs in | Purpose |
| --- | --- | --- |
| [Loaders](compiler/Loaders.java) | compiler | Changes one archive of the installed loader so that it can record classes and serve them later. An archive only receives the helpers that its edited classes reach |
| [load](load) | game VM | [Link](load/Link.java) records what the loader's transformers return. [Table](load/Table.java) serves it. One entry class exists per loader design: [Knot](load/Knot.java), [Wrapper](load/Wrapper.java), [Jars](load/Jars.java) and [Layers](load/Layers.java) |
| [watch](watch) | game VM, linking only | Changed platform classes that report every path before anything looks at it, and whether the code asks for its presence, its contents or the names in it. Random identifiers follow a fixed sequence there, so two links return the same bytes |
| [Linked](compiler/Linked.java) | compiler | Writes the table, the lambda classes and the class list of an image |
| [Learned](load/Learned.java), [Library](compiler/Library.java) | game VM, compiler | What a loader works out from the same files at each start, such as annotations, core mod scripts, access files, names and settings. The link keeps the answers in the table, and `Library` edits the classes of a loader that ask |
| [Archives](load/Archives.java), [Unions](load/Unions.java), [Signatures](load/Signatures.java), [Contents](load/Contents.java) | game VM | Open archives beside the first thread, open only those that something is needed from, leave out checking their signatures again, and serve the files that the game reads from them out of the table |
| [Brought](load/Brought.java) | game VM | Archives that a mod puts into the game folder while it starts, as Essential does. Such a mod can update itself after Axial looked, so the table has nothing of these archives, and it serves nothing at all once one of them is another one |
| [ClassOrder](compiler/ClassOrder.java), [Ahead](load/Ahead.java) | compiler, game VM | Load classes on two other threads, in the order in which the game and the mods reach them, without running any. They never enter the loader's own path, where mods run code |
| [Threads](load/Threads.java) | game VM | Keeps every helper thread until long after the game has loaded. LWJGL brings the game down on Windows when a thread ends while its library loads |
| [Image](load/Image.java) | game VM, image of Java 17 on Windows only | Loads the classes of a table for the second of two runs |
| [start](start/axial/start/Main.java) | game VM, every Play | Enters the game and keeps Java's thorough compiler back while the game loads. It took half of all processor time there, mostly for code that runs once. Java decides alone again as soon as no new classes arrive, a world starts or the game turns out to be a large pack. Its thread then stays as long as the helpers do. The digests and signature maths that loaders check archives with are compiled first |
| [Origins](compiler/Origins.java) | game VM, image of an older Java only | Gives the archives of the class path addresses that Java 17 recognizes in a folder with a space |
| [Sound](compiler/Sound.java) | compiler | Lets a second sound system of an old release share the device that the first one is still opening |
| [Newer](compiler/Newer.java) | compiler | Tells whether the mods of an old release also run on [Java 17](../docs/RUNTIME.md#native-java) |

The launcher calls `java -jar compiler.jar` with `loader`, `watch`, `newer`, `table` or `image` for these steps. Every step runs offline, and all of them write into a private folder that the [launcher](../core/app/src/launch/linking.rs) owns.

- **Order.** The loader's own transformers do all the work, in their own order. The compiler [changes](#changes-after-the-mods) what they returned.
- **Decisions.** [Decisions](load/Decisions.java) stores what every Mixin config plugin answered. Equal answers at Play let the table serve before Mixin prepares anything. The first class that has no entry wakes the rest of Mixin.
- **Names.** Classes that Mixin generates carry new numbers in each process. The table keeps its copies under a name that no loader uses.
- **Lambdas.** A linked game never runs Mixin on a class again, so [Lambdas](compiler/Lambdas.java) also writes the lambda classes of the game under every loader.
- **Diagnosis.** The link prints each class that keeps the loader's path. At Play, `-Daxial.diagnostics=true` prints a line once the table serves.

## Implementation

- [Inputs](compiler/Inputs.java) indexes byte snapshots of a request, or the classes of a link.
- [Program](compiler/Program.java) answers every type question from bytes, including the JDK's own classes, without defining a game class. [Facts](compiler/Facts.java) indexes constant pools to find candidate classes. [Flow](compiler/Flow.java) computes control and value flow for one candidate method on demand. Matches never depend on local slots or adjacent instructions.
- [Pass](compiler/Pass.java) separates matching from rewriting. `match` reads the unedited program and returns sites. `rewrite` applies one site to a private [copy](compiler/Edit.java) and never searches. No match reports `MISSING`. More than one site where a pass expects one reports `AMBIGUOUS`. Nothing scores or guesses.
- [Emitter](compiler/Emitter.java) writes every edited class. Unedited methods keep their original bytes, frames and line numbers. It keeps the classfile version, computes frames from `Program` and checks the structure of the class and the types in changed methods before accepting it. An edit can repeat a type relation that the installed class already needed from an unlisted loader library. It cannot introduce one.
- [Contracts](compiler/Contracts.java) records the classes and members that a capability matched. [Families](compiler/Families.java) declares the capabilities. [Compiler](compiler/Compiler.java) resolves dependencies, enforces one owner and collects the emitted classes.
- [Template](compiler/Template.java) binds Java methods that were compiled against [placeholder types](template/Api.java) to what a match found. A placeholder without a binding refuses the edit.
- [StateSpace](template/StateSpace.java) enumerates a Cartesian product in canonical order. [Indexed](template/Indexed.java) shares transition rows. [Tables](template/Tables.java) adapts identity and immutable value maps to the game's table API. [Lookup](template/Lookup.java) delegates neighbour wiring to Minecraft for map storage and for layouts without the grid APIs. The constructor without a codec binds directly to the two-argument factory.
- [Neighbours](support/Neighbours.java) holds the transitions of 1.8–1.12.2. States that differ in one property share its row, and each block keeps one index of its properties and values. The constructor fills every row before it returns, so a lookup never computes or allocates. The original table and the method that filled it go away. Lookups that the table would miss still miss, including a copy of the current value.
- [StateLink](compiler/StateLink.java) replaces the whole constructor. It removes private helpers reachable only through the retired constructor. Minecraft retains its codecs, state accessors and shape caches. The table adapter resolves the verified private neighbor field in the declaring module. A missing handle or a custom population method selects the original wiring path.
- [Geometry](support/Geometry.java) reuses wall factories during registry bootstrap. The sites revert to their original targets when bootstrap exits.
- [Shapes](template/Shapes.java): Minecraft works out the collision shape, the solid sides and the light of every block state while it starts, for about 25,000 states in 1.21. A state of the game's own blocks now does so when something first asks, through the game's own code. Several threads can ask at once, so a block keeps its old turn if it is from a mod, if a mod changed what the shape comes from, or if it [fills a list or a map](compiler/Geometry.java) on the way. A request that arrives while the same state is being worked out gets the answer that the game gives at that point. A mod that changes how a state is prepared keeps the original.
- [Startup](support/Startup.java) defines and links the entry point's classes on another thread without running an initializer. [ClassOrder](compiler/ClassOrder.java) lists them. Where a client loads its natives before it first uses the data fixers, [Overlap](compiler/Overlap.java) proves which initializers can run beside that call and which must come first. The crash report that the client writes and discards to load its reporting classes waits until the title is up. Mods add to such a report, and the game writes this one before they exist, so with a loader nobody writes it and only the memory that the game sets aside there stays. The game continues once all of them have ended, and an error appears where the game first needed the result.
- [Native access](compiler/Startup.java): clients from 26.4 ask for JNA before any other native library. Its initializer starts with the entry point on another thread. `Overlap.apart` shows that it stays in its own package, which the entry point never enters before that request, even on a failure path. The wrapped native load waits for it before LWJGL loads, and its error appears where the game asks for the library. A folder set through `jna.tmpdir` keeps the original order.
- [Graph](compiler/Graph.java) gives the overlap analysis dominators, so only work that every path starts counts as done.
- [Window bridge](compiler/Startup.java): on macOS the client sends messages to its window through a library that extracts and loads native code at first use. `Startup.bridge` runs that one initializer beside the registries. `Overlap.isolated` proves that it waits for no other initializer, reads no field that can change and writes none. Native code is outside that proof, so the edit only accepts the archive that was [read by hand](../docs/RUNTIME.md#m86-startup-and-legacy-states). JNA stays on the entry thread because its initializers form cycles. Every message to AppKit also stays there. Opening a window replaces the exception handler that the library installs, so `Startup.bridged` installs it again where the game first used the library. A failed load reports its original error at that point. On Forge and NeoForge it starts before the entry point hands the registries to another thread.
- [Edges](compiler/Edges.java) holds the passes anchored on library calls. [Fixers](support/Fixers.java) leaves out the library's optional bulk optimization, so a conversion compiles only its own rule, on first use. What else can wait runs on one low-priority thread once the title is up, or once a 1.13 client's start returns. [Archives](support/PackArchive.java) index one open ZIP to skip definite misses and share its entry listing, both dropped when the ZIP closes. [Audio](support/Audio.java) opens the default device while the game continues loading. Clients from 1.18 ask for a device by name, so preparation uses the default name that the game itself just read. The game receives that device once. If it asks for another, the prepared one closes first. A device that nobody asks for closes after a minute.
- [Speech](compiler/Speech.java) binds the installed narrator API and delays the speech device until something can use it. With narration enabled, Minecraft checks the real device before opening packs. With it off, automatic screen narration can skip that check only where the skipped branch has no other effect. Explicit availability checks and speech requests still initialize the device.
- [Presentation](compiler/Presentation.java) shortens the initial splash exit and title transition after the successful reload callback. Pack recovery, accessibility prompts and subsequent reloads retain the game’s control flow.
- [Lambdas](compiler/Lambdas.java) writes the classes that the JVM would otherwise generate when a lambda first runs. It covers the classes that the entry point starts in the composed vanilla client, and the whole game once a loader is [linked](#linking-ahead-of-play). Each generated class makes the same conversions, passes the structural verifier and keeps the single instance of a lambda without captures. A site that it cannot reproduce stays as it was. The visible difference is one extra frame in a stack trace.
- [Atlas](compiler/Atlas.java) draws the still sprites of an atlas in memory and uploads one image per mip level. Minecraft uploads each sprite to its own texture and draws it into the atlas. The [helper](support/Atlas.java) reads the uniform block that the game wrote for that draw and declines anything other than an unscaled copy. Animated sprites, very large atlases and a mod with code of its own in the upload keep the original path. A resource pack that replaces the sprite animation shader no longer changes still sprites.
- [Assets](support/Assets.java) indexes the game files on a Java 8 class path, where the platform searches every archive for each request. It returns the same URLs and bytes. A directory, a linked manifest or another class loader leaves every request with the platform. Once an atlas starts reading a large folder, up to three threads decode its images ahead of the game. Upload order and every graphics call stay on the original thread.
- [Images](support/Images.java) decodes common PNG layouts directly on clients that read textures through ImageIO. Anything unusual goes to ImageIO with the same bytes. [Coverage](support/Coverage.java) repeats Minecraft's cutout scan over rows. [Glyphs](compiler/Glyphs.java) and [Models](compiler/Models.java) skip repeated glyph queries, model roots, parent walks and property predicates. Mods replace the code that answers for a model. The game may ask their version once as well if its code [only reads](compiler/Models.java) and writes to nothing but lists it has just made. A version that counts, caches or collects is asked as often as ever.

### Models on demand

The game bakes a model for every item and every state of every block before its title screen, and a player sees few of them. [Baked](support/Baked.java) takes the place of the tables that hold them. The game's own block of code that makes one entry stays as the mods left it, and it runs when somebody asks for that entry. The [passes](compiler/Models.java) find these blocks from 1.19.3 on. Older games bake on their first thread, and a mod's model code may rely on that there.

- **Files are read as before.** So a broken or missing file still shows up in the log at the start. The line about a model that cannot be baked, and the list of textures that it misses, come when that model is made.
- **Mods see the whole table.** Walking the keys makes nothing. Asking for a value, an entry or whether a key is there makes that one model. What a mod puts there stays, and what it does to all models happens to each one when it is made.
- **Threads.** Whoever asks first makes the model under one lock, because a model can ask for others. Everybody gets the same object. A model that is there is read without the lock. The game used to make its models before its own thread finishes a reload, and there mods empty the tables that their models fill. So in a world each of these finishing steps takes the lock too. If the holder waits for a thread that asks for a model, that thread goes on without the lock after five seconds. A holder that works may take two minutes, because the longest step took 7 seconds on slow cores, and 34 with too little memory.
- **Another reload** fills new tables. The old ones leave with the game's own references to them.

### First reload

[Preparation](support/Preparation.java) shares what the first reload would compute twice. It starts with the game, ends when that reload completes or fails, and nothing outlives the process.

- [Path listings](support/PackIndex.java) hold at most 48,000 names. They require the built-in archive or its verified read-only loader mount.
- Multipart predicates and [shader stages](support/Shaders.java) need the same condition and state definition, or the same compiler, source and device. Stages use up to 4 MiB and return an independent native buffer per hit. Minecraft owns module creation and disposal.
- With diagnostics enabled, one line reports listing hits and misses, and the predicates and stages reused within the reload.

### Gameplay qualification

[Palettes](compiler/Palettes.java) adds a first attempt to `pack`. [Storage](template/Storage.java) translates built-in local IDs in first-use order without expanding the whole section and declines any other storage, which leaves the original method to run. [Packing](support/Packing.java) compares references directly for up to 16 local IDs. Wider local palettes use an identity index with at most 512 short entries. Minecraft owns reads, writes, growth, copying, the concurrency detector, network and codec boundaries, and collision handling.

## Registry and gameplay proof

Use a fresh directory per proof. It runs a client without a loader.

```sh
python3 -B runtime/proof.py request.json .run-logs/vanilla-proof --java /path/to/target/bin/java
```

The proof tools name what they inspect, so the request of an obfuscated client also needs the installed version's `official` ProGuard mappings. The compiler ignores them. [Names](proof/Names.java) reads them.

Each proof compares two independent [compiles](proof/Emit.java) and runs stock and linked code with `-Xverify:all` on the target JVM. The test fixture uses a private archive copy. No installed archive is changed.

The [probe](proof/Registry.java) checks that the intended constructor ran. It compares a length-delimited transcript covering registry IDs and keys, every state and property in order, cycle and all forward and reverse transitions, missing-property errors and fallback, and cached collision boxes using raw coordinate bits. A second digest covers wall outlines, face support flags and the large and full collision shape flags. It replaces only the exact JVM identity suffix of an owner in exception text with a stable class reference. Results are comparable within a target.

The registry tests establish state construction equivalence on those fixtures. See the [delivery matrix](../docs/RUNTIME.md#m3-verification-scope) for live coverage. Sustained gameplay and launch performance have separate gates.

[Gameplay](proof/Gameplay.java) compares storage transitions, packed words, network buffers, NBT output, full-state shape bounds and paired motion queries in each JVM. An empty section and a mixed partial-block section exercise `noCollision` with and without a synthetic entity contact. The observer also compares unobstructed results with the block iterator outside suffocation-only queries. The optional `--sections` fixture contains consecutive, uncompressed named NBT compounds, each holding one saved section’s `block_states` payload. Use a trusted local fixture from a closed world. Passing it exercises the game’s codec, section and collision iterator on real block data with a deterministic block view. The default proof skips that fixture. Neither mode measures live frame or tick times.
