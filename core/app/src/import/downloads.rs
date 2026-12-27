//! What the CurseForge app, Prism Launcher and its relatives note about the mods they download.

use super::{notes::Notes, outside::Outside};
use axial_fs::EntryKind;
use std::collections::HashSet;

/// The SHA-1 that CurseForge published for each mod that came from there.
pub(super) fn from_curseforge(game: &Outside) -> HashSet<String> {
    let app = game.notes("minecraftinstance.json");
    let app: Vec<Notes> = app.get("installedAddons").unwrap_or_default();
    let app = app.iter().filter_map(|addon| {
        let file = addon.below("installedFile");
        let site = file.text("downloadUrl")?;
        let hashes: Vec<Notes> = file.get("hashes")?;
        let mut hashes = hashes.iter().filter_map(|hash| hash.text("value"));
        // The other one is an MD5.
        let sha1 = hashes.find(|hash| hash.len() == 40)?;
        let is_there = site.split('/').nth(2)?.ends_with(".forgecdn.net");
        is_there.then_some(sha1)
    });
    let index = game.folder("mods").and_then(|mods| mods.folder(".index"));
    let records = index.and_then(|index| {
        let names = index.names(EntryKind::File)?;
        let records = names.iter().filter_map(|name| index.text(name).ok());
        Ok(records.collect::<Vec<_>>())
    });
    let prism = records.unwrap_or_default().into_iter();
    let prism = prism.filter_map(|record| {
        let record: toml::Table = record.parse().ok()?;
        record.get("update")?.get("curseforge")?;
        Some(record.get("download")?.get("hash")?.as_str()?.to_owned())
    });
    app.chain(prism).collect()
}
