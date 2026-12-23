//! The version a world was last played with, read from its `level.dat`.

use super::outside::Outside;
use std::io::Read;

const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const DATA_LIMIT: u64 = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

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

fn version_name(data: &[u8]) -> Option<String> {
    let mut tags = Tags(data);
    (tags.byte()? == COMPOUND).then_some(())?;
    tags.text()?;
    tags.enter(b"Data")?;
    tags.enter(b"Version")?;
    while let Some((kind, name)) = tags.next_tag()? {
        if kind == STRING && name == b"Name" {
            return String::from_utf8(tags.text()?.to_vec()).ok();
        }
        tags.skip(kind, 0)?;
    }
    None
}

const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;

/// Minecraft's named binary tags, read forwards and only as far as needed.
struct Tags<'a>(&'a [u8]);

impl<'a> Tags<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    fn length(&mut self) -> Option<usize> {
        usize::try_from(i32::from_be_bytes(self.bytes(4)?.try_into().ok()?)).ok()
    }

    fn text(&mut self) -> Option<&'a [u8]> {
        let count = u16::from_be_bytes(self.bytes(2)?.try_into().ok()?);
        self.bytes(count.into())
    }

    /// `Some(None)` is the end of the compound.
    fn next_tag(&mut self) -> Option<Option<(u8, &'a [u8])>> {
        let kind = self.byte()?;
        if kind == 0 {
            return Some(None);
        }
        Some(Some((kind, self.text()?)))
    }

    /// Moves into the named compound of the current one.
    fn enter(&mut self, wanted: &[u8]) -> Option<()> {
        while let Some((kind, name)) = self.next_tag()? {
            if kind == COMPOUND && name == wanted {
                return Some(());
            }
            self.skip(kind, 0)?;
        }
        None
    }

    fn skip(&mut self, kind: u8, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let array = |tags: &mut Self, width: usize| {
            let count = tags.length()?.checked_mul(width)?;
            tags.bytes(count).map(|_| ())
        };
        match kind {
            1 => self.bytes(1).map(|_| ()),
            2 => self.bytes(2).map(|_| ()),
            3 | 5 => self.bytes(4).map(|_| ()),
            4 | 6 => self.bytes(8).map(|_| ()),
            7 => array(self, 1),
            STRING => self.text().map(|_| ()),
            11 => array(self, 4),
            12 => array(self, 8),
            LIST => {
                let kind = self.byte()?;
                let count = self.length()?;
                // Entries without content would let a short file claim billions.
                if kind == 0 {
                    return Some(());
                }
                for _ in 0..count {
                    self.skip(kind, depth + 1)?;
                }
                Some(())
            }
            COMPOUND => {
                while let Some((kind, _)) = self.next_tag()? {
                    self.skip(kind, depth + 1)?;
                }
                Some(())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn tag(kind: u8, name: &str, content: &[u8]) -> Vec<u8> {
        let mut bytes = vec![kind];
        bytes.extend((name.len() as u16).to_be_bytes());
        bytes.extend(name.as_bytes());
        bytes.extend(content);
        bytes
    }

    fn compound(tags: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = tags.concat();
        bytes.push(0);
        bytes
    }

    pub(in crate::import) fn level(version: &str) -> Vec<u8> {
        let mut text = (version.len() as u16).to_be_bytes().to_vec();
        text.extend(version.as_bytes());
        let mut list = vec![COMPOUND];
        list.extend(2_i32.to_be_bytes());
        list.extend(compound(&[tag(1, "a", &[1])]));
        list.extend(compound(&[]));
        let version = compound(&[tag(3, "Id", &[0; 4]), tag(STRING, "Name", &text)]);
        let data = compound(&[
            tag(LIST, "Players", &list),
            tag(12, "Seeds", &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 9]),
            tag(COMPOUND, "Version", &version),
        ]);
        tag(COMPOUND, "", &compound(&[tag(COMPOUND, "Data", &data)]))
    }

    #[test]
    fn the_last_played_version_is_found_and_damage_is_survived() {
        let bytes = level("1.21.1");
        assert_eq!(version_name(&bytes).as_deref(), Some("1.21.1"));
        for end in 0..bytes.len() {
            let _ = version_name(&bytes[..end]);
        }
        let mut endless = tag(COMPOUND, "", &[]);
        endless.extend(tag(LIST, "x", &[COMPOUND, 0x7f, 0xff, 0xff, 0xff]));
        assert_eq!(version_name(&endless), None);
        let nested = [&tag(COMPOUND, "", &[])[..], &[LIST, 0, 0]]
            .concat()
            .into_iter()
            .chain([LIST, 0, 0, 0, 1].into_iter().cycle().take(5000))
            .collect::<Vec<_>>();
        assert_eq!(version_name(&nested), None);
    }
}
