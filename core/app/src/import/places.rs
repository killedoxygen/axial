//! Where other launchers keep their instances, and what is in a folder.

use super::{Found, Launcher, curseforge, modrinth, official, outside::Outside, prism};
use crate::{library::ApplicationRootPin, tasks::CancellationToken};
use axial_fs::EntryKind;
use std::{io, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum System {
    Windows,
    Mac,
    Linux,
}

impl System {
    pub(super) const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

/// The folders of this user that launchers build their own paths from.
#[derive(Clone, Debug)]
pub(crate) struct UserFolders {
    pub home: PathBuf,
    /// `%APPDATA%`, `~/Library/Application Support` or `$XDG_DATA_HOME`.
    pub data: PathBuf,
    pub documents: PathBuf,
}

impl UserFolders {
    pub(crate) fn current() -> Option<Self> {
        let home = dirs::home_dir()?;
        Some(Self {
            data: if cfg!(windows) {
                dirs::config_dir()?
            } else {
                dirs::data_dir()?
            },
            documents: dirs::document_dir().unwrap_or_else(|| home.join("Documents")),
            home,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub launcher: Launcher,
    pub path: PathBuf,
    /// Looked at only when one of these exists, unless there are none. macOS
    /// asks the player before an app may open Documents, so that question must
    /// have a reason.
    pub only_with: Vec<PathBuf>,
}

pub(super) fn known(system: System, user: &UserFolders) -> Vec<Place> {
    use Launcher::{CurseForge, Minecraft, Modrinth, MultiMc, Prism};
    let UserFolders {
        home,
        data,
        documents,
    } = user;
    let flatpak = |id: &str| home.join(".var/app").join(id);
    let curse = |root: &PathBuf| root.join("curseforge").join("minecraft").join("Instances");
    let mut places = vec![
        (Prism, data.join("PrismLauncher")),
        (Modrinth, data.join("ModrinthApp")),
    ];
    match system {
        System::Windows => places.extend([
            (CurseForge, curse(home)),
            (
                CurseForge,
                documents.join("Curse").join("Minecraft").join("Instances"),
            ),
            (Minecraft, data.join(".minecraft")),
        ]),
        System::Mac => places.extend([
            (MultiMc, PathBuf::from("/Applications/MultiMC.app/Data")),
            (MultiMc, home.join("Applications/MultiMC.app/Data")),
            (CurseForge, curse(home)),
            (CurseForge, curse(documents)),
            (Minecraft, data.join("minecraft")),
        ]),
        System::Linux => places.extend([
            (
                Prism,
                flatpak("org.prismlauncher.PrismLauncher").join("data/PrismLauncher"),
            ),
            (MultiMc, data.join("multimc")),
            (
                Modrinth,
                flatpak("com.modrinth.ModrinthApp").join("data/ModrinthApp"),
            ),
            (CurseForge, curse(home)),
            (CurseForge, curse(documents)),
            (Minecraft, home.join(".minecraft")),
            (
                Minecraft,
                flatpak("com.mojang.Minecraft").join(".minecraft"),
            ),
        ]),
    }
    places
        .into_iter()
        .map(|(launcher, path)| Place {
            only_with: if system == System::Mac && path.starts_with(documents) {
                vec![
                    data.join("CurseForge"),
                    PathBuf::from("/Applications/CurseForge.app"),
                ]
            } else {
                Vec::new()
            },
            launcher,
            path,
        })
        .collect()
}

impl Place {
    /// macOS would ask the player before this place opens.
    pub(super) fn asks(&self) -> bool {
        !self.only_with.is_empty()
    }

    pub(super) fn has_reason(&self) -> bool {
        !self.asks() || self.only_with.iter().any(|sign| sign.exists())
    }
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
            let all = launcher(&folder)?;
            if all.is_empty() {
                several(&folder)
            } else {
                Ok(all)
            }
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
/// launcher knows its instances best, so one around the folder is asked first.
pub(super) fn chosen(folder: &Outside) -> Vec<Found> {
    let any = |found: io::Result<Vec<Found>>| found.ok().filter(|found| !found.is_empty());
    let above = folder.path().ancestors().skip(1).take(3);
    let above = above
        .filter_map(|path| folder.elsewhere(path).ok())
        .collect::<Vec<_>>();
    let inside = |found: Vec<Found>| {
        let inside = |found: &Found| found.path.starts_with(folder.path());
        any(Ok(found.into_iter().filter(inside).collect()))
    };
    // Portable installs, `MultiMC.app` and CurseForge keep them deeper.
    let deeper = [
        "UserData",
        "Data",
        "Instances",
        "instances",
        "minecraft",
        ".minecraft",
    ]
    .iter()
    .filter_map(|name| folder.folder(name).ok())
    .collect::<Vec<_>>();
    any(launcher(folder))
        .or_else(|| above.iter().find_map(|above| inside(any(launcher(above))?)))
        .or_else(|| one(folder).map(|one| vec![one]))
        .or_else(|| above.iter().find_map(|above| inside(vec![one(above)?])))
        .or_else(|| deeper.iter().find_map(|deeper| any(launcher(deeper))))
        .or_else(|| any(several(folder)))
        .or_else(|| deeper.iter().find_map(|deeper| any(several(deeper))))
        .unwrap_or_default()
}

/// All instances of the launcher that this folder belongs to.
fn launcher(folder: &Outside) -> io::Result<Vec<Found>> {
    if prism::is_root(folder) {
        prism::instances(folder)
    } else if modrinth::is_root(folder) {
        modrinth::instances(folder)
    } else if official::is_root(folder) {
        official::instances(folder)
    } else {
        Ok(Vec::new())
    }
}

/// An instance that describes itself.
fn one(folder: &Outside) -> Option<Found> {
    if prism::is_instance(folder) {
        Some(prism::instance(folder))
    } else {
        curseforge::is_instance(folder).then(|| curseforge::instance(folder))
    }
}

fn several(folder: &Outside) -> io::Result<Vec<Found>> {
    Ok(folder
        .names(EntryKind::Directory)?
        .iter()
        .filter_map(|name| one(&folder.folder(name).ok()?))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(system: System, launcher: Launcher) -> Vec<String> {
        let user = UserFolders {
            home: "/u".into(),
            data: "/u/data".into(),
            documents: "/u/Documents".into(),
        };
        known(system, &user)
            .into_iter()
            .filter(|place| place.launcher == launcher)
            .map(|place| place.path.to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn every_system_knows_its_sandboxed_and_older_locations() {
        assert_eq!(
            paths(System::Linux, Launcher::Prism),
            [
                "/u/data/PrismLauncher",
                "/u/.var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"
            ]
        );
        assert_eq!(
            paths(System::Linux, Launcher::Minecraft),
            [
                "/u/.minecraft",
                "/u/.var/app/com.mojang.Minecraft/.minecraft"
            ]
        );
        assert_eq!(
            paths(System::Windows, Launcher::CurseForge),
            [
                "/u/curseforge/minecraft/Instances",
                "/u/Documents/Curse/Minecraft/Instances"
            ]
        );
        assert_eq!(
            paths(System::Mac, Launcher::Minecraft),
            ["/u/data/minecraft"]
        );
    }

    #[test]
    fn documents_on_a_mac_are_only_opened_for_a_reason() {
        let user = UserFolders {
            home: "/u".into(),
            data: "/u/data".into(),
            documents: "/u/Documents".into(),
        };
        for place in known(System::Mac, &user) {
            assert_eq!(
                !place.only_with.is_empty(),
                place.path.starts_with("/u/Documents"),
                "{place:?}"
            );
        }
        assert!(
            known(System::Linux, &user)
                .iter()
                .all(|place| place.only_with.is_empty())
        );
    }
}
