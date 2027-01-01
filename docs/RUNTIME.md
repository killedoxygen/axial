# How launching works

Axial contains a compiler that rewrites parts of Minecraft so that it starts faster. It runs on the player's computer, in the background after an install or a change of mods, and reads the installed files. Axial contains nothing of Mojang's code. Builds made on a developer's computer leave the compiler out unless asked. [runtime/README.md](../runtime/README.md) describes how it is built and how it works inside.

- **Without a loader** the compiler writes a changed copy of the client beside the installation, which stays as Mojang signed it. The [delivery](../runtime/README.md#delivery) checks that copy and its inputs again right before the start.
- **With a loader** the installed loader runs once ahead of Play, with every mod, and Axial keeps the classes that it made. The compiler changes [those classes](../runtime/README.md#changes-after-the-mods). Code that a mod changed is left alone, except for edits that only concern one call. This is called [linking](#linking-ahead-of-play). Nothing is written to the player's `mods` folder.

Each change is a capability of its own. The compiler finds its place by the structure of the code and never by a version number or an obfuscated name. If a place is missing or ambiguous, only that capability and those that need it are left out.

## When the original command runs

- **`Optimize automatically` is off.** The game then also runs without the changes below.
- **The release needs a Java older than 21.** [Only releases for Java 21 and later](../core/app/src/launch/coordinator.rs) get a prepared start for now. The compiler can prepare older ones too, but on Windows plain 1.12.2, Forge 1.16.5 with 8 mods, plain 1.20.1 and Fabric 1.20.1 with 42 mods then drew fewer or longer pictures in a world.
- **The player chose a Java or added Java arguments.**
- **Nothing is prepared yet, or something has changed since.** The start doesn't wait. Preparation follows once no game runs. A new Minecraft release can be played at once, whether the compiler knows it or not.
- **The prepared game failed.** See [failures](#when-a-linked-class-is-not-used).

The launch report names which of the two ran, and why.

## What the compiler changes

These are the releases on which each capability finds its code, out of 105 from 1.0 to 26.4.1. Which of them get a prepared start is a separate question.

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

The JDK doesn't accept the signatures of 26 releases, 1.0 to 1.7.5 and 1.7.7 to 1.7.9, so there is no changed copy of them.

What can be noticed:

- A stack trace has one more frame for each lambda.
- A resource pack that replaces the shader for sprite animations no longer changes still sprites on 1.21.11 and later. Sprites and pictures from packs are not affected.

### Tried and dropped

- **Storing parsed models** was slower than parsing on Java 8 and saved 19–25 ms of processor time on later clients. Storing fonts, pixel masks, culled faces and face winding saved 11 ms or less each.
- **Replacing block reads and collisions** made the slowest server ticks longer on Fabric with 13 mods.
- **`Bootstrap` beside the creation of the window.** Both write the same static fields.
- **JNA beside LWJGL.** If LWJGL fails to load, its crash report reaches JNA, and two initializers wait for each other. So JNA starts first.
- **Log4j at the entry point** on 1.8.9 and 1.12.2. The game needs its first logger almost at once, so 1.8.9 became 40 ms slower.
- **Training runs and starting the game ahead of Play.** The first Play has to be fast, without a hidden start before it.
- **Lists of known mods, and a Java agent in Play.** What a mod does is read from its code.

### Window bridge on macOS

The 31 releases from 1.19 to 26.4.1 set the window icon or the window menu through `java-objc-bridge` 1.1, which extracts and loads a native library at its first use. `Startup.bridge` runs only the initializer of `ca.weblite.objc.RuntimeUtils` on another thread. That is safe for these reasons:

- **It waits for nothing.** Once JNA and `ca.weblite.objc.Runtime` have started, `Overlap.isolated` finds that it starts no other initializer, reads only final fields, writes no field outside its own class and reaches no class of the game, also when it fails.
- **It sends nothing to AppKit.** All 31 releases use the archive with the SHA-256 `77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332`. Its library has no static initializer, no Objective-C `+load` and no `JNI_OnLoad`. Its setup stores the JVM pointer and calls `NSSetUncaughtExceptionHandler`. No other archive is accepted.
- **It ends as before.** AppKit replaces that handler when it creates the application, so the setup runs again on the entry thread where the game first uses the library. A failure appears there with its original error.

## Linking ahead of Play

A loader reads, remaps and transforms every class of the game at each Play and makes the same classes each time. Axial lets the installed loader do this once, in the background.

1. **Link.** The [launcher](../core/app/src/launch/linking.rs) runs the original command in a private copy of the game folder with one [changed loader archive](../runtime/compiler/Loaders.java). The loader finds its mods, starts Mixin and stops where it would enter the game. [Link](../runtime/load/Link.java) gives every class in every archive to the loader's own transformers and records the bytes that they return. It defines no game class, opens no window and names no account.
2. **Table.** [Linked](../runtime/compiler/Linked.java) turns that record into one mapped file and adds the lambda classes. [Table](../runtime/load/Table.java) serves it in the same changed loader. A class without an entry takes the loader's own path. The table also keeps what a loader otherwise [learns](../runtime/load/Learned.java) from the same files at each start: the packages of each archive and the annotations of each mod on Forge and NeoForge, what their core mod scripts and access files change, and the settings, names and patches that Fabric and Quilt read. An archive only [opens](../runtime/load/Unions.java) once something in it is needed. From Forge and NeoForge 1.17 on, the table also keeps Java's own answer to [which module reads which](../runtime/load/Modules.java). Every mod is a module that reads all others, and Java follows that for each pair of them. Building the layer from that answer writes final fields of Java, which Java 26 begins to refuse. There Java works the graph out itself, and only the gain is gone.
3. **Class image.** For Java 17 and later, the game's own VM writes a static class archive for the finished classes, the libraries and the platform. The list comes from class files alone. It leaves out what this Java can't load, together with everything that builds on it, because the VM ends at the first class that names such a one: a class for a newer Java, one whose parent is missing, or one that implements what is a class in this version of a library. Vanilla gets such an image as well. It is mapped at one fixed address, which took 261 MB off the memory of Fabric 26.4.1, because the VM otherwise copies the image to a random address. The VM also ignores an image that was made for another object layout, so ZGC and 32 GB of memory or more get their own, and one whose archives carry another time, so a replaced archive leads to a new image. Java 17 on Windows [refuses](https://github.com/openjdk/jdk17u/blob/master/src/hotspot/share/cds/classListParser.cpp) every list that names a class of another loader. A [second run](../runtime/load/Image.java) loads them there, without running any, and writes them on top of the first image. That one only holds what Java's own loader has, because the VM otherwise refuses to add to it as soon as the [entry point](../runtime/start/axial/start/Main.java) is among the classes of Java itself. Up to Java 21 the VM looks for a module, and for the archive of a class on the class path, under an address instead of a path. In that address Java 17 [leaves](https://github.com/openjdk/jdk17u/blob/master/src/hotspot/share/classfile/classLoader.cpp) a space as `%20`, as in the usual folder on macOS. There the image leaves the modules out, which costs little, because the classes of the game, the loader and the mods come from elsewhere. For the class path, [Origins](../runtime/compiler/Origins.java) gives the same archives plain addresses during that one run, so vanilla keeps its classes.
4. **Play.** [Admission](../core/app/src/launch/linking.rs) checks the instance, mods, installation, compiler, arguments and settings, and the revisions of all files. Any difference starts the original command. Right before the game starts, the process owner checks the code files and compares the mods once more. Sounds and textures are most of the files, and they are checked once per Play.
5. **Loading.** The game runs most of its loading code once. Java's thorough compiler took half of the processor time of a slow computer there and was rarely done in time to help. [The entry point that Axial puts first](../runtime/start/axial/start/Main.java) keeps it back until no new classes arrive or a world starts. With 13 mods this halves the processor time and starts the game 12 % sooner. A game with more than 40,000 classes gets it back early, because it loads for so long that thorough code pays off meanwhile: a pack with 268 mods took 26 s without it and 21 s with it. Java 8 starts without the entry point, which made none of its games faster. The entry point is one of Java's own classes, so the class path stays the one of the game. As Java starts, the launcher reads the prepared files ahead, because a cold start otherwise waits for each part of them.
6. **Beside the first thread.** The table also knows the [order](../runtime/compiler/ClassOrder.java) in which the game reaches its classes, so [two threads](../runtime/load/Ahead.java) load them ahead without running any. Mods run code where a class takes the loader's own path, so these threads never go there: a class that needs such a one waits for the game to ask. Forge up to 1.12.2 goes without them: its mods add Mixin configs and transformers after the game began, and its loader takes one class at a time. Without a loader, the first reload gives the models and the images that they need [priority](../runtime/support/Order.java) and finishes texts, sounds, fonts and shaders before all others are ready, which saves 0.6 s of 5.8 s on slow cores. With a loader it keeps the order of the game, because mods rely on it: Tinkers' Construct reads the pictures of its modifiers at the start, long before the first model gets its faces. Idle threads [bake the faces](../runtime/support/Quads.java) of the game's own models ahead of the thread that owns them. None of these threads [ends](../runtime/load/Threads.java) in the first ten minutes, nor the one that keeps the compiler back. LWJGL 3 before 3.4 brings the game down on Windows when any thread ends while its library loads. In the first reload the mods of Forge and NeoForge [set themselves up](../runtime/support/Setup.java) one after another, because two of them writing to the same plain table of the game could end a start. Forge also [creates](../runtime/compiler/Library.java) them one after another for the same reason, which costs 0.15 s of 8.9 s with 12 mods on slow cores and 0.9 s of 40 s with 39. NeoForge already lets a mod wait there for those that it depends on. The game reads the files of its models meanwhile, but makes the models only once all mods are set up, because some models ask their mod for what it sets up there.

A change of mods links again.

### When a linked class is not used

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

### Test starts

The [search for a broken mod](../core/app/src/faults/search.rs) starts private copies of the game with some of its mods, each of them once. Linking such a set first would take longer than the start.

- **Classes of another set.** A [test start](../core/app/src/launch/bench.rs) reads the table that shares the most mods with it. `axial.others` names a file with every class that a differing mod brings or changes. The loader makes those itself. When Mixin has chosen, [Decisions](../runtime/load/Decisions.java) compares its choices target by target instead of as a whole, and every target with another choice joins them. If the table knew mods that are not there, a class without an archive takes the loader's own path as well, which ends as if the table had never had it. Java works out the modules of such a set itself.
- **Small starts first.** The time of a start grows with its mods. In a large pack the mod that the crash points at starts first with only what it needs. If it fails there in the same way, that is the answer. The start without it follows and still has to prove it.
- **Trust.** A new failure that only a start with linked classes shows does not count until one without them shows it too. If the failure names a mod, a small start is enough. If it was theirs, the search goes on without them.
- **Companion.** An [agent](../runtime/libraries/Trial.java) hides the window, reports a call that ends the game with its stack, and writes one empty line for every picture that the game draws. For this, the class image leaves out the two classes that open windows (`GLFW` and `SDLVideo`), which costs 1–2 ms in a normal Play.
- **Short lives.** Starts with fewer than 100 mods run with the first compiler only (`-XX:TieredStopAtLevel=1`), which made them 6–20 % faster. A large pack needs the second one: Java orders its modules in a loop that took 8 s without it and 2 s with it (268 mods).

### Costs

- A linked instance takes 350–600 MB, most of it the class image. The 268-mod pack takes 1.1 GB. All tables and images together may use 8 GB, and the launches played last keep theirs. Linking needs 3 GB of free space.
- Preparation takes 15–40 s of background work, and 40 s for the large pack. Linking that pack again after a change took 16 s. Preparation stops when a game starts or an install needs the disk, and the application quits within 0.3 s meanwhile.
- The first Play after a new image reads it from disk, which takes 200–250 ms longer.
- With an image, Java holds so little class data outside it that a game first reaches the usual limit in the world. The collection there made the longest frame of Forge 1.16.5 on new land 252 ms instead of 151 ms. A start with an image therefore gets a limit of 256 MB, which takes no memory, and the frame takes 148 ms.
- Prepared files leave once no instance uses them: after its deletion, after a change of its mods, or with a new compiler. The owner of the work ahead of Play removes them between two preparations. Files that a launch or running game names stay for a later pass, and Play never waits for this.

## Repairs for every launch

These apply with and without optimization.

- **Forge before 1.6** downloads [libraries](../core/minecraft/src/loaders/game_libraries.rs) at its first start, from servers that are gone or slow. Axial installs them.
- **Forge 1.6.4, 1.7.2 and 1.16.1–1.16.4** broke with current updates of Java 8: the signature of the game archive, the order of the tweakers and a changed constructor. The last ones get ModLauncher 8.1.3, in which Forge fixed this itself. For 1.7 Axial adds a [small tweaker](../runtime/libraries/Tweaks.java).

## Native Java

Every version runs on a native Java on Apple Silicon, without Rosetta.

- **Java 8** comes from [Azul Zulu](../core/minecraft/src/runtime/zulu.rs) on every system, as one pinned release with a digest for each of the six packages. Mojang has no Java 8 for Apple Silicon and stopped at an old update elsewhere. Amazon Corretto's Java 8 stops compiling code on Apple Silicon after a while, in 12 of 12 starts of 1.12.2, which leaves the game to the interpreter. From 1.13 a prepared client on Java 8 would [start with more memory](../core/app/src/launch/plan.rs), 1,024 MB and a fifth of what its maximum has above that. Java 8 only takes more while cleaning costs a tenth of the time, which doesn't happen during a fast start. With the usual 512 MB it then marked the whole heap again and again in the world, which cost 11 to 14 % of the pictures on Windows.
- **Java 17** replaces Java 16 on Apple Silicon for 1.17, because Mojang has no native Java 16.
- **A newer Java for 1.13–1.17.1.** It belongs to a prepared start, which these releases don't get for now. Vanilla then runs on Java 17 with managed settings, on [every system](../core/app/src/launch/newer.rs), because a class image needs it. With mods, only 1.17 and 1.17.1 do, on Fabric, Quilt and the Forge builds that support it. Their mods are [checked](../runtime/compiler/Newer.java) once in the background for anything that Java 17 no longer has. Until then, and after a failed start, the game uses the Java of its release.
- **Libraries.** Mojang publishes no arm64 libraries before 1.19. The [replacements](../core/minecraft/src/launch/replacements.rs) name LWJGL 2.9.4 or 3.3.1, JNA 5.12.1 and the matching controller library instead. Five small archives that nobody publishes [come with Axial](../runtime/libraries/README.md).
- A Java that the player picked for another processor is refused with an explanation.
- A mod that brings its own Intel library cannot load it in a native process.

## Measurements

Releases for a Java older than 21 [start with the original command](#when-the-original-command-runs) for now. Their times are from before that decision. “On” and “off” refer to `Optimize automatically`.

### On a Mac

These are release builds on an M4. Times run from the request to the last texture atlas of the title screen. The first Play is the very first one of a new instance, and the later ones are the median of four.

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

The first Play of ten more NeoForge versions from 1.20.2 to 26.3 took 2.9–3.6 s, and that of 19 more Forge versions from 1.17.1 to 26.3 took 3.2–5.7 s.

From the request until the player joined: vanilla 26.4.1 3.3 s instead of 7.9 s, Fabric 1.21.1 with mods 6.7 s instead of 10.1 s, NeoForge 1.21.1 with mods 7.7 s instead of 10.8 s, Forge 1.20.1 with mods 13.0 s instead of 15.5 s.

### Windows and Linux

These are release builds of 24 December 2026 on GitHub's hosted x64 machines: 2 cores with 4 threads, 16 GB, graphics in software. Times run from the start of Java to the last texture atlas, as medians of six starts, with the processor time of the game in brackets. Both kinds took turns on the same machine. The machines differ in speed, and the three slowest had Forge and NeoForge on Windows, so only times in the same row and on the same system compare.

| Installation | Windows: optimization off | On | Linux: optimization off | On |
| --- | --- | --- | --- | --- |
| Vanilla 1.20.1 | 6.8 s (20) | 2.4 s (5) | 6.5 s (20) | 2.2 s (5) |
| Vanilla 26.4.1 | 8.4 s (25) | 2.7 s (7) | 8.8 s (26) | 2.8 s (8) |
| Fabric 1.21.1, 13 mods | 15.1 s (46) | 4.5 s (9) | 9.6 s (30) | 3.2 s (6) |
| NeoForge 1.21.1, 12 mods | 25.4 s (81) | 8.6 s (18) | 10.0 s (33) | 3.2 s (6) |
| Forge 1.20.1, 12 mods | 25.5 s (80) | 8.6 s (18) | 13.0 s (44) | 4.0 s (8) |
| Forge 1.16.5, 8 mods | 26.5 s (99) | 9.3 s (19) | 16.0 s (59) | 4.9 s (10) |

The first Play of each new installation was as fast as the next one. No machine with a hard disk was measured.

Minecraft 26.4.1 asks for an sRGB screen format, which the software graphics of these machines offer to X11 only through EGL. It ran there with `SDL_VIDEO_FORCE_EGL=1`, and also on Wayland, both with the libraries that Axial installs.

The build of the next day was faster again. These are medians of eight starts, measured in the same way:

| Windows, optimization on | 24 December | 25 December | Processor time |
| --- | --- | --- | --- |
| Forge 1.16.5, 8 mods (EPYC 9V45) | 4.9 s | 2.7 s | 8.5 → 5.3 s |
| Forge 1.18.2, 11 mods (EPYC 9V45) | 6.9 s | 3.2 s | 13.4 → 6.9 s |
| Fabric 1.21.1, 13 mods (EPYC 9V74) | 4.5 s | 3.3 s | 8.2 → 8.9 s |
| Forge 1.20.1, 12 mods (EPYC 7763) | 8.1 s | 5.0 s | 15.2 → 13.9 s |
| NeoForge 1.21.1, 12 mods (EPYC 7763) | 7.1 s | 5.8 s | 13.8 → 16.1 s |

### A folder with a space

The usual folder on macOS is `~/Library/Application Support`, while the M4 times above come from a folder without a space. These were measured in a folder of that name. The first Play is a single start, the later ones are medians of four, and those without optimization medians of three.

| Installation | First Play | Later Plays | Optimization off |
| --- | --- | --- | --- |
| Vanilla 1.16.5 | 2.1 s | 1.7 s | 5.3 s |
| Vanilla 1.20.1 | 2.4 s | 2.1 s | 3.9 s |
| Vanilla 26.4.1 | 4.8 s | 2.3 s | 5.0 s |
| Fabric 1.21.1, mods | 2.9 s | 2.9 s | 5.4 s |
| Forge 1.20.1, mods | 4.6 s | 3.8 s | 6.4 s |
| NeoForge 1.21.1, mods | 3.6 s | 3.4 s | 6.1 s |

## Open points

- **The first seconds in a world.** An earlier compiler (`8f0381b0`) had slightly longer frames there on 26.4.1: in eight of ten runs, by a median of 1.41 ms in the slowest hundredth. The cause is not known.
- **Large packs.** The 268-mod NeoForge pack still takes 21 s. What remains is serial work: block models, setup events of the mods, repeated work of the loader and log filters.
- **Forge 1.14.3** can't be installed.
- **Minecraft 26.4.1** waits for Mojang's account server inside its constructor, between 0.1 and 1.3 s.
- **Quilt Loader** needs about 1.5 s for its own scan before the first class.
- **Letters outside ASCII on Windows.** For a user or folder name such as `Größe`, Java 17 and 21 misread the address of each archive, so the image of vanilla before 26.1 holds only the platform. Loaders keep their table and are not affected.
- **Not tested:** Intel Macs, computers with a hard disk, and a real mouse on 1.0–1.5.2.

## Release gates

Compare with the original game, with the same Java settings, packs, hardware and input.

- **Launch:** less than 3 s from Play to the title screen, 2 s where possible, on every version and loader and from the first Play. Report cold starts and the time for the preparation separately. Shorter animations and work that only moves into the game don't count.
- **Gameplay:** no regression in frames, server ticks, processor time or memory, on slow and fast computers, in real worlds and while travelling. A faster start never makes up for a worse game. Every change to gameplay code must show a measured gain.
- **Correctness:** the same registry IDs, state transitions, shapes and resources, also with packs and after a failed reload. The original game opens the saved worlds. Mods and signed files stay as they were. See the [benchmarks](../acceptance/bench/README.md).
