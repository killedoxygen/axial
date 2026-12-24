//! Where other launchers keep their instances, and what is in a folder.

use super::{
    Found, Launcher, described, minecraft, modrinth, notes::Notes, outside::Outside, prism,
};
use crate::{library::ApplicationRootPin, tasks::CancellationToken};
use std::{
    io,
    iter::{once, once_with},
    path::PathBuf,
};

/// The letter of this system in `PLACES`.
pub(super) const SYSTEM: char = if cfg!(windows) {
    'w'
} else if cfg!(target_os = "macos") {
    'm'
} else {
    'l'
};

/// The usual places on Windows (`w`), macOS (`m`) and Linux (`l`). Every path
/// begins with one of the user's folders.
const PLACES: &[(Launcher, &str, &str)] = {
    use Launcher::*;
    &[
        (Prism, "wml", "data/PrismLauncher"),
        (Modrinth, "wml", "data/ModrinthApp"),
        (Curseforge, "wml", "home/curseforge/minecraft/Instances"),
        (Curseforge, "ml", "documents/curseforge/minecraft/Instances"),
        (Curseforge, "w", "documents/Curse/Minecraft/Instances"),
        (Minecraft, "w", "data/.minecraft"),
        (Minecraft, "m", "data/minecraft"),
        (Minecraft, "l", "home/.minecraft"),
        (Minecraft, "l", "home/snap/minecraft-launcher/current"),
        (Multimc, "m", "programs/MultiMC.app/Data"),
        (Multimc, "l", "data/multimc"),
        (Multimc, "wl", "unpacked/MultiMC"),
        (Atlauncher, "w", "data/ATLauncher"),
        (Atlauncher, "m", "programs/ATLauncher.app/Contents/Java"),
        (Atlauncher, "l", "data/atlauncher"),
        (Atlauncher, "l", "home/.var/app/com.atlauncher.ATLauncher"),
        (Atlauncher, "wl", "unpacked/ATLauncher"),
        (Gdlauncher, "wml", "data/gdlauncher_carbon"),
        (Gdlauncher, "wml", "config/gdlauncher_next"),
        (Ftb, "w", "local/.ftba"),
        (Ftb, "m", "data/.ftba"),
        (Ftb, "l", "home/.ftba"),
        (Technic, "w", "data/.technic"),
        (Technic, "m", "data/technic"),
        (Technic, "l", "home/.technic"),
        (Tlauncher, "w", "data/.tlauncher"),
        (Tlauncher, "m", "data/tlauncher"),
        (Tlauncher, "l", "home/.tlauncher"),
        (Legacy, "w", "data/.tlauncher/legacy/Minecraft/game"),
        (Legacy, "l", "home/.var/app/ch.tlaun.TL/data/game"),
        (Sklauncher, "w", "data/.sklauncher/instances"),
        (Sklauncher, "m", "data/sklauncher/instances"),
        (Sklauncher, "l", "home/.sklauncher/instances"),
        (Hmcl, "w", "data/.hmcl"),
        (Hmcl, "ml", "data/hmcl"),
        (Xmcl, "wml", "config/xmcl"),
        (Polymc, "wml", "data/PolyMC"),
        (Ultimmc, "m", "programs/UltimMC.app/Data"),
        (Ultimmc, "wl", "unpacked/UltimMC"),
        (Elyprism, "wml", "data/ElyPrismLauncher"),
        (Freesm, "wml", "data/FreesmLauncher"),
        (Fjord, "wml", "data/FjordLauncher"),
        (Quantum, "wml", "data/QuantumLauncher"),
        (Pandora, "wml", "data/PandoraLauncher"),
    ]
};

/// Flatpak gives these the same folders again inside one of its own.
const FLATPAKS: [(Launcher, &str); 7] = [
    (Launcher::Prism, "org.prismlauncher.PrismLauncher"),
    (Launcher::Modrinth, "com.modrinth.ModrinthApp"),
    (Launcher::Minecraft, "com.mojang.Minecraft"),
    (Launcher::Gdlauncher, "io.gdevs.GDLauncher"),
    (Launcher::Xmcl, "app.xmcl.voxelum"),
    (Launcher::Polymc, "org.polymc.PolyMC"),
    (Launcher::Pandora, "com.moulberry.PandoraLauncher"),
];

/// Folders inside a launcher's own that lead to its instances. Portable
/// installs and `MultiMC.app` keep them deeper.
const INNER: [&str; 8] = [
    "instances",
    "Instances",
    "modpacks",
    "data",
    "Data",
    "UserData",
    "minecraft",
    ".minecraft",
];
/// How many of those lie inside each other, as in `data/instances`.
const DEPTH: usize = 2;

/// The folders of this user that launchers build their own paths from.
#[derive(Clone, Debug)]
pub(crate) struct UserFolders {
    pub home: PathBuf,
    /// `%APPDATA%`, `~/Library/Application Support` or `$XDG_DATA_HOME`.
    pub data: PathBuf,
    /// The same, but `$XDG_CONFIG_HOME` on Linux.
    pub config: PathBuf,
    /// The same, but `%LOCALAPPDATA%` on Windows.
    pub local: PathBuf,
    pub documents: PathBuf,
}

impl UserFolders {
    pub(crate) fn current() -> Option<Self> {
        let home = dirs::home_dir()?;
        Some(Self {
            data: dirs::data_dir()?,
            config: dirs::config_dir()?,
            local: dirs::data_local_dir()?,
            documents: dirs::document_dir().unwrap_or_else(|| home.join("Documents")),
            home,
        })
    }

    /// Where a launcher in a Flatpak finds the same folders.
    fn sandboxed(&self, id: &str) -> Self {
        let home = self.home.join(".var/app").join(id);
        Self {
            data: home.join("data"),
            config: home.join("config"),
            local: home.join("data"),
            documents: self.documents.clone(),
            home,
        }
    }

    fn resolve(&self, path: &str) -> Vec<PathBuf> {
        let (first, rest) = path.split_once('/').expect("a place lies in a folder");
        let home = |name: &str| self.home.join(name);
        let folders = match first {
            "home" => vec![self.home.clone()],
            "data" => vec![self.data.clone()],
            "config" => vec![self.config.clone()],
            "local" => vec![self.local.clone()],
            "documents" => vec![self.documents.clone()],
            "programs" => vec!["/Applications".into(), home("Applications")],
            // Without an installer, people put a launcher anywhere.
            "unpacked" => vec![
                self.home.clone(),
                home("Desktop"),
                home("Downloads"),
                self.documents.clone(),
            ],
            _ => unreachable!("a folder without a meaning"),
        };
        folders.iter().map(|folder| folder.join(rest)).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub launcher: Launcher,
    path: PathBuf,
    /// macOS asks the player before an app may open Documents. That question
    /// must have a reason: a folder that only this launcher makes.
    reason: Option<PathBuf>,
}

impl Place {
    /// macOS would ask the player before this place opens.
    pub(super) fn asks(&self) -> bool {
        self.reason.is_some()
    }

    pub(super) fn has_reason(&self) -> bool {
        self.reason.as_ref().is_none_or(|sign| sign.exists())
    }
}

pub(super) fn known(system: char, user: &UserFolders) -> Vec<Place> {
    let places = |only: Option<Launcher>, user: &UserFolders| {
        let here = PLACES.iter().filter(|(launcher, systems, _)| {
            systems.contains(system) && only.is_none_or(|only| only == *launcher)
        });
        here.flat_map(|(launcher, _, path)| {
            let asks = system == 'm' && path.starts_with("documents/");
            user.resolve(path).into_iter().map(move |path| Place {
                launcher: *launcher,
                path,
                reason: asks.then(|| user.data.join("CurseForge")),
            })
        })
        .collect::<Vec<_>>()
    };
    let mut known = places(None, user);
    if system == 'l' {
        let flatpaks = FLATPAKS.iter();
        known.extend(flatpaks.flat_map(|(id, name)| places(Some(*id), &user.sandboxed(name))));
    }
    known
}

/// Everything in these places, and the launchers whose folder cannot be read.
pub(super) fn search<'a>(
    root: &ApplicationRootPin,
    places: impl IntoIterator<Item = &'a Place>,
    cancel: &CancellationToken,
) -> (Vec<Found>, Vec<(Launcher, &'static str)>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    for place in places {
        if cancel.is_cancelled() {
            break;
        }
        let read = Outside::open(root, &place.path).and_then(|folder| {
            let all = launcher(&folder, place.launcher, DEPTH)?;
            Ok(if all.is_empty() {
                undescribed(&folder, place.launcher)
            } else {
                all
            })
        });
        match read {
            Ok(instances) => found.extend(instances),
            Err(error) => match error.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {}
                io::ErrorKind::PermissionDenied => problems.push((
                    place.launcher,
                    "Your system doesn't let Axial open its folder.",
                )),
                _ => problems.push((
                    place.launcher,
                    "Its files are damaged, or from a version that Axial doesn't know yet.",
                )),
            },
        }
    }
    (found, problems)
}

/// The player may point at a launcher, at its instances or at one of them. A
/// launcher knows its instances best, so one around the folder is asked before
/// the folder itself.
pub(super) fn chosen(folder: &Outside) -> Vec<Found> {
    let around = folder.path().ancestors().skip(1).take(3);
    let around = around
        .filter_map(|path| folder.elsewhere(path).ok())
        .collect::<Vec<_>>();
    let inside = |mut found: Vec<Found>| {
        found.retain(|found| found.path.starts_with(folder.path()));
        found
    };
    let list = |folder: &Outside| {
        listed(folder)
            .and_then(Result::ok)
            .or_else(|| minecraft::instances(folder, Launcher::Folder))
            .unwrap_or_default()
    };
    let one = |folder: &Outside| Vec::from_iter(one(folder, Launcher::Folder));
    once_with(|| launcher(folder, Launcher::Folder, DEPTH).unwrap_or_default())
        .chain(around.iter().map(|around| inside(list(around))))
        .chain(
            once(folder)
                .chain(&around)
                .map(|folder| inside(one(folder))),
        )
        .chain(once_with(|| undescribed(folder, Launcher::Folder)))
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

/// Everything a launcher keeps in this folder and in those it leads to.
fn launcher(folder: &Outside, expected: Launcher, depth: usize) -> io::Result<Vec<Found>> {
    if let Some(found) = listed(folder) {
        return found;
    }
    let mut found = Vec::new();
    let mut deeper = moved(folder);
    for inner in folder.folders()? {
        match one(&inner, expected) {
            Some(instance) => found.push(instance),
            None if INNER.contains(&&*inner.folder_name()) => deeper.push(inner),
            None => {}
        }
    }
    for inner in deeper.iter().filter(|_| depth > 0) {
        match one(inner, expected) {
            Some(instance) => found.push(instance),
            None => found.extend(launcher(inner, expected, depth - 1).unwrap_or_default()),
        }
    }
    // Some launchers keep the game's versions beside instances of their own.
    if found.is_empty() || folder.has_folder("saves") {
        found.extend(minecraft::instances(folder, expected).unwrap_or_default());
    }
    Ok(found)
}

/// Launchers that keep a list of their instances.
fn listed(folder: &Outside) -> Option<io::Result<Vec<Found>>> {
    prism::instances(folder).or_else(|| modrinth::instances(folder))
}

/// An instance that describes itself.
fn one(folder: &Outside, expected: Launcher) -> Option<Found> {
    prism::instance(folder).or_else(|| described::instance(folder, expected))
}

/// Game folders without any description: this one, or those in it.
fn undescribed(folder: &Outside, launcher: Launcher) -> Vec<Found> {
    let game = |folder: &Outside| described::game(folder, launcher);
    game(folder).map_or_else(
        || {
            let inner = folder.folders().unwrap_or_default();
            inner.iter().filter_map(game).collect()
        },
        |found| vec![found],
    )
}

/// Folders that the launcher here was told to use instead, or as well.
fn moved(folder: &Outside) -> Vec<Outside> {
    type Paths = Vec<String>;
    let all = folder.notes("instances.json").get::<Paths>("instances");
    let mut paths = all.unwrap_or_default();
    for file in [
        "root",                  // X Minecraft Launcher
        "qldir.txt",             // QuantumLauncher
        "runtime_path_override", // GDLauncher
        "override.data",         // GDLauncher before 2.0
    ] {
        paths.extend(folder.text(file).ok());
    }
    if let Ok(ftb) = folder.folder("storage") {
        paths.extend(ftb.notes("settings.json").text("instanceLocation"));
    }
    if let Ok(hmcl) = folder.folder("config") {
        for file in ["user-game-directories.json", "game-directories.json"] {
            let games = hmcl.notes(file).get::<Vec<Notes>>("directories");
            paths.extend(games.iter().flatten().filter_map(|game| game.text("path")));
        }
    }
    // TLauncher and Legacy Launcher
    for file in ["tlauncher-2.0.properties", "legacy.properties"] {
        let text = folder.text(file).unwrap_or_default();
        let game = |line: &str| line.strip_prefix("minecraft.gamedir=").map(prism::unescape);
        paths.extend(text.lines().find_map(game));
    }
    paths
        .iter()
        .filter_map(|path| folder.elsewhere(&folder.path().join(path.trim())).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(system: char) -> Vec<Place> {
        let user = UserFolders {
            home: "/u".into(),
            data: "/u/data".into(),
            config: "/u/config".into(),
            local: "/u/local".into(),
            documents: "/u/Documents".into(),
        };
        known(system, &user)
    }

    #[test]
    fn every_system_has_its_own_locations() {
        let paths = |system, launcher| {
            places(system)
                .into_iter()
                .filter(|place| place.launcher == launcher)
                .map(|place| place.path.to_string_lossy().replace('\\', "/"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths('l', Launcher::Prism),
            [
                "/u/data/PrismLauncher",
                "/u/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"
            ]
        );
        assert_eq!(paths('m', Launcher::Minecraft), ["/u/data/minecraft"]);
        assert_eq!(
            paths('w', Launcher::Multimc),
            [
                "/u/MultiMC",
                "/u/Desktop/MultiMC",
                "/u/Downloads/MultiMC",
                "/u/Documents/MultiMC"
            ]
        );
        assert_eq!(
            paths('m', Launcher::Multimc),
            [
                "/Applications/MultiMC.app/Data",
                "/u/Applications/MultiMC.app/Data"
            ]
        );
    }

    #[test]
    fn folders_that_a_mac_guards_are_only_opened_for_a_reason() {
        let guarded = |place: &Place| {
            let mut folders = ["Documents", "Desktop", "Downloads"].iter();
            folders.any(|folder| place.path.starts_with(PathBuf::from("/u").join(folder)))
        };
        for place in places('m') {
            assert_eq!(place.asks(), guarded(&place), "{place:?}");
        }
        assert!(!places('l').iter().any(Place::asks));
    }
}
