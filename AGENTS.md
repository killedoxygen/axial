# Agents for Axial

Axial is a Minecraft launcher: Rust in `core/` and `apps/`, Preact in `frontend/`, and the Java that makes games start faster in `runtime/`. Follow [docs/CONVENTIONS.md](docs/CONVENTIONS.md).

- Work on `main` and keep its history.
- Build the simplest thing that works. One place owns each behavior. Delete what you replace.
- Don't add checks, release gates, logs or documents that nobody asked for.
- Check a thing once, where it matters. Don't repeat it to feel safer.
- Never lose what the player made: worlds, settings, mods, accounts. An interrupted action must finish or undo itself after a restart.
- If a reply gets lost, ask for the current state. Don't repeat the action.
- Don't support data from before the first public release.
- Measure launch changes with real games. They must never make gameplay worse or remove mods. [docs/RUNTIME.md](docs/RUNTIME.md) explains how launching works.
- Never log tokens, passwords or full command lines.
- Use at most 4 build jobs, and run one heavy command at a time.
- Stop every game and app you start, and delete test data you no longer need.
- Don't add lessons to this file. Change it only when the owner asks.
