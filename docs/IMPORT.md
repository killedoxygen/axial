# Moving in from other launchers

Axial copies instances out of other launchers. It never writes to, moves or deletes anything there, and it never opens a file that holds sign-ins. Everything read from a foreign folder is untrusted.

The formats below were checked in December 2026 against the sources named in each section.

## Where the launchers keep things

| Launcher | Windows | macOS | Linux |
|---|---|---|---|
| Prism Launcher | `%APPDATA%\PrismLauncher` | `~/Library/Application Support/PrismLauncher` | `$XDG_DATA_HOME/PrismLauncher`, Flatpak `~/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher` |
| MultiMC | its own program folder | `MultiMC.app/Data` | `$XDG_DATA_HOME/multimc` |
| Modrinth App | `%APPDATA%\ModrinthApp` | `~/Library/Application Support/ModrinthApp` | `$XDG_DATA_HOME/ModrinthApp`, Flatpak `~/.var/app/com.modrinth.ModrinthApp/data/ModrinthApp` |
| CurseForge | `%USERPROFILE%\curseforge\minecraft\Instances`, older `Documents\Curse\Minecraft\Instances` | `~/Documents/curseforge/minecraft/Instances` | `~/Documents/curseforge/minecraft/Instances` |
| Minecraft Launcher | `%APPDATA%\.minecraft` (also the Microsoft Store version) | `~/Library/Application Support/minecraft` | `~/.minecraft`, Flatpak `~/.var/app/com.mojang.Minecraft/.minecraft` |

Portable installs (`portable.txt` or `UserData` beside Prism, MultiMC on Windows) and moved CurseForge folders cannot be found this way. The player chooses those folders. CurseForge stores a moved folder in its own settings file; no public source documents that file, so Axial does not read it.

macOS asks the player before an app may look into Documents. Axial therefore only looks there when CurseForge itself is present and the player opens the list of instances. The welcome screens only ask which launchers have something to bring over, and CurseForge counts there without being opened.

## Prism Launcher and MultiMC

Sources: [`Application.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/Application.cpp), [`BaseInstance.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/BaseInstance.cpp), [`MinecraftInstance.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/minecraft/MinecraftInstance.cpp), [`PackProfile.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/minecraft/PackProfile.cpp), [`INIFile.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/settings/INIFile.cpp).

- The data folder holds `prismlauncher.cfg` or `multimc.cfg`. `InstanceDir` (default `instances`) and `AdditionalInstanceDirs` (a JSON list) name the instance folders and may be absolute. `IconsDir` defaults to `icons`; `iconKey` of an instance is a file name in it without its ending.
- An instance is a folder with `instance.cfg`, `mmc-pack.json` and the game folder `minecraft`, or `.minecraft` when `minecraft` does not exist.
- `instance.cfg` is a QSettings INI file with `ConfigVersion`, or an older list of `key=value` lines without one. A setting counts only when its switch is on: `OverrideMemory`, `OverrideJavaArgs`, `OverrideWindow`.
- `mmc-pack.json` lists components: `net.minecraft`, `net.fabricmc.fabric-loader`, `org.quiltmc.quilt-loader`, `net.minecraftforge`, `net.neoforged`. LiteLoader, `patches/` and `jarmods/` change the game in ways Axial cannot reproduce.
- `accounts.json` in the data folder holds sign-ins.

## Modrinth App

Sources: [`dirs.rs`](https://github.com/modrinth/code/blob/40db6f53/packages/app-lib/src/state/dirs.rs), [`migrations`](https://github.com/modrinth/code/tree/40db6f53/packages/app-lib/migrations), [Flatpak manifest](https://github.com/flathub/com.modrinth.ModrinthApp).

- Game folders are `profiles/<path>` below the data folder, or below `settings.custom_dir`.
- `app.db` (SQLite, WAL) says which version and loader a profile has. Up to June 2026 this is the table `profiles`; later it is `instances` with `instance_content_sets` and `instance_launch_overrides`.
- The same database holds sign-ins in `minecraft_users`, `minecraft_device_tokens` and `modrinth_users`. Axial opens it read-only and lets SQLite refuse every table except the ones above.
- `icon_path` names a picture in `icons`, or in `caches/icons` before 2026.
- The command history and saved hotbars may be links into `synced-options`. Links are not followed.

## CurseForge

Sources: `minecraftinstance.json` files that players published between 2016 and 2026, [CurseForge support](https://support.curseforge.com/support/solutions/articles/9000218572-getting-started), and the importer in the Modrinth App.

- An instance is a folder with `minecraftinstance.json`; the same folder is the game folder. The file may start with a byte order mark.
- `gameVersion` and `baseModLoader.name` name the version: `forge-36.2.22`, `neoforge-21.1.266`, `neoforge-1.20.1-47.1.106`, `fabric-0.16.9-1.21.1`, `quilt-0.26.0-1.20.1`, or nothing for the plain game.
- `isMemoryOverride` with `allocatedMemory` (MB) and `javaArgsOverride` are settings. `lastPlayed` of the year 1 means never. `profileImagePath` names a picture in `profileImage`.

## Minecraft Launcher

Sources: [Minecraft Wiki](https://minecraft.wiki/w/Launcher_profiles.json), [Fabric's installer](https://github.com/FabricMC/fabric-installer/blob/master/src/main/java/net/fabricmc/installer/launcher/LauncherType.java), and the version files that the Fabric, Quilt, Forge and NeoForge installers write.

- Installations are in `launcher_profiles.json`, or in `launcher_profiles_microsoft_store.json` for the Microsoft Store version. Only `profiles` is decoded: old files also carry sign-ins.
- `lastVersionId` names a folder in `versions`. `latest-release` and `latest-snapshot` are resolved through `versions/version_manifest_v2.json`.
- `versions/<id>/<id>.json` of a loader has `inheritsFrom` and names the loader in its libraries or in `--fml.neoForgeVersion` and `--fml.forgeVersion`.
- An installation without `gameDir` shares one game folder with all others.
- `launcher_accounts.json`, `launcher_accounts_microsoft_store.json` and `launcher_msa_credentials.bin` hold sign-ins.

## What becomes what

| There | In Axial |
|---|---|
| Name | Name, with a number when it is taken |
| Minecraft version, loader and its version | The same, installed by Axial |
| Everything in the game folder | Copied, except logs, crash reports, caches, symbolic links and files with sign-ins |
| Mods, resource packs and shader packs that Modrinth knows by hash | Managed content that can be updated |
| Other mods | Copied; Axial cannot update them |
| Memory, window size | The same, only when set for this instance |
| Java arguments | Left out unless the player asks for them; Axial sets its own. Ones Axial would refuse always stay behind |
| Last played | Last played |
| Java path | Left out: Axial provides Java |
| Play time, picture, notes, groups, environment variables, start commands | Left out |

Files keep their dates, and one that another instance shares through a hard link becomes a file of its own. Where the file system can clone them (APFS, Btrfs, XFS), a copy takes no space until one side changes; elsewhere the free space is checked before the first file is written.

The copy is built as an unpublished instance by the [creation owner](../core/app/src/instances/create.rs). Stopping, quitting or a crash removes it on the spot or on the next start.
