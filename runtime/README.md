# Game bridge

Axial embeds `bridge.jar` in the launcher. Players need no separate download or mod. Choose Vanilla performance mode or turn off instance optimization to launch without the bridge.

## Release coverage

[releases.tsv](releases.tsv) lists all 105 stable vanilla releases in the [Mojang manifest](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json) from 1.0 through 26.4.1. Each hook applies only to the listed builds.

| First release | Behavior |
| --- | --- |
| 1.0 | Title and pause menu badge with first draw time. Hover for details. |
| 1.14 | Shorten the first loading overlay's exit and the corresponding title fade. Keep resource completion, callbacks and later reloads intact. |
| 1.14.4 | Measure registry startup. |
| 1.18 | Size the first texture buffer from the JDK ZIP entry when its size is known. Keep Minecraft's growth loop and the original size for other streams. |
| 1.18 | Reuse a multipart selector's predicate for the same state definition through 1.21.4. |
| 1.19 | Start resource readers with 512 characters of buffering. Preserve the decoder and allow large reads to use the parser's own buffer. |
| 1.19.3 | Through 1.21.1, reuse the previous dependency list during model registration and resolve shared roots once. |
| 1.20 | Skip discarded warmup lookups for fonts composed entirely of preloaded glyph providers. A TrueType or unfamiliar provider keeps the entire font on the original path. |
| 1.20 | Decode Unihex font digits with a byte lookup. Minecraft still parses each line and reports invalid characters. |
| 1.20.5 | Reuse repeated block-face tests until registry initialization returns. |
| 1.21.5 | Resolve shared block roots once, validate parent chains in linear time and collect culled faces in six direction buckets. |
| 26.1 | Build each wall outline and collision shape once per combination of properties during registry initialization. |
| 26.1 | Propagate colors into transparent pixels once per texel, preserving tie order. Use exact sample counts for binary alpha at the two cutout thresholds. Fractional alpha keeps the game's interpolation. |
| 26.1 | When narration is off, prepare resources while initializing native speech. |
| 26.2 | On multicore JVMs, initialize data fixer tables during native library loading. |

The bridge targets Java 8 bytecode. It handles LaunchWrapper and the standard application loader, and packages ASM privately to avoid conflicts with older clients. Fabric, Forge, NeoForge, Quilt, snapshots, unknown builds and custom JVM configurations keep the standard launch path.

Versions 1.16.2 through 1.19.2 rebuild block-face caches during world loading. Java 17 clients that build them during startup also keep the original code because the optimization increased peak memory in the 1.20.1 launch tests.

Each tab-separated row starts with the version, Java major, runtime component, main class and client SHA-1. The next field describes the drawing API, followed by title, pause, loading overlay, startup, face tests, mipmaps, resource readers, font warmup and texture reads. The last two fields group the model hooks by pipeline. The first pairs model registration and multipart selectors. The second lists root discovery, parent validation and the quad builder.

A class entry contains its internal name and SHA-256. Extra comma-separated values identify the title return count, the overlay fade flag, and the target shape class. The startup field lists registry bootstrap, wall generation, the main entry point and the client constructor in order. Trailing entries can be omitted. The font entry names the manager, provider interface, optional conditional wrapper and classes whose glyph lookups have no side effects. The second such provider, Unihex, also carries its class digest. A dash disables an optional hook or wrapper.

The pinned wall generator uses post height, side height and state properties. It produces the same geometry for different wall materials. [Support](src/Support.java) reuses the game's shapes only while building the registry, with independent tables for outlines and collisions. The bridge drops both tables when bootstrap returns. The blocks retain their own state lookups and can refer to the same geometry during play.

## Startup order

[Loading](src/Loading.java) changes two independent parts of startup. [Startup](src/Startup.java) starts one short-lived worker to initialize the Java data fixer tables. The main thread loads native libraries and joins the worker even if loading fails. A failed native load takes precedence. The original pre-bootstrap handler receives any table initialization error. Minecraft still calls its own optimizer with the original type set. A single processor or an unavailable worker leaves the work on the original thread.

[InitialReload](src/InitialReload.java) uses the constructor's existing texture registrations, pack selection, reload tracker and executors. With narration off, it starts preparation before constructing the narrator. With narration on, the original status check and any accessibility prompt run before opening packs. Both paths initialize speech on the main thread and join the same loading screen and completion code. Later pack reloads keep their original schedule.

Measure from process start to resource completion and an interactive menu. Moving preparation earlier can lengthen the interval inside the reload while reducing total startup time. Compare later pack reloads separately to isolate resource processing.

## Model loading

[Baking](src/Baking.java) adapts the two pipelines. [Models](src/Models.java) uses object identity within a single traversal. A repeated root still gets every state binding. Equal but distinct roots are resolved independently. The older bakery drops its one-entry dependency cache before construction returns.

On newer releases Minecraft discovers each parent before validation. [Baking](src/Baking.java) binds the two fields in the [Java traversal](src/Parent.java) to the verified model wrapper and places that code directly in Minecraft's validator. The resulting loop reads and writes fields directly. It walks the pending list backwards, following any unresolved chain until it reaches a valid ancestor or an already visited node. A cycle and its dependents stay invalid. Minecraft still handles missing parents, emits diagnostics and publishes the original model objects in its own order. Weighted selection and mutable baked state stay with the game.

[Faces](src/Faces.java) holds only a builder's temporary lists. Minecraft assembles the immutable result in its original direction order. The bridge adds no work to drawing frames or ticking worlds.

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

The second agent checks every expected transformation, forces JVM verification, resolves menu and font bindings and exercises the resource reader with multibyte text, long lines and reset. For the registry comparison use 1.21.1 on Java 21 or 26.1.2 on Java 25.

```sh
javac -proc:none -d checks "$BRIDGE/test/Registry.java"
java -cp "checks:$CLIENT" axial.test.Registry "$VERSION"
java "-javaagent:$BRIDGE/bridge.jar=$VERSION" -cp "checks:$CLIENT" axial.test.Registry "$VERSION" enhanced
```

Compare the state counts, face counts and SHA-256 digests. For 26.x, compile `test/Walls.java` alongside `test/Registry.java` with the matching JDK and `-cp "$CLIENT"`. Run `axial.test.Walls` in place of `axial.test.Registry` in both commands to compare the ordered boxes of each wall outline, collision shape and directional face. Also compile `test/Atlas.java` with `-cp "$CLIENT"` and run `axial.test.Atlas` both ways. It checks source colors against the game's unmodified color fill. Compare every mip level through the reported pixel count and digest.

Before enabling a new target, check the installed client digest, verify each transformed class with the matching JVM, and test the title and pause menus in a real client. Hover over the Axial badge to inspect the first menu draw since agent startup, the registry interval within it and the number of skipped face checks. The first draw can occur behind the loading screen. Measure process start to an interactive menu separately.
