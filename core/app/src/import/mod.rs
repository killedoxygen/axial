//! Moving in from other launchers. This module finds and reads their
//! instances; creating, copying, installing and recognising mods stay with
//! their owners. `docs/IMPORT.md` describes the formats and what comes along.
//!
//! Nothing here can write to another launcher's folder, and files that hold
//! sign-ins are never opened. What is read there is untrusted.

mod curseforge;
mod modrinth;
mod official;
mod outside;
pub(crate) mod payload;
mod places;
mod prism;
mod service;
mod settings;
#[cfg(test)]
mod tests;
mod world;

pub use service::{
    ImportError, ImportInstance, ImportLauncher, ImportProgress, ImportService, ImportState,
    StartImportRequest,
};

use crate::settings::InstanceSettings;
use axial_minecraft::LoaderComponentId;
use payload::Listed;
use serde::Serialize;
use std::{
    fmt,
    path::{Path, PathBuf},
};
use time::UtcDateTime;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Launcher {
    Prism,
    MultiMc,
    Modrinth,
    CurseForge,
    Minecraft,
}

impl Launcher {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Prism => "Prism Launcher",
            Self::MultiMc => "MultiMC",
            Self::Modrinth => "Modrinth App",
            Self::CurseForge => "CurseForge",
            Self::Minecraft => "Minecraft Launcher",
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
    /// Names come from foreign files, and Axial accepts 128 characters.
    fn new(launcher: Launcher, name: &str, path: &Path) -> Self {
        let name = name
            .chars()
            .filter(|character| !character.is_control())
            .take(120)
            .collect::<String>();
        Self {
            launcher,
            name: match name.trim() {
                "" => "Instance".to_owned(),
                name => name.to_owned(),
            },
            path: path.to_owned(),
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
    loader: Option<(LoaderComponentId, String)>,
}

impl Version {
    fn new(minecraft: String, loader: Option<(LoaderComponentId, &str)>) -> Result<Self, Problem> {
        let loader = loader
            .map(|(component, version)| (component, clean_loader_version(version, &minecraft)));
        let usable = |value: &str| {
            (1..=64).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() || byte == b' ')
                && !value.contains('|')
        };
        if usable(&minecraft) && loader.as_ref().is_none_or(|(_, version)| usable(version)) {
            Ok(Self { minecraft, loader })
        } else {
            Err(Problem::Damaged)
        }
    }
}

/// The loader behind the short names that launchers use.
fn component(name: &str) -> Result<LoaderComponentId, Problem> {
    use LoaderComponentId::{Fabric, Forge, NeoForge, Quilt};
    [Fabric, Forge, NeoForge, Quilt]
        .into_iter()
        .find(|component| component.short_key().eq_ignore_ascii_case(name))
        .ok_or_else(|| Problem::Loader(name.to_owned()))
}

/// Launchers add the game version to a loader version in different places:
/// `1.20.1-47.2.0`, `0.16.5-1.21.1` or `1.7.10-10.13.4.1614-1.7.10`.
fn clean_loader_version(version: &str, minecraft: &str) -> String {
    let version = version
        .strip_prefix(minecraft)
        .and_then(|rest| rest.strip_prefix('-'))
        .unwrap_or(version);
    version
        .strip_suffix(minecraft)
        .and_then(|rest| rest.strip_suffix('-'))
        .unwrap_or(version)
        .to_owned()
}

fn moment(seconds: i64) -> Option<String> {
    (seconds > 0)
        .then(|| UtcDateTime::from_unix_timestamp(seconds).ok())
        .flatten()
        .map(crate::timestamp::rfc3339)
}

/// Launchers write the first year of their calendar for "never".
fn played(date: Option<&str>) -> Option<String> {
    let date = crate::timestamp::parse(date?)?;
    (date.year() > 1970).then(|| crate::timestamp::rfc3339(date))
}

/// Why an instance cannot come along.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Problem {
    NoGameFolder,
    Damaged,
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
            Self::Loader(name) => format!("Axial can't install {name}."),
            Self::NotOffered(Version { minecraft, loader }) => match loader {
                None => format!("Axial can't install Minecraft {minecraft}."),
                Some((component, version)) => format!(
                    "Axial can't install {} {version} for Minecraft {minecraft}.",
                    component.display_name()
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

impl fmt::Display for Note {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StartCommands => {
                text.write_str("Its own start commands and system variables stayed behind.")
            }
            Self::Patches => text.write_str(
                "It changes the game's own files. Axial starts the unchanged game instead.",
            ),
            Self::JavaArguments => {
                text.write_str("Java arguments that Axial sets itself stayed behind.")
            }
            Self::Links(listed) => write!(
                text,
                "{} that only point to another place stayed behind: {listed}.",
                count(listed.count, "file")
            ),
            Self::UnusableNames(listed) => write!(
                text,
                "{} with a name that doesn't work on every system stayed behind: {listed}.",
                count(listed.count, "file")
            ),
            Self::SignIns(listed) => write!(
                text,
                "{} with sign-ins stayed behind: {listed}.",
                count(listed.count, "file")
            ),
            Self::SharedFolders(listed) => write!(
                text,
                "{} Axial doesn't know stayed behind: {listed}.",
                count(listed.count, "folder")
            ),
            Self::RepeatedMods(1) => {
                text.write_str("A switched-off mod that is also switched on stayed behind.")
            }
            Self::RepeatedMods(count) => write!(
                text,
                "{count} switched-off mods that are also switched on stayed behind."
            ),
            Self::UnknownMods(1) => {
                text.write_str("One mod isn't on Modrinth. It works, but Axial can't update it.")
            }
            Self::UnknownMods(count) => write!(
                text,
                "{count} mods aren't on Modrinth. They work, but Axial can't update them."
            ),
            Self::ModsNotChecked => text.write_str(
                "Axial couldn't reach Modrinth, so it can't update the mods of this instance.",
            ),
            Self::NotInstalled => {
                text.write_str("Its game version isn't installed yet. Use Install on the instance.")
            }
        }
    }
}

impl fmt::Display for Listed {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        text.write_str(&self.first.join(", "))?;
        match self.count - self.first.len() {
            0 => Ok(()),
            more => write!(text, " and {more} more"),
        }
    }
}

fn count(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}

fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / f64::from(1 << 20);
    if megabytes < 1024.0 {
        format!("{:.0} MB", megabytes.max(1.0))
    } else {
        format!("{:.1} GB", megabytes / 1024.0)
    }
}
