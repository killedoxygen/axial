//! Moving in from other launchers. This module finds and reads their
//! instances; creating, copying, installing and recognising mods stay with
//! their owners. `docs/IMPORT.md` describes the formats and what comes along.
//!
//! Nothing here can write to another launcher's folder, and files that hold
//! sign-ins are never opened. What is read there is untrusted.

mod described;
mod downloads;
mod minecraft;
mod modrinth;
mod notes;
mod outside;
pub(crate) mod payload;
mod places;
mod prism;
mod service;
mod settings;
#[cfg(test)]
mod tests;
mod version_file;
mod world;

pub use service::{
    ImportError, ImportInstance, ImportLauncher, ImportProgress, ImportService, ImportState,
    StartImportRequest,
};

use crate::{files::ScopedDirectory, library::GenerationPin, settings::InstanceSettings};
use axial_minecraft::LoaderComponentId;
use outside::Outside;
use payload::Listed;
use serde::Serialize;
use std::path::PathBuf;
use time::UtcDateTime;
use ts_rs::TS;
use version_file::VersionFile;

/// In the order in which the player sees them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Launcher {
    Prism,
    Modrinth,
    Curseforge,
    Minecraft,
    Multimc,
    Atlauncher,
    Gdlauncher,
    Ftb,
    Technic,
    Tlauncher,
    Legacy,
    Sklauncher,
    Hmcl,
    Pcl,
    Xmcl,
    Polymc,
    Ultimmc,
    Elyprism,
    Freesm,
    Fjord,
    Quantum,
    Pandora,
    /// A game folder whose launcher is not known.
    Folder,
}

impl Launcher {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Prism => "Prism Launcher",
            Self::Modrinth => "Modrinth App",
            Self::Curseforge => "CurseForge",
            Self::Minecraft => "Minecraft Launcher",
            Self::Multimc => "MultiMC",
            Self::Atlauncher => "ATLauncher",
            Self::Gdlauncher => "GDLauncher",
            Self::Ftb => "FTB App",
            Self::Technic => "Technic Launcher",
            Self::Tlauncher => "TLauncher",
            Self::Legacy => "Legacy Launcher",
            Self::Sklauncher => "SKlauncher",
            Self::Hmcl => "HMCL",
            Self::Pcl => "PCL",
            Self::Xmcl => "X Minecraft Launcher",
            Self::Polymc => "PolyMC",
            Self::Ultimmc => "UltimMC",
            Self::Elyprism => "ElyPrismLauncher",
            Self::Freesm => "Freesm Launcher",
            Self::Fjord => "Fjord Launcher",
            Self::Quantum => "QuantumLauncher",
            Self::Pandora => "Pandora Launcher",
            Self::Folder => "Minecraft folder",
        }
    }
}

/// An instance as another launcher describes it.
#[derive(Clone, Debug)]
struct Found {
    launcher: Launcher,
    name: String,
    /// The game folder. Several installations of the official launcher share one.
    path: PathBuf,
    picture: Option<PathBuf>,
    version: Result<Version, Problem>,
    last_played: Option<String>,
    settings: InstanceSettings,
    shared: Option<Shared>,
    notes: Vec<Note>,
}

impl Found {
    /// Without a name of its own, an instance has the name of its folder.
    fn new(launcher: Launcher, name: Option<String>, folder: &Outside) -> Self {
        // Names come from foreign files, and Axial accepts 128 characters.
        let name = name
            .unwrap_or_else(|| folder.folder_name())
            .chars()
            .filter(|character| !character.is_control())
            .take(120)
            .collect::<String>();
        Self {
            launcher,
            name: match name.trim().trim_start_matches('.') {
                "" => "Instance".to_owned(),
                name => name.to_owned(),
            },
            path: folder.path().to_owned(),
            picture: None,
            version: Err(Problem::Damaged),
            last_played: None,
            settings: InstanceSettings {
                auto_optimize: true,
                ..Default::default()
            },
            shared: None,
            notes: Vec::new(),
        }
    }

    /// Takes over the game version and the loader in the launcher's words.
    fn uses(&mut self, minecraft: Option<String>, loader: Option<Loader>) {
        let is = |name: &str| {
            let loader = loader.as_ref();
            loader.is_some_and(|(loader, _)| loader.eq_ignore_ascii_case(name))
        };
        if is("optifine") {
            self.notes.push(Note::OptiFine);
        }
        let plain = is("optifine") || is("vanilla");
        let loader = loader.filter(|_| !plain);
        self.version = minecraft
            .ok_or(Problem::Damaged)
            .and_then(|minecraft| Version::new(minecraft, loader));
    }

    fn starts(&mut self, file: &VersionFile) {
        let (minecraft, loader) = file.uses();
        self.uses(minecraft, loader);
        if file.optifine() {
            self.notes.push(Note::OptiFine);
        }
    }

    /// The game folder lies in the instance's folder.
    fn plays_in(mut self, folder: &Outside, names: &[&str]) -> Self {
        match names.iter().find_map(|name| folder.folder(name).ok()) {
            Some(game) => self.path = game.path().to_owned(),
            None => self.version = Err(Problem::NoGameFolder),
        }
        self
    }
}

/// What the game and its loader wrote into one of Axial's own instances.
pub(crate) struct OwnGame {
    pub minecraft: String,
    pub loader: Option<(LoaderComponentId, String)>,
    pub last_played: Option<String>,
}

pub(crate) fn own_game(folder: &ScopedDirectory, root: &GenerationPin) -> Option<OwnGame> {
    let folder = Outside::own(folder, root).ok()?;
    let found = described::game(&folder, Launcher::Folder)?;
    let Version { minecraft, loader } = found.version.ok()?;
    Some(OwnGame {
        minecraft,
        loader,
        last_played: found.last_played,
    })
}

/// What one installation brings along from a folder it shares with others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Shared {
    worlds: Vec<String>,
    /// Screenshots and other things that belong to no version.
    rest: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Version {
    minecraft: String,
    /// An empty version stands for the newest one.
    loader: Option<(LoaderComponentId, String)>,
}

/// A loader's name and version as launchers write them. Without a version the
/// newest one is meant.
type Loader = (String, String);

/// The names that launchers use, in one spelling or another.
const LOADERS: [&str; 4] = ["neoforge", "fabric", "quilt", "forge"];

impl Version {
    fn new(minecraft: String, loader: Option<Loader>) -> Result<Self, Problem> {
        let loader = loader
            .map(|(name, version)| {
                use LoaderComponentId::{Fabric, Forge, NeoForge, Quilt};
                [Fabric, Forge, NeoForge, Quilt]
                    .into_iter()
                    .find(|component| component.short_key().eq_ignore_ascii_case(&name))
                    .map(|component| (component, loader_version(&version, &minecraft)))
                    .ok_or(Problem::Loader(name))
            })
            .transpose()?;
        let usable = |value: &str| {
            value.len() <= 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() || byte == b' ')
                && !value.contains('|')
        };
        if !minecraft.is_empty()
            && usable(&minecraft)
            && loader.as_ref().is_none_or(|(_, version)| usable(version))
        {
            Ok(Self { minecraft, loader })
        } else {
            Err(Problem::Damaged)
        }
    }
}

/// Launchers add the game version to a loader version in different places:
/// `1.20.1-47.2.0`, `0.16.5-1.21.1` or `1.7.10-10.13.4.1614-1.7.10`.
fn loader_version(version: &str, minecraft: &str) -> String {
    let parts = version.split('-').filter(|part| *part != minecraft);
    parts.collect::<Vec<_>>().join("-")
}

/// Takes a name like `forge-36.2.22`, `1.20.1-forge-47.2.0` or
/// `fabric-loader-1.21.1-0.16.5` apart.
fn named_loader(name: &str, minecraft: &str) -> Loader {
    let loader = LOADERS.iter().find(|loader| name.contains(*loader));
    let Some(loader) = loader else {
        return (name.to_owned(), String::new());
    };
    let version = name
        .split('-')
        .map(|part| part.strip_prefix(loader).unwrap_or(part))
        .filter(|part| !["", "loader", minecraft].contains(part));
    let version = version.collect::<Vec<_>>().join("-");
    ((*loader).to_owned(), version)
}

fn moment(seconds: i64) -> Option<String> {
    (seconds > 0)
        .then(|| UtcDateTime::from_unix_timestamp(seconds).ok())
        .flatten()
        .map(crate::timestamp::rfc3339)
}

/// Launchers write the first year of their calendar for "never".
fn played(date: &str) -> Option<String> {
    let date = crate::timestamp::parse(date)?;
    (date.year() > 1970).then(|| crate::timestamp::rfc3339(date))
}

/// Why an instance cannot come along.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Problem {
    NoGameFolder,
    Damaged,
    Unknown,
    Loader(String),
    NotOffered(Version),
    Offline,
    NoSpace { needed: u64, free: u64 },
    Unreadable(String),
    Changed,
    Failed,
    Unsettled,
}

impl Problem {
    fn text(&self, launcher: Launcher) -> String {
        let launcher = launcher.name();
        match self {
            Self::NoGameFolder => "Its game folder is missing.".into(),
            Self::Damaged => format!("{launcher}'s own notes about it are damaged."),
            Self::Unknown => "Axial can't tell which version of the game it uses.".into(),
            Self::Loader(name) => format!("Axial can't install {name}."),
            Self::NotOffered(Version { minecraft, loader }) => match loader {
                None => format!("Axial can't install Minecraft {minecraft}."),
                Some((component, version)) => format!(
                    "Axial can't install {} for Minecraft {minecraft}.",
                    [component.display_name(), version].join(" ").trim_end()
                ),
            },
            Self::Offline => {
                "Axial couldn't look up its version. Check your connection and try again.".into()
            }
            Self::NoSpace { needed, free } => format!(
                "It needs {} and only {} is free.",
                size(*needed),
                size(*free)
            ),
            Self::Unreadable(path) => {
                format!("{path} can't be read. Close the game in {launcher} and try again.")
            }
            Self::Changed => format!(
                "It changed while Axial was copying it. Close the game in {launcher} and try again."
            ),
            Self::Failed => "Axial couldn't create it. Nothing was left behind.".into(),
            Self::Unsettled => {
                "Axial couldn't finish it and removes the rest at the next start.".into()
            }
        }
    }
}

/// Something that did not come along with an instance that did.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Note {
    StartCommands,
    Patches,
    OptiFine,
    JavaArguments,
    Links(Listed),
    UnusableNames(Listed),
    SignIns(Listed),
    SharedFolders(Listed),
    RepeatedMods(usize),
    UnknownMods(usize),
    ModsNotChecked,
    NotInstalled,
}

impl Note {
    fn text(&self) -> String {
        match self {
            Self::StartCommands => {
                "Its own start commands and system variables stayed behind.".into()
            }
            Self::Patches => {
                "It changes the game's own files. Axial starts the unchanged game instead.".into()
            }
            Self::OptiFine => "OptiFine isn't part of Axial, so it stayed behind.".into(),
            Self::JavaArguments => "Java arguments that Axial sets itself stayed behind.".into(),
            Self::Links(files) => files.stayed("file", "that only point to another place"),
            Self::UnusableNames(files) => {
                files.stayed("file", "with a name that doesn't work on every system")
            }
            Self::SignIns(files) => files.stayed("file", "with sign-ins"),
            Self::SharedFolders(folders) => folders.stayed("folder", "Axial doesn't know"),
            Self::RepeatedMods(1) => {
                "A switched-off mod that is also switched on stayed behind.".into()
            }
            Self::RepeatedMods(count) => {
                format!("{count} switched-off mods that are also switched on stayed behind.")
            }
            Self::UnknownMods(1) => {
                "One mod isn't on Modrinth. It works, but Axial can't update it.".into()
            }
            Self::UnknownMods(count) => {
                format!("{count} mods aren't on Modrinth. They work, but Axial can't update them.")
            }
            Self::ModsNotChecked => {
                "Axial couldn't reach Modrinth, so it can't update the mods of this instance."
                    .into()
            }
            Self::NotInstalled => {
                "Its game version isn't installed yet. Use Install on the instance.".into()
            }
        }
    }
}

impl Listed {
    fn stayed(&self, kind: &str, what: &str) -> String {
        let Self { count, first } = self;
        let plural = if *count == 1 { "" } else { "s" };
        let more = match count - first.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        let names = first.join(", ");
        format!("{count} {kind}{plural} {what} stayed behind: {names}{more}.")
    }
}

fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / f64::from(1 << 20);
    if megabytes < 1024.0 {
        format!("{:.0} MB", megabytes.max(1.0))
    } else {
        format!("{:.1} GB", megabytes / 1024.0)
    }
}
