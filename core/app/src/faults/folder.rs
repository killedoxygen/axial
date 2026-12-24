//! What the game folder tells about mods, their settings and the last world.

use super::{
    model::{FaultPlace, ModVersion},
    pack::Pack,
};
use crate::{
    content::{install::recorded, model::ContentKind},
    files::{PortableName, ScopedDirectory, ScopedPath},
    launch::trial::shown,
};
use regex::Regex;
use std::{collections::HashMap, io, sync::LazyLock, time::SystemTime};

const MAX_MOD: u64 = 512 << 20;
const MAX_ENTRIES: usize = 4096;
/// The settings of the game itself and of all its mods.
pub(super) const GAME_SETTINGS: [&str; 2] = ["options.txt", "config"];

fn open(game: &ScopedDirectory, name: &str) -> io::Result<ScopedDirectory> {
    let name = PortableName::new_exact(name);
    game.open_directory(&name.map_err(|_| io::ErrorKind::InvalidInput)?)
}

/// The archives in the mods folder, with their paths from there.
pub(super) fn jars(game: &ScopedDirectory) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    open(game, "mods")?.walk(MAX_ENTRIES, &mut |path, _, _| {
        if path.ends_with(".jar") {
            found.push(path.to_owned());
        }
        Ok(())
    })?;
    Ok(found)
}

pub(super) fn read_pack(game: &ScopedDirectory, loader: &str) -> io::Result<Pack> {
    let archives = jars(game)?.into_iter().filter_map(|file| {
        let path = ScopedPath::new_exact(&format!("mods/{file}")).ok()?;
        Some((file, game.read_bounded(&path, MAX_MOD).ok()?))
    });
    Ok(Pack::read(loader, archives))
}

/// The files that Axial installed, with their versions.
pub(super) fn known_versions(game: &ScopedDirectory) -> HashMap<String, ModVersion> {
    let Ok(manifest) = recorded(game) else {
        return HashMap::new();
    };
    let mods = manifest
        .entries()
        .iter()
        .filter(|entry| entry.kind() == ContentKind::Mod);
    let known = mods.filter_map(|entry| {
        let version = ModVersion {
            canonical_id: entry.canonical_id().clone(),
            version_id: entry.version_id().to_owned(),
            version: entry.version_number().map(str::to_owned),
        };
        Some((entry.managed_filename()?.as_str().to_owned(), version))
    });
    known.collect()
}

/// Where the game was when it ended.
pub(super) fn place(game: &ScopedDirectory, log: &str, since: SystemTime) -> FaultPlace {
    static REMOTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[Server Connector #\d+/INFO\][^\n]*Connecting to").unwrap());
    let opened = log.rfind("Starting integrated minecraft server");
    let closed = log.rfind("Stopping singleplayer server as player logged out");
    let remote = REMOTE.find_iter(log).last().map(|found| found.start());
    if opened > remote && opened > closed {
        if let Some(name) = last_world(game, since) {
            return FaultPlace::World { name };
        }
    } else if remote > opened {
        return FaultPlace::Server;
    }
    match shown(log).0 {
        true => FaultPlace::Menu,
        false => FaultPlace::Start,
    }
}

/// The folder of the world that was opened last.
fn last_world(game: &ScopedDirectory, since: SystemTime) -> Option<String> {
    let saves = game.read_projection().ok()?.join("saves");
    let worlds = std::fs::read_dir(saves)
        .ok()?
        .flatten()
        .filter_map(|world| {
            let time = |name| world.path().join(name).metadata().ok()?.modified().ok();
            let time = time("session.lock").max(time("level.dat"))?;
            Some((time, world.file_name().into_string().ok()?))
        });
    let (time, name) = worlds.max()?;
    (time >= since).then_some(name)
}

/// The files in the settings folder that carry the name of this mod.
pub(super) fn settings_of(game: &ScopedDirectory, pack: &Pack, who: usize) -> Vec<String> {
    let plain = |text: &str| text.to_lowercase().replace(['_', ' '], "-");
    let names = |name: &str, id: &str| {
        let rest = name.strip_prefix(id);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
    };
    let owner = |name: &str| {
        let name = plain(name);
        let mods = pack.mods.iter().enumerate();
        let named = mods.filter(|(_, found)| names(&name, &plain(found.id())));
        // Sodium is not the owner of what belongs to Sodium Extra.
        named
            .max_by_key(|(_, found)| found.id().len())
            .map(|(i, _)| i)
    };
    let listing = open(game, "config").and_then(|dir| dir.entries(MAX_ENTRIES));
    let entries = listing
        .map(|listing| listing.into_entries())
        .unwrap_or_default();
    let names = entries.iter().filter_map(|entry| entry.utf8_name());
    let own = names.filter(|name| !name.ends_with(".old") && owner(name) == Some(who));
    own.map(|name| format!("config/{name}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faults::pack::tests::jar;

    #[test]
    fn settings_belong_to_the_mod_with_the_longest_matching_name() {
        let mod_with = |id: &str| {
            let meta = format!(r#"{{"id":"{id}"}}"#);
            let jar = jar(&[("fabric.mod.json", meta.as_bytes())]);
            (format!("{id}.jar"), jar)
        };
        let pack = Pack::read(
            "fabric",
            ["sodium", "sodium-extra"].map(mod_with).into_iter(),
        );
        let fixture = crate::testing::Fixture::new();
        let pin = fixture.library.admit().unwrap();
        let game = ScopedDirectory::from_admitted(pin.directory().unwrap(), pin).unwrap();
        let config = game.read_projection().unwrap().join("config");
        std::fs::create_dir_all(config.join("sodium")).unwrap();
        for name in [
            "sodium-options.json",
            "sodium_extra.json",
            "sodiumish.json",
            "sodium.json.old",
        ] {
            std::fs::write(config.join(name), "").unwrap();
        }
        let mut own = settings_of(&game, &pack, 0);
        own.sort();
        assert_eq!(own, ["config/sodium", "config/sodium-options.json"]);
        assert_eq!(settings_of(&game, &pack, 1), ["config/sodium_extra.json"]);
    }
}
