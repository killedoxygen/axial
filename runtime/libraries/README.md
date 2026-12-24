# Libraries that Axial brings along

Older Minecraft versions name libraries that current systems and current Java updates no longer run. The [replacements](../../core/minecraft/src/launch/replacements.rs) name what stands in for each of them, with its SHA-1 and size, for every launch and also without optimization. Most stand-ins are official downloads from Mojang, Forge or Maven Central. This folder holds the few that nobody publishes, together with their sources and their build.

| Archive | Used on | Purpose |
| --- | --- | --- |
| `lwjgl-natives.jar` | Apple Silicon, 1.0–1.12.2 | Native part of LWJGL 2.9.4 for arm64. Mojang publishes the classes only |
| `java-objc-bridge.jar` | Apple Silicon, up to 1.18.2 | java-objc-bridge 1.1 for Java 8. The published arm64 builds need Java 11 |
| `lwjgl-members.jar` | Apple Silicon, 17w43a to 1.13-pre3 | Two LWJGL classes with one method each that the first LWJGL 3 snapshots still call |
| `glfw-icons.jar` | Apple Silicon, 1.13–1.18.2 | Ignores the window icon, which macOS does not have. GLFW reports an error and older clients end on it |
| `tweaks.jar` | Every system, Forge for 1.6 and 1.7 | Lets Forge sort its tweakers on current updates of Java 8 |
| `trial.jar` | Every system, only the test starts that look for a broken mod | Keeps the window hidden and says on the error output how the start goes on. No Play ever loads it |

Forge for 1.16.1–1.16.4 also fails on current updates of Java 8, because ModLauncher 8.0 calls a constructor that the update changed. Forge repaired that itself in ModLauncher 8.1.3, which keeps the public API of 8.0, so those versions get that official release.

## Sources

[build.py](build.py) pins every input by SHA-256 or commit.

- **LWJGL 2.9.4** comes from the official repository at the commit of Mojang's nightly. [lwjgl.patch](lwjgl.patch) replaces loader calls that arm64 does not have, moves window calls to the thread on which AppKit accepts them, and fixes the position and the colors of the picture inside a Java window. [shim](shim) declares what Apple removed from its headers.
- **java-objc-bridge 1.1** comes from its published source archive. [bridge.patch](bridge.patch) replaces three calls that Java 8 does not have. The native library inside is the published one.
- **LWJGL members** are the classes of the official LWJGL 3.3.1. [Members.java](Members.java) adds two methods that forward to their successors.
- **GLFW icons** is [one function](glfw.c). Everything else goes to the official GLFW next to it.
- **Tweaks** is [one class](Tweaks.java) for LaunchWrapper.
- **Trial** is a Java agent of two classes, [one](Trial.java) that watches and [one](Windows.java) that edits the calls for windows. It needs nothing but Java 8.

LWJGL 2 and 3 are under a BSD license, java-objc-bridge is under Apache 2.0. Each archive carries the license of the code in it. The last three hold only code of this project.

## Build

An Apple Silicon Mac with the Xcode command line tools and an arm64 JDK 8 is needed.

```sh
python3 -B runtime/libraries/build.py /path/to/jdk8
```

The build prints the size and the SHA-1 of every archive. The same tools give the same bytes. After a change, update the entry in the [replacements](../../core/minecraft/src/launch/replacements.rs). A test there compares the archives with it.
