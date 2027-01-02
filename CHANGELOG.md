# Changelog

All notable changes to Axial are recorded here, newest first.

Format follows [Keep a Changelog](https://keepachangelog.com): one
`## [version] - date` section per release, with `### Heading` groups and `-`
bullets. `## [Unreleased]` collects work that has not shipped yet.

## [Unreleased]

### Speed
- Minecraft 1.8.9 without mods and Forge 1.20.1 now start as quickly as newer versions do. On a slow Windows computer, a Forge 1.20.1 pack with 39 mods showed the title after 25 seconds instead of 53
- Opening a world no longer keeps every helper thread busy with the search for strongholds, so the land around you comes sooner
- Making and drawing new land takes less work, because the game asks only once for the same biomes, springs and block colours

### Fixes
- The mark on an instance is easy to see on every colour. On some, the NeoForge fox was dark and hard to make out

## [0.4.0-rc.11] - 2027-01-01

### Security
- Other programs and accounts on the same computer can no longer get control of a running Axial
- Before a game starts, Axial also looks at mods behind links, in deep folders and with unusual names. It tells when a part of a mod is broken or too large to look at

### Mods and packs
- Looking for updates is much quicker, above all with many mods, because Axial asks Modrinth about all of them together. 319 mods need 26 requests instead of 319
- In large instances, adding or removing a mod and switching it on or off is quicker. Axial no longer reads all the others each time
- Opening a project, reviewing a modpack and picking mods for a new instance take less time
- When a version doesn't say which of its files is the main one, Axial installs the first, as Modrinth recommends. Before, it couldn't be installed

### Fixes
- Installing or updating many mods at once works on slow connections too. When looking up their versions took longer than five minutes, it failed each time. They are also looked up several at a time now
- The list of mods opens again when a mod is in the folder twice, once switched on and once switched off. It shows the one that Minecraft loads, with a small mark that tells of the other
- When a mod or pack can't be changed yet, for example because another program holds one of its files, other downloads go on. Axial tries again by itself, without a restart
- When the download of a newer Java breaks off, the one that is installed still works
- A link in the mods folder no longer hides all mods. Axial lists the others and names the files that it can't change
- One mod with an incomplete entry on Modrinth no longer keeps Axial from recognising the others
- The files of a modpack can be previewed when the instance has files with unusual names
- Links in descriptions that start with http:// open. When a link can't be opened, Axial says so
- Axial keeps the reports of the newest 50 launches instead of all, so its database stays small
- A short problem with a connection inside your computer no longer stops Axial's pages until a restart
- After a quick change of accounts, the skins page shows the skin of the right account
- When you cancel adding a skin, the next one no longer gets its name and arms
- The search and a question stay open when you select text in them and let go of the mouse beside them
- When a very large change of many mods fails, you can try it again

## [0.4.0-rc.10] - 2027-01-01

### Discord
- Discord shows your friends that you play Minecraft, with which version and mod loader and for how long. Names of instances, accounts and servers are never sent. You can switch it off in Settings

### Window
- On Windows and Linux, the buttons that minimise, maximise and close Axial look like the rest of the top bar. They also work while a dialog is open
- On Linux, the window has round corners, a soft shadow and a thin line around it. You resize it just outside its edge. Desktops without shadows show a plain frame
- On Windows 11, the line around the window has Axial's colours
- The whole top moves the window, also the name of the page and the corner with the axolotl. Double-click it to fill the screen
- Axial's icon is drawn anew: dark green instead of black, the same on every system. On a Mac, its edge is clean and smooth

### Fixes
- On Macs with Apple silicon and a Retina screen, Minecraft 1.6 to 1.12.2 fills its window again. Before, the picture took up a quarter of it and clicks landed beside the buttons. Installed games get this by themselves
- On Macs, Minecraft up to 1.2.5 no longer makes the system ask whether it may receive keystrokes from any application. It looked for gamepads that it never used, and opened the keyboard for that
- On a Mac, a running game is called Minecraft and has Minecraft's icon in the Dock, the app switcher and the menu bar. Before, it was "java" or had Java's icon
- On Linux desktops such as Ubuntu's, a running game has Minecraft's icon in the dock instead of a blank one
- On Windows, Axial says once why Windows will ask about Java when you open Multiplayer, and what to choose. The note comes while your first game downloads
- On a Mac, the questions about your home network and your microphone say what Minecraft needs them for
- On a Mac, voice chat mods can use your microphone. Before, macOS refused it without asking you
- The axolotl in the top bar says again what it tells while a game is in front. Its words stayed invisible until you came back to Axial
- When you try on, add or delete a skin, the whole row moves as one. Before, the skins slid over each other. After you delete one, the skin beside it opens
- Axial says plainly that the skin of an offline account doesn't show in Minecraft yet
- On Linux desktops such as Xfce, a click on the top bar no longer leaves the window stuck to the mouse, and a double click there fills the screen
- Moving the window no longer marks the words in the top bar
- On small Windows screens, Axial opens as large as the screen instead of reaching past its edge

## [0.4.0-rc.9] - 2027-01-01

### Updates
- Axial updates itself. It looks for a new version, downloads and installs it without a question, and the new version opens the next time you start Axial. "Update ready" in the top bar offers to restart right away
- An update never loads or installs beside a game. When you press Play, it stops and comes after the game
- When Axial can't update itself, it shows the "Update" button as before
- If a version of Axial doesn't open twice in a row, the next start looks for a newer one first, installs it and opens it

### Anonymous usage stats
- Setup and Settings offer anonymous usage stats again. They stay off until you switch them on. Axial then sends its version, your system, the mod loader you play with and whether games, installations and Axial itself start or fail. It never sends your name, files or servers, and where you live isn't looked up

### Speed
- The page of installed mods and packs opens at once when you come back to it, also with hundreds of files. Before, Axial read every file again each time

### Fixes
- Axial starts when its folder is reached through a link, for example after AppData moved to another drive. Before, it said that it couldn't open its folder
- On Windows, Axial stays open while an update installs. Before, it vanished and an installer window took its place for a few seconds. This starts with the update after this one
- On Windows, a full disk, a power cut or an antivirus program can no longer leave a half-written Axial that doesn't start. The old version stays until the new one is complete
- An update whose download stands still says so after 30 s and offers to try again. Before, it stood still for up to 15 minutes
- When an update can't be installed, Axial goes on as before and offers to try again. Before, it had to be restarted first
- What you type or change while an update installs is saved
- Updates on Windows no longer leave the installer behind in the folder for temporary files
- The installer for Windows shows Axial's icon
- Axial keeps working when its program is replaced while it is open. Before, it said that it couldn't open its own folder until it was restarted
- An instance's Java arguments show again when you come back to its settings. Before, the field was empty, new arguments replaced the saved ones and removing them had no effect

## [0.4.0-rc.8] - 2026-12-31

This candidate covers everything since rc.6. The rc.7 build was never published. Profiles of earlier candidates don't open in this one: Axial leaves the files as they are and names the folder to move away for a fresh start

### Launch speed
- From 1.20.5 on, Minecraft shows its title up to four times as fast, with and without mods, from the first Play on and also on slow computers. After an install or a change of mods, Axial does the loader's work once in the background, and Play reads the finished result. Computers with 4 GB of memory and a hard disk start games as usual, because playing stays smoother that way
- Measured on rented Windows computers with two processor cores and no graphics card, always on the same computer for both numbers, first from Play to the title and then from Play until you stand in a world: 1.21.1 without mods 4.6 s instead of 15.3 s and 16.0 s instead of 27.8 s, and NeoForge 1.21.1 with 12 mods 5.5 s instead of 21.9 s and 17.0 s instead of 34.1 s. Better MC with 268 mods, on a computer with another processor, took 49.7 s instead of 85.0 s and 68.5 s instead of 110.2 s
- Worlds opened faster too, by 1 to 6 s in these three
- From a slow disk, Axial reads a game's files ahead
- On Linux with 4 GB of memory and a slow disk, games with many mods stand still far less often. In our tests with 39 mods, a world opened after about 80 s instead of 4 minutes. A pack with 143 mods stays too much for 4 GB
- Versions before 1.20.5 start as before for now. So do many Forge games with mods, and packs with a few mods whose code Axial can't prepare safely
- Changing mods, settings or files that matter prepares the game again. Many packs write settings in their first game, so Axial prepares them once more after it. Until that is done, and after a prepared start that hung, Play starts the game the ordinary way
- If a prepared start crashes before the title, or Forge or NeoForge shows its error page, Axial starts the game once more the ordinary way by itself. It never does that after Stop or when you end the game
- Game files that were checked once are read again only when they have changed, also after you restart Axial. The first Play of versions up to 1.7.2 no longer spends seconds on copying and checking sounds

### Closing, crashes and power cuts
- Axial closes at once and doesn't ask, also while a game or an installation runs. The installation continues when you open Axial again
- A running game goes on when Axial closes, crashes or is ended, now also on Windows. The next start shows it again with Stop, its log and its play time
- Installing, creating, copying and deleting can be cut off at any moment, and so can changes of mods. They finish or undo themselves at the next start, and no longer block the instance, other installations or updates
- Damaged records no longer keep Axial from starting. It keeps what can still be read, brings instances back from their folders and names those it could not bring back
- A profile that a newer Axial has changed is refused with a clear message and stays as it is

### Moving in and mods
- Bring instances over from 22 other launchers with their worlds, mods and settings. Axial copies them and leaves the originals alone. Setup offers it when it finds another launcher
- When a mod breaks a game, Axial names it, or looks for it with short test starts and lets you switch it off. If the graphics driver crashed or the game's own files are damaged, it says that instead of blaming a mod
- When a mod draws from a thread of its own and ends the game with that, Axial names this mod as well. Voice chat mods do it on a computer without a microphone
- Axial looks at every mod file before its code can run. A file that shows signs of stealing logins or loading foreign code, and that doesn't come from Modrinth or CurseForge, waits until you allow or disable it. The check can't recognize everything
- All of the 100 most downloaded modpacks open, where 18 were refused before. Packs that bring switched-off files, two files of one mod or a wrong file size install too, and choosing single files takes the pack's version for your instance
- "Update all" updates everything that fits together. What doesn't fit stays as it is, and Axial says why. Mods that work are no longer refused, such as Iris on NeoForge 1.21.1
- Mods and modpacks go into an instance without a mod loader too. Axial adds the right loader with them, and worlds and settings stay
- Click Install on several mods one after the other, and each waits its turn. Before, the next one could be refused or fail while another was still installing, and the page of installed mods didn't open meanwhile
- Mods and modpacks also download behind a proxy or a VPN, and from GitHub
- Mods and modpacks from your own disk can have up to 512 MB, where 32 MB was the limit before
- A duplicate of an instance holds the whole game folder, also maps, screenshots, scripts and backups

### Java and versions
- Every version runs on Java made for your processor. Apple silicon no longer needs Rosetta or an Intel Java, and Axial no longer asks for either
- Java 8 comes from Azul Zulu on every system
- 86 of 87 checked Forge and NeoForge installers now work, up from 36, including early Forge without an installer
- The list of Java versions says "Java 21" instead of a name such as "java-runtime-delta"
- A Java that you picked for another processor is refused, and mods that bring an Intel library of their own can't load it on Apple silicon
- The performance mode and the JVM preset are one choice now, called "Java arguments". A minimum for the memory is no longer offered, only how much a game may use
- Axial offers only the JVM presets that a version can use. Others kept the game from starting, such as Smooth with 1.16.5. A saved one that doesn't fit says so, and the GraalVM preset is gone

### Mac
- Installing Minecraft no longer fails when Axial was opened from the Finder. It ran out of open files and blamed the connection, for example with 1.21.1 and 26.4.1
- A started game no longer opens behind Axial, the window opens dark instead of white, and skin pictures show on macOS 15 too
- The disk image shows where to drag Axial and what to do if it doesn't open
- Axial needs macOS 13.3 or newer

### Onboarding
- Setup ends with a first game: plain, shaders, mods, an older version or a modpack. Turn the dial inside a picture to choose the version and loader. Shader packs that come with a new instance are switched on
- The welcome moves to its music, and sign-in, skins and accent color have a new flow

### Look
- The whole interface is drawn anew from one set of parts. Buttons, menus, lists and dialogs look and work the same on every page, and more fits on each
- Settings has three tabs instead of seven, and an instance shows the same game settings with the value it starts with. Reset takes a value back to the one from Settings
- The log filter and the window size are menus, "Retry" is now "Try again", and "Launch" is now "Play". The light theme that nobody could choose is gone
- Each instance has its own landscape, one of 50, lit by your theme, on Home and on its page, and its icon has its own shade of your theme
- Up to three notifications show at once, wait while you point at them, and join when they repeat
- The player has an ambient piece that Axial makes itself
- Everything you press, open, switch, drag or type has its own soft sound again. On the Mac, many of the old ones were silent

### Pages and search
- The search box also starts an instance, and so does the menu of a right click
- The axolotl in the top bar plays what goes on, such as a running game or a download. It opens to tell you when something begins and when you point at it, and a click lists everything
- In Discover, the page of a mod or pack shows its pictures, its text and all versions, one below the other. The list says which instance a mod goes to and how far it is, and leaves out mods that are only libraries, because they come along with the mods that need them. Every search starts with what fits it best
- A new instance starts on the latest release and keeps the Minecraft version when you change the loader
- Screenshots stand in one grid, newest first, each with its day and time, and the tabs of an instance count its resource packs and shaders

### Accounts and updates
- From this version on, Microsoft sign-in survives launcher updates on the Mac. A failed renewal no longer signs you out
- Signing in no longer ends on Microsoft's account page when Microsoft asks about two-step verification on the way. Axial brings you back to choose your account
- When Microsoft can't sign you in, for example without internet, you still play your own worlds with your account. Online servers need the sign-in
- Offline, Minecraft picks a skin by itself. Axial now says that yours shows in Axial only
- A saved skin keeps its name and its cape when you wear or save it again, and deleting one no longer gives your other accounts a different one
- On the page for accounts and skins, the accounts are tabs and all skins stand in one row. A click on the account in use offers to rename or remove it, and a right click does the same for the others
- Axial checks the signed package name, platform and version before it offers an update. On macOS and Linux the current installation stays in place until the new one is ready
- After an update, Axial opens in front of the other windows on Windows and the Mac

### Fixes
- Axial no longer ends a game because it is slow to start
- Enter in the search of Discover acts only on the results of what you typed. Pressed before the search had answered, it could install another mod
- The game log hides only the private part of a line. Before, it left out the whole line, about half of a log with mods. Newer games show readable lines instead of XML
- After you quit a game, Axial no longer says that it was closed outside the launcher
- Opening Axial a second time shows the open window instead of an error
- On Windows, the window for choosing or saving a file no longer opens behind Axial
- The page of an instance shows at once, also with very large worlds. One odd file no longer hides all worlds and screenshots, and one damaged version no longer stops new instances of the others
- Installations on Linux no longer stop by chance, and a failed one no longer makes all others wait until you restart Axial
- A full disk no longer keeps Axial from saving until you restart it
- When the disk is full or the connection is missing, Axial says so instead of showing a general sentence
- Axial stays open when a Forge or NeoForge installation fails and a leftover file of it can't be deleted
- Games with large packs no longer stop with an OutOfMemoryError while most of their memory is free. When the memory setting is automatic, packs with more than 100 mods get up to 6 GB, but never more than half of what the computer has
- Instances still play, change and delete after you copy the data folder, restore it from a backup or move it to another disk
- A second instance of the same version gets a name that is still free, and the list of instances stays a grid or a list as you left it
- When you remove an instance but keep its files, or back up a world, Axial says where they are and opens the folder
- When something fails, Axial says why, such as a full disk or a file in use, and what to do next. Changed settings and saved skins are confirmed only when they are really on disk
- The Linux package also starts on Ubuntu 22.04 and Debian 12. Games, the browser and the file manager no longer get Axial's own libraries, and an open folder no longer blocks its instance. Saving a skin as a file starts in a folder that you can write to
- The switches for Discord activity and anonymous usage stats are gone for now, because they did nothing in the published builds
- When the page in Axial's window crashes on Windows or Linux, it loads again. The Windows uninstaller says that deleting the application data deletes your worlds too

## [0.4.0-rc.7] - 2026-12-17

### Accounts
- Microsoft sign-in can survive future Mac launcher updates. If you used an earlier ad hoc build, sign in once after upgrading.

### Updates
- Axial checks the signed package name, platform and version before offering to install an update.
- On macOS and Linux, the current installation stays in place until the replacement is ready. If another installer has already changed it, restart Axial and check again.

## [0.4.0-rc.6] - 2026-11-17

### Discover
- Resource packs and shaders load again: a project published as more than one kind no longer fails the whole page, and says which kind it installs as
- Anything can be picked before an instance exists, modpacks included. A modpack becomes its own instance and takes the mods, resource packs and shaders picked with it; several modpacks become an instance each
- With a modpack picked, browsing shows only what runs on its loader and Minecraft version, and the bar names any pick that will not fit
- Modpacks, resource packs and shaders show their screenshot in the results
- A failed search says whether Modrinth could not be reached or sent something unreadable

### Look
- New logo: an axolotl, in the app, the icons and the download page; it takes the accent color you pick
- Vanilla, Fabric, Forge, NeoForge and Quilt marks redrawn as one set
- On an instance's cover, the select box and the play mark are drawn in the cover's own colours, and an unselected box is empty
- Covers no longer slide into place the first time one is selected

### Launch and runtime
- Launch preparation reuses verified game files, native libraries and Java runtimes, while rechecking changes before starting Minecraft
- Automatic memory allocation accounts for other active work, and historical Minecraft versions use the appropriate Java and JVM settings
- Java 8 can be provisioned from Eclipse Temurin, and Forge installers that use SRG processors are supported
- Interrupted stops and native-library cleanup retain recovery ownership, and startup failures preserve more useful diagnostic causes

### Fixes
- Account reads avoid repeated credential lookups and protect concurrent credential changes
- Startup distinguishes recovery still in progress from connection failures
- The update feed uses the platform identifiers requested by the current app

### Security
- Updated the bundled zlib dependency to fix a heap buffer overflow

## [0.4.0-rc.5] - 2026-11-02

### Distribution
- Axial updates itself: update packages are signed and announced at updates.axial.run, so only the first install meets the operating system's warning
- The download page at updates.axial.run picks the right file for the computer and shows, with pictures, exactly what to click when macOS, Windows or the browser warns
- The macOS disk image carries the same guide, and its button opens Privacy & Security directly
- Axial is available under the MIT license

## [0.4.0-rc.4] - 2026-11-02

### Onboarding
- First run takes two steps: sign in with Microsoft or pick an offline name and look, then choose a color and what runs in the background, with the player's 3D character alongside
- Memory starts at the system recommendation instead of being asked up front; anonymous stats stay off until turned on

### Mods and content
- Updates, disables and removals no longer leave an instance unable to start; Axial names the mods involved and offers to change them together
- Mods installed by a modpack are kept out of Update all
- Import .jar files into an instance and create instances from .mrpack files, by picking or dropping them, including packs not published on Modrinth
- A hand-added file that matches a mod is adopted instead of blocking its install; a different file can be replaced on request
- Installed mods show their icon, version, authors and modpack; new Resource packs and Shaders tabs
- Downloads lists recent failures with what failed and in which instance

### Performance
- Installs and launches are faster: on macOS a fresh vanilla 1.20.1 install went from about 100 s to 41 s, Forge from 43 s to 29 s, and launching from 1.7 s to 0.8 s

### Fixes
- A lost OpenGL context on Minecraft 26.x reports graphics as unavailable instead of a generic crash
- A saved custom Java path is shown again, the Mods pane refreshes after setup, and modpack set up honours the active version and loader filters
- A start stopped by a loader's incompatible-mods screen is recorded as a failed start with the reason
- Built-in shortcuts use Cmd instead of Ctrl on macOS, and shortcut hints show the platform's modifier symbols

### Security
- Updated tokio, libz-sys and p256 for RustSec advisories
- Builds use Node 26 LTS and pnpm 11.28.10, which fixes three pnpm advisories (GHSA-c59q-g84q-2gj5, GHSA-vq4v-j7r6-jq4m, GHSA-vx52-2968-3vc6)
- Rust dependencies refreshed to their latest compatible releases

### Release integrity
- Releases are exposed only after their version, notes, complete platform asset set, and checksums agree

### Distribution
- Source files keep LF line endings on every platform, so Windows packages build from the same checked bytes
- macOS apps are signed ad hoc as a whole bundle, so macOS offers Open Anyway instead of reporting a downloaded app as damaged

## [0.4.0-rc.1] - 2026-10-11

### App
- Replaced application orchestration with feature-owned install, launch, content, resource, and Performance workflows
- Preserved current-application operation recovery and profile reopen
- Restored original loader logos and native skin, screenshot, and world controls

### Breaking changes
- Start with a fresh application profile; predecessor profiles are not imported or upgraded

### Distribution
- Candidate packages bind their exact source, version, changelog, platform payloads, and checksums
- Unpublished release candidate; installed-platform acceptance, publisher trust, and signed installed updates remain release gates

## [0.4.0-dev.5] - 2026-07-15

### Distribution
- Native macOS disk images published alongside archived in-app update packages

## [0.4.0-dev.4] - 2026-07-15

### Distribution
- User-facing executables published alongside archived in-app update packages

### Interface
- Axial window decorations enabled on Linux

## [0.4.0-dev.3] - 2026-07-15

### Content
- Discover and install Modrinth mods, resource packs, shader packs, and modpacks
- Target existing instances or configure content while creating a new instance
- Dependency-aware, provenance-preserving installs, updates, and bulk removals

### Updates
- Update controls moved into the topbar with a streamlined download-and-restart flow
- Clearer queued-restart state while a game or download is still running
- In-app update archives added for Intel and Apple Silicon macOS

### Distribution
- Platform-specific update archives and checksums for Linux, Windows, and both macOS architectures

### Interface
- Unified instance card banners
- Removed the window-management permission prompt on startup
- Search-led Discover navigation with pagination, filters, trays, and pack previews

### Performance
- Cached create options return without blocking provider refreshes
- Deferred views warm during idle time with reduced paint and compositing work

## [0.4.0-dev.2] - 2026-07-11

### Updates
- Development release channel so dev builds can offer newer dev versions

## [0.4.0-dev.1] - 2026-07-11

### In-app updater
- Verified, staged update downloads that apply on restart
- semver-aware release comparison so pre-releases are offered correctly

### App
- Rebranded the project to Axial
- Rebuilt global settings on one auto-saving sheet layout
- Rebindable keyboard shortcuts with local overrides and conflict guard
- Native window chrome per platform

## [0.3.1] - 2026-04-02

### Maintenance
- Version bump and packaging fixes

## [0.3.0] - 2026-04-01

### Desktop app rewrite
- Migrated from a browser-served frontend to a native desktop app with Preact and signals
- Proper taskbar icon and rounded app icons on all platforms

### In-app updater
- Automatic update detection on startup and from settings

### Background music
- Optional background music with auto-mute when a game instance launches

### Stability
- Hardened loader installs, onboarding, and processor runtime
- Per-version loader install locks prevent concurrent corruption

## [0.2.0] - 2026-03-30

### Multi-instance launching
- Run multiple Minecraft instances simultaneously
- Per-instance session tracking with independent progress streams
- Resource warning when combined memory allocation exceeds system RAM

### Install queue
- Queued installs no longer silently drop the second request
- Sequential queue with per-instance sidebar progress

### Game output
- Timestamps on every log line and per-instance tags
- Instance filter to isolate one instance's output

### Stability and settings
- `-Xshare:auto` with automatic CDS archive repair on corruption
- JVM performance preset and theme now persist correctly
- In-app styled dialogs replace native alert/confirm/prompt
