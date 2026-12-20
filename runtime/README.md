# Game bridge

Axial embeds `bridge.jar` in the launcher. Players need no separate download or mod. Choose Vanilla performance mode or turn off instance optimization to launch without the bridge.

## Release coverage

[releases.tsv](releases.tsv) lists all 105 stable vanilla releases in the [Mojang manifest](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json) from 1.0 through 26.4.1. Each hook applies only to the listed builds.

| First release | Behavior |
| --- | --- |
| 1.0 | Title and pause menu badge with first draw time. Hover for details. |
| 1.14 | Shorten the first loading overlay's exit and the corresponding title fade. Keep resource completion, callbacks and later reloads intact. |
| 1.14.4 | Measure registry startup. |
| 1.18 | Build block and fluid state transitions by position in the property grid. Share wall outlines and collision shapes across materials. |
| 1.18 | Size the first texture buffer from the JDK ZIP entry when its size is known. Keep Minecraft's growth loop and the original size for other streams. |
| 1.18 | Reuse a multipart selector's predicate for the same state definition through 1.21.4. |
| 1.19 | Start resource readers with 512 characters of buffering. Preserve the decoder and allow large reads to use the parser's own buffer. |
| 1.19.3 | Through 1.21.1, reuse the previous dependency list during model registration and resolve shared roots once. |
| 1.20 | Skip discarded warmup lookups for fonts composed entirely of preloaded glyph providers. A TrueType or unfamiliar provider keeps the entire font on the original path. |
| 1.20 | Decode Unihex font digits with a byte lookup. Minecraft still parses each line and reports invalid characters. |
| 1.20.5 | Reuse repeated block-face tests until registry initialization returns. |
| 1.21.2 | Reuse static collision caches when both the collision shape and the support shape are identical. |
| 1.21.5 | Resolve shared block roots once, validate parent chains in linear time and collect culled faces in six direction buckets. |
| 26.1 | Propagate colors into transparent pixels once per texel, preserving tie order. Use exact sample counts for binary alpha at the two cutout thresholds. Fractional alpha keeps the game's interpolation. |
| 26.1 | When narration is off, prepare resources while initializing native speech. |
| 26.2 | On multicore JVMs, initialize data fixer tables during native library loading. |
| 26.2 | With narration off and user properties pending, begin resource preparation before the social manager waits for the response. |

The bridge targets Java 8 bytecode. It handles LaunchWrapper and the standard application loader, and packages ASM privately to avoid conflicts with older clients. Fabric, Forge, NeoForge, Quilt, snapshots, unknown builds and custom JVM configurations keep the standard launch path.

Versions 1.16.2 through 1.19.2 rebuild block-face caches during world loading. Java 17 clients keep the original face tests because caching those tests increased peak memory on 1.20.1.

Each tab-separated row starts with the version, Java major, runtime component, main class and client SHA-1. The next field describes the drawing API, followed by title, pause, loading overlay, startup, face tests, mipmaps, resource readers, font warmup and texture reads. Two fields group the model hooks by pipeline. The first pairs model registration and multipart selectors. The second lists root discovery, parent validation and the quad builder. The gameplay binding then identifies the client, frame and tick methods, live level, player, screen, overlay and load checks. The final field pins pack enumeration and face baking.

A class entry contains its internal name and SHA-256. The startup field lists registry bootstrap, state transitions, wall generation, the main entry point and the client constructor in order. The face field lists two support tests, the shape utility and optionally the state class that initializes collision caches. Obfuscated targets also specify the empty world, block position, world interface and voxel shape classes. The font entry names the manager, provider interface, optional conditional wrapper and classes whose glyph lookups have no side effects. The second such provider, Unihex, also carries its class digest. A dash disables an optional hook or wrapper. Trailing entries can be omitted.

## Talking to the game

Use [Minecraft.current()](src/Minecraft.java) from bridge code. It returns the active client or `null` if no supported profile was selected. Its version, Java generation and immutable timing snapshots use the same names across releases. A zero timing means the milestone has not been observed. [Menu](src/Menu.java) draws through `Minecraft.Canvas` on the render thread. [Drawing](src/Drawing.java) selects a compiled adapter once and clears the borrowed screen, graphics and font after each callback, including on failure. The 16 LaunchWrapper releases use method handles because their classes live in an isolated loader.

For a normal launch the first title draw emits one `Axial/1 title` line with elapsed milliseconds since agent entry, registry milliseconds and skipped checks. [The launcher](../core/app/src/launch/integration.rs) accepts only numeric observations from a session launched with the bridge. It records process elapsed time separately. A title can draw under an overlay, and Quick Play can enter a world without drawing a title. This event has no authority over readiness, session outcomes or recovery.

Quick Play uses the target switches advertised by the installed version. It works independently of the bridge. The launcher checks the selected world's `level.dat` revision again before spawn. Ordinary Play supplies no destination.

[Gameplay](src/Gameplay.java) reports world entry after two consecutive client frames with a level, a player and no overlay or menu. The frame observer then unlinks itself. Ordinary launches install no client tick hook and allocate no timing buffers. A missing binding leaves that milestone unreported.

For diagnostic sessions only, start the launcher with `AXIAL_GAMEPLAY_DIAGNOSTICS=1`. The bridge also collects 200 frame intervals and 100 client ticks, excluding menu and pause gaps. The launcher accepts each observation once. These timings describe client cadence. The [independent gameplay probe](../acceptance/bench/README.md) measures integrated server ticks and movement separately.

## Disposable preparation data

For managed vanilla 26.x, the [session owner](../core/app/src/launch/preparation.rs) can provide a one-use loopback connection with a random launch ticket. The owner selects the verified client digest. The game has no database access or command channel. Only a length-prefixed byte buffer travels in each direction. The session actor cancels the exchange at process settlement or after 90 seconds. Insufficient scratch, pressure, a missing binding or unavailable transport leaves the normal startup path available.

[Preparation](src/Preparation.java) reads asynchronously. Only work starting after a successful read can use the cache. An empty snapshot starts a cold collection. Capture ends at the first menu or world. Unchanged snapshots skip publication. The launcher retains four snapshots of at most 6 MiB each inside the bounded profile cache. Each has a SHA-256 checksum, a format revision, independently tagged entry schemas, and limits on expanded size and entry count.

| Input | Reusable result | Conditions |
|---|---|---|
| Client archive and asset root | Ordered relative paths | Only the game class's own JDK ZIP filesystem |
| Client archive and model path | Parsed cuboids, rotations, lighting, item transforms, parent and texture dependencies | Bundled definitions matching the pinned layouts, up to 64 elements, 32 slots and 64 KiB per model |
| Unihex stream | Compact glyph rows | Valid, complete entries with supported widths and one scratch owner |
| Width, pixel count and visibility mask | Nearest visible source per transparent pixel | Two bytes per source index. Colors come from the current sprite |
| Corner order on an axis-aligned rectangle | Face direction and vertex permutation | No element rotation, bounded coordinates and nondegenerate edges. Apply the result to the current vectors and UVs together |

Reconstruction uses the game's own types. The cache contains no JVM serialization, arbitrary class names, native handles, live atlas coordinates or mutable gameplay state. Extra packs always use their own enumeration. Overrides bypass the bundled model cache. Texture masks and glyph data must match by content before reuse. An unsupported model uses the original reader. Modloaders and custom runtime selections retain their own startup paths.

The model decoder uses a closed set of [cuboid layouts](src/Cuboids.java). It reconstructs rotations through Minecraft's constructors and preserves shared identity transforms. A hit returns the decoded model directly in the game's existing task. A miss or invalid recipe keeps the original parser and reader lifetime. [Winding](src/Winding.java) learns each corner order from the original baker. Geometry outside its bounds still uses the original face calculation and reorder methods.

For isolated JVM measurements, enable `-Daxial.profilePreparation=true` alongside the bridge and a preparation exchange. Each section reports hit count, cumulative hit microseconds, miss count and cumulative miss microseconds. The transfer row reports receive and encode microseconds. Parallel intervals overlap and instrumentation itself adds work. Use separate uninstrumented launches to measure elapsed time.

## Registry construction

[Registry](src/Registry.java) binds the game methods used during bootstrap. [States](src/States.java) treats possible states as a grid with the last property changing fastest. For example, with three values of the last property, changing the preceding property by one step moves three slots. Each line through the grid gives all destinations for one property. This avoids copying, hashing and searching for a new tuple for every change.

Through 1.21.11, [Neighbors](src/Neighbors.java) checks the game's complete tuple order before using the grid. Through 1.21.1 it copies an empty Guava table with shared key indices and fills each state's own cells. Later versions use the game's identity maps with shared transition rows. On 26.x the bridge checks each property's index order before calling the game's factory and initializer. Unsupported layouts and products above 65,536 states take the original path. Gameplay still uses Minecraft's own state lookups.

[Support](src/Support.java) shares the pinned wall generators' results by height, post and side values. Each material keeps its own state bindings. Static collision caches on 1.21.2 and later contain the collision shape, two properties of that shape and 18 face flags. The bridge requires both shape identities to match and keeps at most 2,048 pairs. Dynamic shapes, offsets and cache rebuilds keep the game's original checks. Earlier caches also depend on lighting and occlusion, so those versions keep separate caches. All temporary indices belong to the bootstrap thread and are released when bootstrap returns.

## Startup order

[Loading](src/Loading.java) changes two independent parts of startup. [Startup](src/Startup.java) starts one short-lived worker to initialize the Java data fixer tables. The main thread loads native libraries and joins the worker even if loading fails. A failed native load takes precedence. The original pre-bootstrap handler receives any table initialization error. Minecraft still calls its own optimizer with the original type set. A single processor or an unavailable worker leaves the work on the original thread.

[InitialReload](src/InitialReload.java) uses the constructor's existing texture registrations, pack selection, reload tracker and executors. With narration off, it starts preparation before constructing the narrator. With narration on, the original status check and any accessibility prompt run before opening packs. Both paths initialize speech on the main thread and join the same loading screen and completion code. Later pack reloads keep their original schedule.

On 26.2 and later, if the user properties future is still pending with narration off, the social manager can wait while the first reload runs. The original constructor and friend-list checks still run on the render thread before reporting and screen setup. The game retains its own response, error handling and permissions. An already completed request or enabled narration keeps the original social setup order.

Measure from process start to resource completion and an interactive menu. Moving preparation earlier can lengthen the interval inside the reload while reducing total startup time. Compare later pack reloads separately to isolate resource processing.

## Model loading

[Baking](src/Baking.java) adapts the two pipelines. [Models](src/Models.java) uses object identity within a single traversal. A repeated root still gets every state binding. Equal but distinct roots are resolved independently. The older bakery drops its one-entry dependency cache before construction returns.

On newer releases Minecraft discovers each parent before validation. [Baking](src/Baking.java) binds the two fields in the [Java traversal](src/Parent.java) to the verified model wrapper and places that code directly in Minecraft's validator. The resulting loop reads and writes fields directly. It walks the pending list backwards, following any unresolved chain until it reaches a valid ancestor or an already visited node. A cycle and its dependents stay invalid. Minecraft still handles missing parents, emits diagnostics and publishes the original model objects in its own order. Weighted selection and mutable baked state stay with the game.

[Faces](src/Faces.java) holds only a builder's temporary lists. Minecraft assembles the immutable result in its original direction order. The bridge adds no work to drawing frames or ticking worlds.

## Compile menu bindings

[Client](compiler/Client.java) verifies each archive and the existing title and pause class pins. [Screens](compiler/Screens.java) finds the shared render method, drawing primitives, font, pause visibility and title return count. [Canvas](compiler/Canvas.java) emits direct calls for standard loaders, sharing identical adapters across releases. Static text methods and integer return values are recorded in the reviewed drawing field. The compiler stays out of the shipped jar.

To rederive those fields, supply one `<version>.jar` per reviewed row. These archives are build inputs only. A missing, changed or ambiguous input fails the check. Adding a row still requires independent client and class pins, review of other capabilities and verification on the matching JVM. The official catalog remains independent of this table.

```sh
python3 runtime/build.py "$ASM" "$ASM_TREE" --clients "$CLIENTS" --check
```

Omit `--check` to regenerate the table and jar together after review. Ordinary builds below use the checked-in table and need no client downloads. The [runtime decision](../docs/RUNTIME.md) describes how the compiler will replace the bridge.

## Build

Use JDK 21 with [ASM](https://repo.maven.apache.org/maven2/org/ow2/asm/asm/9.9.1/asm-9.9.1.jar) and [ASM Tree](https://repo.maven.apache.org/maven2/org/ow2/asm/asm-tree/9.9.1/asm-tree-9.9.1.jar) 9.9.1. The build checks both digests, packages the ASM license, runs the agent tests and writes a deterministic jar. CI compares the full result with the committed artifact.

```sh
python3 runtime/build.py /path/to/asm-9.9.1.jar /path/to/asm-tree-9.9.1.jar
python3 runtime/build.py /path/to/asm-9.9.1.jar /path/to/asm-tree-9.9.1.jar --check
```

## Verifying a client

Run in a disposable directory. Set `BRIDGE` to the absolute path of this directory, `CLIENT` to the installed client and library classpath, and `VERSION` to the exact release ID. Compile the verifier with JDK 21 and use the matching managed runtime for `java`. These commands use the Unix classpath separator.

```sh
javac --release 8 -proc:none -cp "$BRIDGE/bridge.jar" -d checks "$BRIDGE/test/Verify.java"
printf 'Premain-Class: axial.Verify\n' > verifier.mf
jar cfm verifier.jar verifier.mf -C checks axial
java -Xverify:all "-javaagent:$BRIDGE/bridge.jar=$VERSION" -javaagent:verifier.jar \
    -cp "verifier.jar:$CLIENT" axial.Verify
```

The second agent checks every expected transformation, forces JVM verification, resolves menu and font bindings and exercises the resource reader with multibyte text, long lines and reset. On 26.x the verifier also parses every bundled model, round-trips it through the cache and compares the reconstructed value with Minecraft's parser. For the registry comparison use 1.21.1 on Java 21 or 26.1.2 on Java 25.

```sh
javac -proc:none -d checks "$BRIDGE/test/Registry.java"
java -cp "checks:$CLIENT" axial.test.Registry "$VERSION"
java "-javaagent:$BRIDGE/bridge.jar=$VERSION" -cp "checks:$CLIENT" axial.test.Registry "$VERSION" enhanced
```

Compare the state counts, face counts and SHA-256 digests. For 26.x, compile `test/Transitions.java`, `test/Walls.java` and `test/Registry.java` together with the matching JDK and `-cp "$CLIENT"`. Run `axial.test.Transitions` in place of `axial.test.Registry` in both commands. The three digests cover support flags, static collision boxes and flags, ordered wall geometry and every legal block and fluid transition. The final cache count should fall while the digests stay identical.

Also compile `test/Atlas.java` with `-cp "$CLIENT"` and run `axial.test.Atlas` both ways. It checks source colors against the game's unmodified color fill. Compare every mip level through the reported pixel count and digest.

Before enabling a new target, check the installed client digest, verify each transformed class with the matching JVM, and test the title and pause menus in a real client. Hover over the Axial badge to inspect the first menu draw since agent startup, the registry interval within it and the number of skipped face checks. The first draw can occur behind the loading screen. Measure process start to an interactive menu separately.
