# How the game runs

This is the plan for 0.4.1. The launcher on this branch starts every game with its original code until the new engines are ready. The prepared start of 0.4.0 is on `main` and in the history.

## One program per installation

Minecraft, its loader and its mods are separate programs that do the same jobs again and again. Axial reads all of them together, understands them, and writes one program:

1. **Read.** All classes as they are after the loader and every Mixin, and all files.
2. **Understand.** What each piece reads, changes and asks for.
3. **Merge.** One engine for each job, whoever asks for it. The same question is answered once.
4. **Run the engines.** They are written in Rust and work on memory that Java can read directly: files, models, pictures, shapes, blocks, land. Objects in Java are thin handles to it.
5. **Write the rest.** What no engine covers stays Java, connected to the engines.

An engine knows no version of Minecraft. The compiler finds where a version keeps its data, by the structure of the code.

The cost of a job follows what changes and what you see, never how much exists.

## The border between Java and Rust

Nanoseconds for each block, on an M4:

| | |
| --- | --- |
| Java reads its own memory | 1.3 |
| Java reads memory that Rust owns | 1.2 |
| Java calls Rust | 3.2, on Java 8 12 |
| Rust calls back into Java | 75 |
| Java works through a whole section | 2.5 |
| Rust works through a whole section | 0.8 |

So both sides share memory, Java asks for whole jobs, and an engine never calls back for single blocks.

## Rules

- Never lose a world, never make the game worse, never remove a mod. Mods keep the order that they rely on.
- The result has to be the same, not the code. Compare worlds, pictures and behaviour.
- If a mod changes a part that an engine replaces, the engine takes over the change. The original code is the last resort.
- Judge a finished engine. Its foundations may gain nothing alone.
- The most competitive player must notice nothing worse. A loss that nobody can notice doesn't stop a large gain.
- The name of a mod may make something faster. It never decides whether something is right.
- Work on every version and loader from the start, and measure on slow computers.

## Order

1. **Land, from blocks to the screen.** Only what changed is built again, and distant land gets coarser.
2. **A world that sleeps.** A tick costs what happens in it.
3. **Starting means continuing.**

## Land

`core/land` turns blocks into finished shapes. Blocks are a copy that only Rust reads. The storage of the game stays the truth and saves the world.

The first proof is the whole way from blocks to finished shapes, with real models and light, on 1.8.9, 1.12.2, 1.16.5, 1.20.1, 1.21.1 and 26. It has to give the same shapes as the game at a tenth of the cost or less. Otherwise the idea is wrong.
