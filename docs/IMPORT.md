# Moving in from other launchers

Axial copies instances out of other launchers. It never writes to, moves or deletes anything there, and it never opens a file that holds sign-ins. Everything read from a foreign folder is untrusted.

The formats below were checked in December 2026 against the sources named in each section.

## Where the launchers keep things

[`places.rs`](../core/app/src/import/places.rs) lists every folder Axial looks in on Windows, macOS and Linux, Flatpaks included. A launcher without an installer is looked for by its folder name in the home folder, Desktop, Downloads and Documents. Files that lead to a folder the player moved are followed; for CurseForge no public source describes such a file.

Some things cannot be found this way: portable installs under another name, HMCL and PCL beside their program, the Microsoft Store version of X Minecraft Launcher, and the folder list that PCL keeps in the Windows registry. The player chooses those folders. Any of these works: the launcher's folder, its folder of instances, or one instance.

macOS asks the player before an app may look into Documents. Axial therefore only looks there when CurseForge itself is present and the player opens the list of instances. The welcome screens only ask which launchers have something to bring over, and CurseForge counts there without being opened.

## Prism Launcher, MultiMC and their relatives

Sources: [`Application.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/Application.cpp), [`BaseInstance.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/BaseInstance.cpp), [`MinecraftInstance.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/minecraft/MinecraftInstance.cpp), [`PackProfile.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/minecraft/PackProfile.cpp), [`INIFile.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/settings/INIFile.cpp), [`Packwiz.cpp`](https://github.com/PrismLauncher/PrismLauncher/blob/40dc36e3/launcher/modplatform/packwiz/Packwiz.cpp).

- PolyMC, UltimMC, ElyPrismLauncher, Freesm Launcher and Fjord Launcher write the same files. The settings file in the data folder tells them apart: `prismlauncher.cfg`, `multimc.cfg`, `polymc.cfg` and so on. `InstanceDir` (default `instances`) and `AdditionalInstanceDirs` (a JSON list) name the instance folders and may be absolute. `IconsDir` defaults to `icons`; `iconKey` of an instance is a file name in it without its ending.
- An instance is a folder with `instance.cfg`, `mmc-pack.json` and the game folder `minecraft`, or `.minecraft` when `minecraft` does not exist.
- `instance.cfg` is a QSettings INI file with `ConfigVersion`, or an older list of `key=value` lines without one. A setting counts only when its switch is on: `OverrideMemory`, `OverrideJavaArgs`, `OverrideWindow`.
- `mmc-pack.json` lists components: `net.minecraft`, `net.fabricmc.fabric-loader`, `org.quiltmc.quilt-loader`, `net.minecraftforge`, `net.neoforged`. LiteLoader, `patches/` and `jarmods/` change the game in ways Axial cannot reproduce.
- `mods/.index/*.pw.toml` describes every mod the launcher downloaded. One from CurseForge has `[update.curseforge]` and its SHA-1 in `[download]`.
- `accounts.json` in the data folder holds sign-ins.

## Modrinth App

Sources: [`dirs.rs`](https://github.com/modrinth/code/blob/40db6f53/packages/app-lib/src/state/dirs.rs), [`migrations`](https://github.com/modrinth/code/tree/40db6f53/packages/app-lib/migrations), [Flatpak manifest](https://github.com/flathub/com.modrinth.ModrinthApp).

- Game folders are `profiles/<path>` below the data folder, or below `settings.custom_dir`.
- `app.db` (SQLite, WAL) says which version and loader a profile has. Up to June 2026 this is the table `profiles`; later it is `instances` with `instance_content_sets` and `instance_launch_overrides`.
- The same database holds sign-ins in `minecraft_users`, `minecraft_device_tokens` and `modrinth_users`. Axial opens it read-only and lets SQLite refuse every table except the ones above.
- `icon_path` names a picture in `icons`, or in `caches/icons` before 2026.
- The command history and saved hotbars may be links into `synced-options`. Links are not followed.

## Launchers with a file in every instance

| Launcher | File | Game folder | Source |
|---|---|---|---|
| CurseForge | `minecraftinstance.json` | the same folder | files that players published between 2016 and 2026, and the importer in the Modrinth App |
| ATLauncher | `instance.json` with `launcher` | the same folder | [`Instance.java`](https://github.com/ATLauncher/ATLauncher/blob/085a0253/src/main/java/com/atlauncher/data/Instance.java), [`InstanceLauncher.java`](https://github.com/ATLauncher/ATLauncher/blob/085a0253/src/main/java/com/atlauncher/data/InstanceLauncher.java) |
| GDLauncher | `instance.json` with `game_configuration` | `instance` | [`v1.rs`](https://github.com/gorilla-devs/GDLauncher-Carbon/blob/68a3c6c5/crates/carbon_app/src/managers/instance/schema/v1.rs) |
| GDLauncher before 2.0, still the Flatpak | `config.json` with `loader` | the same folder | [`GDLauncher`](https://github.com/gorilla-devs/GDLauncher/tree/7e5346be) |
| FTB App | `instance.json` with `mcVersion` | the same folder | [`InstanceJson.java`](https://github.com/FTBTeam/FTB-App/blob/926aac53/subprocess/src/main/java/dev/ftb/app/data/InstanceJson.java) |
| X Minecraft Launcher | `instance.json` with `runtime` | the same folder | [`instance.ts`](https://github.com/Voxelum/x-minecraft-launcher/blob/54321757/xmcl-runtime-api/src/entities/instance.ts) |
| QuantumLauncher | `config.json` and `details.json` | `.minecraft` | [`instance_config.rs`](https://github.com/Mrmayman/quantumlauncher/blob/8af753b8/crates/ql_core/src/json/instance_config.rs) |
| Pandora Launcher | `info_v1.json` | `.minecraft` | [`instance.rs`](https://github.com/Moulberry/PandoraLauncher/blob/736f05c1/crates/schema/src/instance.rs) |
| Technic Launcher | `bin/version.json` | the same folder | [`ModpackModel.java`](https://github.com/TechnicPack/LauncherV3/blob/354e62ee/src/main/java/net/technicpack/launchercore/modpacks/ModpackModel.java) |

- CurseForge names a loader `forge-36.2.22`, `neoforge-21.1.266`, `neoforge-1.20.1-47.1.106`, `fabric-0.16.9-1.21.1` or `quilt-0.26.0-1.20.1`. A `lastPlayed` of the year 1 means never.
- `installedAddons[].installedFile` in CurseForge has the `downloadUrl` of a mod and, since the middle of 2023, its SHA-1 and MD5 in `hashes`.
- ATLauncher moves everything that is switched off to `disabledmods`. In Axial it lies in `mods` or `resourcepacks` as `<name>.disabled`.
- The FTB App writes a window size and the pack's Java arguments into every instance, and QuantumLauncher 2048 MB of memory, so none of these counts as the player's choice.
- Technic keeps a pack's name and picture in `assets/packs/<folder>`.

## Minecraft Launcher, and the launchers that share its folder

Sources: [Minecraft Wiki](https://minecraft.wiki/w/Launcher_profiles.json), [Fabric's installer](https://github.com/FabricMC/fabric-installer/blob/master/src/main/java/net/fabricmc/installer/launcher/LauncherType.java), the version files that the Fabric, Quilt, Forge and NeoForge installers write, HMCL's [`GameSettings.java`](https://github.com/HMCL-dev/HMCL/blob/0e1274e5/HMCL/src/main/java/org/jackhuang/hmcl/setting/GameSettings.java), PCL's [`ModMinecraft.vb`](https://github.com/Meloong-Git/PCL/blob/7076393d/Plain%20Craft%20Launcher%202/Modules/Minecraft/ModMinecraft.vb), and the [documentation of Legacy Launcher](https://github.com/LegacyLauncher/docs).

- Installations are in `launcher_profiles.json`, or in `launcher_profiles_microsoft_store.json` for the Microsoft Store version. Only `profiles` is decoded: old files also carry sign-ins.
- `lastVersionId` names a folder in `versions`. `latest-release` and `latest-snapshot` are resolved through `versions/version_manifest_v2.json`.
- `versions/<id>/<id>.json` of a loader has `inheritsFrom` and names the loader in its libraries or in `--fml.neoForgeVersion` and `--fml.forgeVersion`. HMCL lists the parts in `patches`, PCL adds `clientVersion`.
- An installation without `gameDir` shares one game folder with all others. Each world goes to the one that last played it, by the version and `WasModded` in its `level.dat`; everything else goes to the one that was played last.
- HMCL, PCL, TLauncher and Legacy Launcher keep no list of installations: without one, every version is an instance. When a version's folder holds worlds, mods or settings, it is also its game folder. Legacy Launcher can use `home/<version>` instead.
- `PCL/Setup.ini`, `.hmcl/config/instance-game-settings.json` and the older `hmclversion.cfg` hold what the player set for one version.
- The folder shows whose it is: `tlauncher_profiles.json` comes from Legacy Launcher, `TlauncherProfiles.json` from TLauncher and `sklauncher` from SKlauncher.
- `launcher_accounts.json`, `launcher_accounts_microsoft_store.json`, `launcher_msa_credentials.bin`, `tlauncher_profiles.json` and `TlauncherProfiles.json` hold sign-ins.

## Folders without a description

Axial takes a folder with `mods`, `saves` or `options.txt` for a game folder. The newest world names the version. With mods in it, the loader and the version come from the first megabyte of `logs/latest.log`. When neither says it, the folder is listed and Axial says that it can't tell the version.

## What becomes what

| There | In Axial |
|---|---|
| Name | Name, with a number when it is taken |
| Minecraft version, loader and its version | The same, installed by Axial |
| Everything in the game folder | Copied, except logs, crash reports, caches, symbolic links and files with sign-ins |
| OptiFine | Left out: Axial does not install it. The version comes along without it |
| Mods, resource packs and shader packs that Modrinth knows by hash | Managed content that can be updated |
| Other mods | Copied; Axial cannot update them. One that CurseForge or Prism Launcher downloaded from CurseForge, and that did not change since, counts as known in the check for dangerous mods |
| Memory, window size | The same, only when set for this instance |
| Java arguments | Left out unless the player asks for them; Axial sets its own. Ones Axial would refuse always stay behind |
| Last played | Last played |
| Java path | Left out: Axial provides Java |
| Play time, picture, notes, groups, environment variables, start commands | Left out |

Files keep their dates, and one that another instance shares through a hard link becomes a file of its own. Where the file system can clone them (APFS, Btrfs, XFS), a copy takes no space until one side changes; elsewhere the free space is checked before the first file is written.

The copy is built as an unpublished instance by the [creation owner](../core/app/src/instances/create.rs). Stopping, quitting or a crash removes it on the spot or on the next start.
