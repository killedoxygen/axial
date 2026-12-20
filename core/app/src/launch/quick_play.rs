//! Use only the target switches advertised by the installed game. The independent
//! Quick Play history switch stays off, so the game needs no launcher log path.
use super::coordinator::LaunchError;
use crate::resources::worlds::world_name;
use axial_minecraft::VersionJson;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuickPlay {
    World { name: String },
    Server { address: String },
}

const WORLD: &str = "--quickPlaySingleplayer";
const SERVER: &str = "--quickPlayMultiplayer";

pub(super) fn supported(version: &VersionJson) -> bool {
    let Some(arguments) = &version.arguments else {
        return false;
    };
    let declares = |feature: &str, flag: &str, variable: &str| {
        arguments.game.iter().any(|arg| {
            let [rule] = arg.rules.as_slice() else {
                return false;
            };
            arg.value == [flag, variable]
                && rule.os.is_none()
                && rule.action == "allow"
                && rule.features.as_ref().is_some_and(|features| {
                    features.len() == 1 && features.get(feature) == Some(&true)
                })
        })
    };
    declares(
        "is_quick_play_singleplayer",
        WORLD,
        "${quickPlaySingleplayer}",
    ) && declares(
        "is_quick_play_multiplayer",
        SERVER,
        "${quickPlayMultiplayer}",
    )
}

impl QuickPlay {
    pub(super) fn arguments(&self) -> Result<[&str; 2], LaunchError> {
        match self {
            Self::World { name }
                if world_name(name).is_ok()
                    && !name.starts_with(['-', '@'])
                    && !name.contains("${")
                    && !name.trim().is_empty() =>
            {
                Ok([WORLD, name])
            }
            Self::Server { address } if valid_address(address) => Ok([SERVER, address]),
            _ => Err(LaunchError::InvalidRequest),
        }
    }

    pub(super) fn prepare(
        &self,
        game: &crate::files::ScopedDirectory,
    ) -> Result<Target, LaunchError> {
        let [flag, value] = self.arguments()?;
        let level = if let Self::World { name } = self {
            Some(
                level_file(game, name)?
                    .revision()
                    .map_err(|_| LaunchError::InstanceChanged)?,
            )
        } else {
            None
        };
        Ok(Target {
            flag: flag.into(),
            value: value.into(),
            level,
        })
    }
}

/// Keep only the proof, never an open handle that could block a game save.
pub(crate) struct Target {
    flag: String,
    value: String,
    level: Option<axial_fs::FileRevision>,
}

impl Target {
    pub(super) fn append(
        &self,
        game: &mut Vec<String>,
        version: &VersionJson,
    ) -> Result<(), super::model::LaunchPlanError> {
        if !supported(version) || game.iter().any(|arg| arg.starts_with("--quickPlay")) {
            return Err(super::model::LaunchPlanError::InvalidCommand);
        }
        game.extend([self.flag.clone(), self.value.clone()]);
        Ok(())
    }

    pub(super) fn check_save(
        &self,
        game: &crate::files::ScopedDirectory,
    ) -> Result<(), LaunchError> {
        if let Some(level) = &self.level {
            level_file(game, &self.value)?
                .validate_revision(level)
                .map_err(|_| LaunchError::InstanceChanged)?;
        }
        Ok(())
    }
}

fn level_file(
    game: &crate::files::ScopedDirectory,
    name: &str,
) -> Result<crate::files::ScopedFile, LaunchError> {
    let name = world_name(name).map_err(|_| LaunchError::InvalidRequest)?;
    game.open_directory(&world_name("saves").expect("fixed name"))
        .and_then(|saves| saves.open_directory(&name))
        .and_then(|save| save.open_file(&world_name("level.dat").expect("fixed name")))
        .map_err(|_| LaunchError::InstanceChanged)
}

fn valid_address(address: &str) -> bool {
    use std::net::{Ipv6Addr, SocketAddrV6};
    if address.len() > 255 || !address.is_ascii() || address.contains('%') {
        return false;
    }
    if address.starts_with('[') {
        return address
            .parse::<SocketAddrV6>()
            .is_ok_and(|addr| addr.port() != 0)
            || address
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .is_some_and(|s| s.parse::<Ipv6Addr>().is_ok());
    }
    let host = match address.split_once(':') {
        Some((host, port))
            if port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|p| p != 0) =>
        {
            host
        }
        Some(_) => return false,
        None => address,
    };
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_game_features_enable_targets() {
        let mut game: VersionJson = serde_json::from_str(include_str!(
            "../../../../acceptance/fixtures/providers/mojang-1.20.1.json"
        ))
        .unwrap();
        assert!(supported(&game));
        game.arguments
            .as_mut()
            .unwrap()
            .game
            .retain(|a| !a.value.iter().any(|v| v == SERVER));
        assert!(!supported(&game));
        game.arguments = None;
        assert!(!supported(&game));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn saved_world_rechecks_the_admitted_level_before_spawn() {
        let (_root, session, _application) = super::super::prepare::tests::fixture().await;
        let game = session.instance().game_directory();
        let folder = game.read_projection().unwrap().join("saves/My World");
        let target = QuickPlay::World {
            name: "My World".into(),
        };
        assert!(target.prepare(game).is_err());
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("level.dat");
        std::fs::write(&path, b"initial").unwrap();
        let selected = target.prepare(game).unwrap();
        selected.check_save(game).unwrap();
        let version = serde_json::from_str(include_str!(
            "../../../../acceptance/fixtures/providers/mojang-1.20.1.json"
        ))
        .unwrap();
        let mut args = Vec::new();
        selected.append(&mut args, &version).unwrap();
        assert_eq!(args, [WORLD, "My World"]);
        assert!(selected.append(&mut args, &version).is_err());
        std::fs::write(path, b"replacement").unwrap();
        assert!(selected.check_save(game).is_err());
    }

    #[test]
    fn targets_are_single_values_and_never_paths_or_switches() {
        for name in [
            "..",
            "../outside",
            "dir\\save",
            "--demo",
            "@args",
            "${version_name}",
        ] {
            assert!(QuickPlay::World { name: name.into() }.arguments().is_err());
        }
        assert_eq!(
            QuickPlay::World {
                name: "雪 World".into()
            }
            .arguments()
            .unwrap(),
            [WORLD, "雪 World"]
        );
        for address in [
            "play.example.org",
            "localhost:25565",
            "127.0.0.1",
            "[::1]",
            "[::1]:42",
        ] {
            assert!(valid_address(address));
        }
        for address in [
            "",
            "--demo",
            "a:0",
            "a:65536",
            "a:-1",
            "a:42/x",
            "user@host",
            "a b",
            "a..b",
            "[::1]:0",
            "https://a",
        ] {
            assert!(!valid_address(address));
        }
    }
}
