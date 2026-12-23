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

use axial_minecraft::LoaderComponentId;
use payload::{LeftBehind, Listed};
use serde::Serialize;
use settings::Settings;
use std::{fmt, path::PathBuf};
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
    version: Version,
    last_played: Option<String>,
    settings: Settings,
    shared: Option<Shared>,
    notes: Vec<Note>,
}

impl Found {
    fn new(launcher: Launcher, name: String, path: PathBuf) -> Self {
        Self {
            launcher,
            name,
            path,
            version: Version::Unknown(Problem::Damaged),
            last_played: None,
            settings: Settings::default(),
            shared: None,
            notes: Vec::new(),
        }
    }

    /// Names come from foreign files, and Axial accepts 128 characters.
    fn tidy(mut self) -> Self {
        let name = self
            .name
            .chars()
            .filter(|character| !character.is_control())
            .take(120)
            .collect::<String>();
        self.name = match name.trim() {
            "" => "Instance".to_owned(),
            name => name.to_owned(),
        };
        if settings::drop_refused(&mut self.settings) {
            self.notes.push(Note::JavaArguments);
        }
        if !self.settings.java_arguments.is_empty() {
            self.notes.push(Note::OwnJavaArguments);
        }
        self
    }
}

/// What one installation brings along from a folder it shares with others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Shared {
    worlds: Vec<String>,
    /// Screenshots and other things that belong to no version.
    rest: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Version {
    Known {
        minecraft: String,
        loader: Option<(LoaderComponentId, String)>,
    },
    Unknown(Problem),
}

impl Version {
    fn known(
        minecraft: String,
        loader: Option<(LoaderComponentId, String)>,
    ) -> Result<Self, Problem> {
        let usable = |value: &str| {
            (1..=64).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() || byte == b' ')
                && !value.contains('|')
        };
        if usable(&minecraft) && loader.as_ref().is_none_or(|(_, version)| usable(version)) {
            Ok(Self::Known { minecraft, loader })
        } else {
            Err(Problem::Damaged)
        }
    }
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

/// Why an instance cannot come along.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Problem {
    NoGameFolder,
    Damaged,
    Loader(String),
    NotOffered {
        minecraft: String,
        loader: Option<(LoaderComponentId, String)>,
    },
    Offline,
    NoSpace {
        needed: u64,
        free: u64,
    },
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
            Self::NotOffered {
                minecraft,
                loader: None,
            } => format!("Axial can't install Minecraft {minecraft}."),
            Self::NotOffered {
                minecraft,
                loader: Some((component, version)),
            } => format!(
                "Axial can't install {} {version} for Minecraft {minecraft}.",
                component.display_name()
            ),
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
    OwnJavaArguments,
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
    fn from_left_behind(left: &LeftBehind) -> Vec<Self> {
        let listed = |listed: &Listed, note: fn(Listed) -> Self| {
            (listed.count > 0).then(|| note(listed.clone()))
        };
        [
            listed(&left.links, Self::Links),
            listed(&left.unusable_names, Self::UnusableNames),
            listed(&left.sign_ins, Self::SignIns),
            listed(&left.shared_folders, Self::SharedFolders),
            (left.repeated_mods.count > 0).then_some(Self::RepeatedMods(left.repeated_mods.count)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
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
            Self::OwnJavaArguments => text.write_str(
                "Its own Java arguments came along. They turn off Axial's faster start.",
            ),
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
