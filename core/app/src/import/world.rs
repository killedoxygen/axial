//! The version a world was last played with, read from its `level.dat`.

use super::outside::Outside;
use std::io::Read;

const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const DATA_LIMIT: u64 = 64 * 1024 * 1024;

/// Worlds from before Minecraft 1.9 do not say.
pub(super) fn version(world: &Outside) -> Option<String> {
    let bytes = world.read("level.dat", FILE_LIMIT).ok()?;
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(bytes.as_slice())
        .take(DATA_LIMIT)
        .read_to_end(&mut data)
        .ok()?;
    version_name(&data)
}

/// Looks for the named tags themselves instead of reading everything around
/// them: `Version` is a compound of a few short values, one of them `Name`.
fn version_name(data: &[u8]) -> Option<String> {
    let version = &data[after(data, b"\x0a\x00\x07Version")?..];
    let name = &version[after(&version[..version.len().min(256)], b"\x08\x00\x04Name")?..];
    let (length, text) = name.split_first_chunk()?;
    let text = text.get(..u16::from_be_bytes(*length).into())?;
    String::from_utf8(text.to_vec()).ok()
}

fn after(data: &[u8], tag: &[u8]) -> Option<usize> {
    let start = data.windows(tag.len()).position(|part| part == tag)?;
    Some(start + tag.len())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// As the game writes it, cut down to what surrounds the version.
    pub(in crate::import) fn level(version: &str) -> Vec<u8> {
        let mut data = b"\x0a\x00\x00\x0a\x00\x04Data\x03\x00\x0bDataVersion\0\0\x0f\x3b\x0a\x00\x07Version\x03\x00\x02Id\0\0\x0f\x3b\x08\x00\x04Name".to_vec();
        data.extend((version.len() as u16).to_be_bytes());
        data.extend(version.as_bytes());
        data.extend(b"\x01\x00\x08Snapshot\0\0\0\0");
        data
    }

    #[test]
    fn the_last_played_version_is_found_and_damage_is_survived() {
        let bytes = level("1.21.1");
        assert_eq!(version_name(&bytes).as_deref(), Some("1.21.1"));
        for end in 0..bytes.len() {
            let _ = version_name(&bytes[..end]);
        }
    }
}
