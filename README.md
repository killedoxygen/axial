<p align="center"><img src="docs/brand/banner.svg" alt="Axial, a Minecraft launcher for vanilla and modded instances" width="100%"></p>

Axial is a Minecraft launcher for Windows, macOS and Linux. It's free and (obviously) open source.

You can play any version, plain or with Fabric, Quilt, Forge or NeoForge, and install mods and modpacks from Modrinth. If you already use another launcher, Axial can copy your instances over, worlds included.

Two things it does differently:

**It works on Minecraft's loading time.** After you install a game or change its mods, Axial prepares the slow parts of the start in the background. These are seconds from Play to the title screen, on a two-core Windows PC without a graphics card:

| | Normal start | Prepared |
| --- | --- | --- |
| Minecraft 1.21.1 | 15.3 | 4.6 |
| NeoForge 1.21.1, 12 mods | 21.9 | 5.5 |
| Better MC, 268 mods | 85.0 | 49.7 |

[RUNTIME.md](docs/RUNTIME.md) explains how it works.

**It takes care of you.** Minecraft is a wonderful game that has always been bumpy to get running: the wrong Java, a missing library, mods that don't fit together, a crash report nobody can read. Axial treats all of that as its job, not yours. Pick a mod and it brings the loader, the Java and the other mods it needs. If the game crashes because of a mod, Axial tells you which one, or goes looking for it. If the power goes out during an install, it picks up where it left off. And it should feel good to use the whole way through, from the first time you open it.

## Download

Get it from [updates.axial.run](https://updates.axial.run). Axial isn't signed with a paid certificate, so macOS and Windows will warn you the first time. The page shows what to click.

It's still a pre-release. If something breaks, please [open an issue](https://github.com/killedoxygen/axial/issues). Changes are in the [changelog](CHANGELOG.md).

## Where this is going

Fast starts are the first step. The ambition is to make Minecraft itself run as well as your computer allows, whether that's an old laptop or a gaming PC.

Settings and Java arguments only get you so far, so Axial works on the game's own code. Over time it should be able to replace any part of Minecraft with a better one, up to the renderer. Each part is written once and fitted to every version and loader, and your mods keep working. If a change makes the game play worse, it doesn't go in.

### Roadmap

1. Release 0.4.0, the first stable version
2. Fast starts for every version and loader, and for the largest modpacks
3. Worlds that open faster
4. Smoother gameplay: steadier frames, less work for the processor, less memory
5. Whole parts of the game rewritten, such as the renderer

## Help out

Axial is free and will stay free, for everyone. Nothing will be locked behind a payment, and it won't be turned into a product.

If you'd like to be part of it:

- **Test it.** Play the way you normally do and [tell us what went wrong](https://github.com/killedoxygen/axial/issues). Old and slow computers, Intel Macs, hard disks and big modpacks help the most.
- **Contribute.** Code, design, ideas, all welcome. The [development](#development) section gets you started. For something big, open an issue first so we can talk it through.
- **Help pay the bills.** Signing certificates, so that macOS and Windows stop warning about Axial, and hosting. If you want to fund any of that, [open an issue](https://github.com/killedoxygen/axial/issues) and say hi.

## Development

Requirements: the Rust toolchain from `rust-toolchain.toml`, Node and pnpm (versions in `frontend/package.json`), and [Task](https://taskfile.dev).

```sh
pnpm --dir frontend install
task dev:desktop   # desktop app with the development interface
task dev:api       # local API only, with an independent development profile
task check         # lint, contracts, frontend tests and a workspace check
task test          # Rust test suite
```

Read [docs/CONVENTIONS.md](docs/CONVENTIONS.md) before contributing.

## License

[MIT](LICENSE). Axial is not affiliated with Mojang or Microsoft.
