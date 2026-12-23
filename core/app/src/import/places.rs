//! Where other launchers keep their data on each system.

use super::Launcher;
use std::path::PathBuf;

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
