//! What the game folder tells about mods, their settings and the last world.

use super::{
    model::{FaultPlace, ModVersion},
    pack::{Mod, Pack},
};
use crate::{
    content::{install::recorded, model::ContentKind},
    launch::{bench::Stage, tool::several},
};
use axial_fs::EntryKind;
use regex::Regex;
use sha2::{Digest, Sha512};
use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::LazyLock,
    time::{Duration, SystemTime},
};

const MAX_MOD: u64 = 512 << 20;
/// The settings of the game itself and of all its mods.
pub(super) const GAME_SETTINGS: [&str; 2] = ["options.txt", "config"];

/// The archives in the mods folder and its folders, with their paths from there.
pub(super) fn jars(game: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for (name, kind) in axial_fs::list(&game.join("mods").join(&folder))? {
            let Some(name) = name.to_str() else { continue };
            match kind {
                // Sinytra Connector unpacks into a hidden folder.
                EntryKind::Directory if !name.starts_with('.') => {
                    folders.push(format!("{folder}{name}/"))
                }
                EntryKind::File if name.ends_with(".jar") => found.push(format!("{folder}{name}")),
                _ => {}
            }
        }
    }
    found.sort_unstable();
    Ok(found)
}

pub(super) fn read_pack(game: &Path, loader: &str) -> io::Result<Pack> {
    let manifest = recorded(game).unwrap_or_default();
    let titled = manifest.entries().iter().filter_map(|entry| {
        let file = entry.managed_filename()?.as_str();
        Some((file, (entry.title()?, entry.sha512()?)))
    });
    let titles: HashMap<_, _> = titled.collect();
    let mods = several(jars(game)?, |file| {
        let bytes = axial_fs::read(&game.join("mods").join(&file), MAX_MOD).ok()?;
        let mut found = Mod::read(loader, file, &bytes);
        // Like in the list of mods, the record only names a file that is still the same.
        if let Some((title, hash)) = titles.get(found.file.as_str())
            && hex::encode(Sha512::digest(&bytes)) == *hash
        {
            found.name = (*title).to_owned();
        }
        Some(found)
    });
    Ok(Pack::of(loader, mods.into_iter().flatten().collect()))
}

/// The files that Axial installed, with their versions.
pub(super) fn known_versions(game: &Path) -> HashMap<String, ModVersion> {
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
pub(super) fn place(game: &Path, log: &str, since: SystemTime) -> FaultPlace {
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
    match Stage::of(log) {
        Stage::Loaded => FaultPlace::Menu,
        _ => FaultPlace::Start,
    }
}

/// When this line was written, in seconds of its day.
fn time(line: &str) -> Option<u64> {
    static TIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\[(?:\S+ )?(\d\d):(\d\d):(\d\d)").unwrap());
    let found = TIME.captures(line)?;
    let part = |i: usize| found[i].parse::<u64>().ok();
    Some(part(1)? * 3600 + part(2)? * 60 + part(3)?)
}

/// How long a start has to stay in its world to say something. A failure comes back
/// about as late as it came, or needs more than opening the world.
pub(super) fn stayed(log: &str) -> Duration {
    let mut lines = log
        .lines()
        .skip_while(|line| !line.contains(" joined the game"));
    let joined = lines.next().and_then(time);
    let ended = lines.filter_map(time).last();
    let stayed = joined
        .zip(ended)
        .map_or(0, |(joined, ended)| ended.saturating_sub(joined));
    Duration::from_secs((stayed * 3 / 2 + 5).min(25))
}

/// About how long a whole start takes on this computer, as far as this one tells.
pub(super) fn pace(mods: usize, log: &str) -> Duration {
    // A loader works before it can write, and Java before that.
    const SILENT: f64 = 1.3;
    let usual = 6.0 + 0.05 * mods as f64;
    let stage = Stage::of(log);
    let part = match stage {
        Stage::Begun => 0.0,
        Stage::Created => 0.6,
        Stage::Loading => 0.7,
        Stage::Loaded | Stage::Title | Stage::World => 1.0,
    };
    let began = log.lines().find_map(time);
    let came = log.lines().find(|line| Stage::of(line) == stage);
    let came = began.zip(came.and_then(time)).filter(|_| part > 0.0);
    let here = came.map_or(usual, |(began, came)| {
        let here = came.saturating_sub(began) as f64 * SILENT / part;
        here.clamp(usual / 3.0, usual * 10.0)
    });
    Duration::from_secs_f64(here)
}

/// The folder of the world that was opened last.
fn last_world(game: &Path, since: SystemTime) -> Option<String> {
    let worlds = std::fs::read_dir(game.join("saves"))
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
pub(super) fn settings_of(game: &Path, pack: &Pack, who: usize) -> Vec<String> {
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
    let entries = axial_fs::list(&game.join("config")).unwrap_or_default();
    let names = entries.iter().filter_map(|(name, _)| name.to_str());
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
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path();
        let config = game.join("config");
        std::fs::create_dir_all(config.join("sodium")).unwrap();
        for name in [
            "sodium-options.json",
            "sodium_extra.json",
            "sodiumish.json",
            "sodium.json.old",
        ] {
            std::fs::write(config.join(name), "").unwrap();
        }
        let mut own = settings_of(game, &pack, 0);
        own.sort();
        assert_eq!(own, ["config/sodium", "config/sodium-options.json"]);
        assert_eq!(settings_of(game, &pack, 1), ["config/sodium_extra.json"]);
    }

    #[test]
    fn a_game_that_hangs_does_not_make_the_computer_look_slow() {
        let line = |time: &str, text: &str| format!("[{time}] [main/INFO] {text}\n");
        let start = line("10:00:00", "Loading 14 mods")
            + &line("10:00:06", "Setting user: Player")
            + &line("10:00:08", "Reloading ResourceManager: vanilla")
            + &line("10:00:12", "Sound engine started");
        let whole = pace(14, &start);
        assert!((14..18).contains(&whole.as_secs()), "{whole:?}");
        let waited = line("10:09:59", "Stopping!");
        assert_eq!(pace(14, &(start + &waited)), whole);
        let stuck = line("10:00:00", "Loading 14 mods") + &waited;
        assert_eq!(pace(14, &stuck), Duration::from_secs_f64(6.7));
    }
}
