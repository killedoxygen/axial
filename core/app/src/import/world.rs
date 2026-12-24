//! Worlds, read from their `level.dat`.

use super::{moment, outside::Outside};
use std::io::Read;

const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const DATA_LIMIT: u64 = 64 * 1024 * 1024;

/// What a world says about itself. Before Minecraft 1.9 that is no version.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct World {
    pub version: Option<String>,
    pub modded: bool,
    pub last_played: Option<String>,
}

/// The worlds of a game folder with their names.
pub(super) fn all(game: &Outside) -> Vec<(String, World)> {
    let worlds = game.folder("saves").and_then(|saves| saves.folders());
    worlds
        .unwrap_or_default()
        .iter()
        .map(|world| (world.folder_name(), read(world).unwrap_or_default()))
        .collect()
}

fn read(world: &Outside) -> Option<World> {
    let bytes = world.read("level.dat", FILE_LIMIT).ok()?;
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(bytes.as_slice())
        .take(DATA_LIMIT)
        .read_to_end(&mut data)
        .ok()?;
    Some(describe(&data))
}

/// Looks for the named tags themselves instead of reading everything around
/// them: `Version` is a compound of a few short values, one of them `Name`.
fn describe(data: &[u8]) -> World {
    let version = || {
        let version = after(data, b"\x0a\x00\x07Version")?;
        let name = after(&version[..version.len().min(256)], b"\x08\x00\x04Name")?;
        let (length, text) = name.split_first_chunk()?;
        let text = text.get(..u16::from_be_bytes(*length).into())?;
        String::from_utf8(text.to_vec()).ok()
    };
    let played = || {
        Some(i64::from_be_bytes(
            *after(data, b"\x04\x00\x0aLastPlayed")?.first_chunk()?,
        ))
    };
    World {
        version: version(),
        // Forge wrote its own list of mods before the game had a mark for it.
        modded: after(data, b"\x01\x00\x09WasModded").is_some_and(|mark| mark.first() == Some(&1))
            || after(data, b"\x0a\x00\x03FML").is_some(),
        last_played: played().and_then(|milliseconds| moment(milliseconds / 1000)),
    }
}

fn after<'a>(data: &'a [u8], tag: &[u8]) -> Option<&'a [u8]> {
    let start = data.windows(tag.len()).position(|part| part == tag)?;
    Some(&data[start + tag.len()..])
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// As the game writes it, cut down to what is read here.
    pub(in crate::import) fn level(version: &str, modded: bool) -> Vec<u8> {
        let mut data = b"\x0a\x00\x00\x0a\x00\x04Data\x01\x00\x09WasModded".to_vec();
        data.push(modded.into());
        data.extend(b"\x04\x00\x0aLastPlayed");
        data.extend(1_764_000_000_000_i64.to_be_bytes());
        data.extend(b"\x0a\x00\x07Version\x03\x00\x02Id\0\0\x0f\x3b\x08\x00\x04Name");
        data.extend((version.len() as u16).to_be_bytes());
        data.extend(version.as_bytes());
        data.extend(b"\x01\x00\x08Snapshot\0\0\0\0");
        data
    }

    #[test]
    fn a_world_names_its_version_and_damage_is_survived() {
        let bytes = level("1.21.1", true);
        let world = World {
            version: Some("1.21.1".into()),
            modded: true,
            last_played: Some("2025-11-24T16:00:00+00:00".into()),
        };
        assert_eq!(describe(&bytes), world);
        for end in 0..bytes.len() {
            describe(&bytes[..end]);
        }
    }
}
