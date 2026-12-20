# Offline compatibility compiler

The compiler resolves five subsystem contracts. It emits one replacement today, the complete state-definition constructor and the helpers that enumerate states and connect transitions. Other resolved contracts describe boundaries for future work. The launcher still runs the installed game or loader directly. See the [runtime decision](../docs/RUNTIME.md).

## Build and test

Use Python 3.10+ and a JDK 21 or newer. Set `JAVA_HOME` to the compiler JDK if necessary. Run from the repository root.

```sh
python3 -B runtime/build.py test
python3 -B runtime/build.py build
```

Both commands build the same compiler jar. The test command also runs generated archive, mapping, dependency and refusal cases with full JVM verification. It needs no game installation. The first build fetches ASM 9.9.1 (core, tree, commons) and Gson 2.13.2 from Maven Central. [build.py](build.py) checks their SHA-256 digests on every invocation. Build output goes to `.run-logs/m2-compiler/`. Only Axial classes and templates enter the compiler jar.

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
| `named` | Mojang names | None |
| `official` | Obfuscated | `official` ProGuard |
| `intermediary` | Remapped client | `official` and `mappings` Tiny v1/v2, official to intermediary |
| `srg` | Remapped base plus patches | `official` and `mappings` SRG, TSRG or TSRG2 |

`inspect` writes JSON to stdout without emitting classes. `compile` creates a new directory, writes `classes/<internal-name>.class` for each output, then writes `manifest.json` last. `verify` independently regenerates the entire result and checks file membership and bytes. Use the same compiler binary and dependencies for both steps. Invalid inputs and failed verification exit nonzero. A valid compilation can contain refusals and zero classes.

The manifest binds target Java, namespace, ordered input digests and compiler identity. Each capability records its prerequisites, adapter, owned and supporting classes, exact class digests, member bindings, checked relationships and any typed refusal. Only `emitted` identifies generated classes. `packageMembers` lists the other classes to account for when planning complete packages. Never mix signed and unsigned classes in one package.

All commands accept an optional final JSON file of observed differences from the verified base. Keys are physical internal class names and values are new digests or null for missing classes. A changed owner or helper refuses the affected capability and its dependents. This is a compiler test input. A loader must still establish the final class definitions and transformation order before using any output.

## Implementation

- [Inputs](compiler/Inputs.java) indexes byte snapshots. [Names](compiler/Names.java) translates a logical owner, member and complete descriptor together.
- [Contracts](compiler/Contracts.java) checks actual class structure and bytecode references. [Families](compiler/Families.java) declares the boundaries. [Compiler](compiler/Compiler.java) resolves dependencies, enforces one owner and produces the manifest.
- [StateSpace](template/StateSpace.java) enumerates a Cartesian product in canonical order. [Indexed](template/Indexed.java) shares transition rows. [Tables](template/Tables.java) adapts identity and immutable value maps to the game's table API.
- [StateLink](compiler/StateLink.java) binds [compile-only signatures](template/Api.java) to direct calls and replaces the whole constructor. It removes private helpers reachable only through the retired constructor. Minecraft retains its codecs, state accessors and shape caches. No compiler, reflection or external agent runs in the emitted code.

## Registry proof

Use a fresh directory per proof. The first command below runs vanilla. The second runs the existing isolated Apple Silicon fixture for a loader. It accepts `fabric`, `quilt`, `forge` or `neoforge` and requires the corresponding prepared profile and matching archive request. Run these serially.

```sh
python3 -B runtime/proof.py request.json .run-logs/vanilla-proof --java /path/to/target/bin/java
python3 -B acceptance/bench/game/states.py fabric fabric.json .run-logs/fabric-proof
```

Each proof compares two independent compiles, regenerates the result with `verify`, and runs stock and linked code with `-Xverify:all` on the target JVM. The test fixture uses a private archive copy. Loader trials run offline with empty mod folders, wait for the title screen, inspect registries on the game thread, and request a normal stop. No installed archive is changed.

The [probe](proof/Registry.java) checks that the intended constructor ran. It compares a length-delimited transcript covering registry IDs and keys, every state and property in order, cycle and all forward and reverse transitions, missing-property errors and fallback, and cached collision boxes using raw coordinate bits. It replaces only the exact JVM identity suffix of an owner in exception text with a stable class reference. Results are comparable within a target. Different namespaces can legitimately produce different exception text.

The tests establish state construction equivalence on those fixtures. Timing, production delivery, real mod coexistence and sustained gameplay have separate gates.
