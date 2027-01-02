//! Small changes to a class before the machine loads it.

/// What a class gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The method becomes native, and its own code stays under another name.
    Take { name: String, kind: String },
    /// A number of ours in every object.
    Number,
}

/// The number that Axial keeps in an object of the game.
pub const NUMBER: &str = "axial$number";

/// The name under which a method that was taken can still be called.
pub fn original(name: &str) -> String {
    format!("axial${name}")
}

struct Read<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Read<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let found = self.bytes.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(found)
    }
    fn short(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn long(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

struct Member {
    /// Where its flags lie.
    at: usize,
    flags: u16,
    name: u16,
    kind: u16,
}

fn members(read: &mut Read<'_>) -> Option<(usize, Vec<Member>)> {
    let count = read.at;
    let mut all = Vec::new();
    for _ in 0..read.short()? {
        let at = read.at;
        let (flags, name, kind) = (read.short()?, read.short()?, read.short()?);
        for _ in 0..read.short()? {
            read.short()?;
            let length = read.long()?;
            read.take(length as usize)?;
        }
        all.push(Member {
            at,
            flags,
            name,
            kind,
        });
    }
    Some((count, all))
}

/// The class with all of its changes, or nothing if one of them doesn't fit.
pub fn change(bytes: &[u8], changes: &[Change]) -> Option<Vec<u8>> {
    const NATIVE: u16 = 0x0100;
    const SYNTHETIC: u16 = 0x1000;
    const PUBLIC_TRANSIENT: u16 = 0x0081;
    let mut read = Read { bytes, at: 8 };
    let count = read.short()?;
    let mut texts: Vec<&[u8]> = vec![&[]; count as usize];
    let mut i = 1;
    while i < count {
        let tag = read.take(1)?[0];
        match tag {
            1 => {
                let length = read.short()?;
                texts[i as usize] = read.take(length as usize)?;
            }
            3 | 4 | 9..=12 | 17 | 18 => {
                read.take(4)?;
            }
            5 | 6 => {
                read.take(8)?;
                i += 1;
            }
            7 | 8 | 16 | 19 | 20 => {
                read.take(2)?;
            }
            15 => {
                read.take(3)?;
            }
            _ => return None,
        }
        i += 1;
    }
    let pool = read.at;
    read.take(6)?;
    let interfaces = read.short()?;
    read.take(interfaces as usize * 2)?;
    let (fields_at, fields) = members(&mut read)?;
    let fields_end = read.at;
    let (methods_at, methods) = members(&mut read)?;
    let methods_end = read.at;

    let mut more = Vec::new();
    let mut next = count;
    let mut text = |value: &str, next: &mut u16| -> Option<u16> {
        more.push(1);
        more.extend_from_slice(&u16::try_from(value.len()).ok()?.to_be_bytes());
        more.extend_from_slice(value.as_bytes());
        let number = *next;
        *next = next.checked_add(1)?;
        Some(number)
    };
    let (mut new_fields, mut new_methods) = (Vec::new(), Vec::new());
    let mut renamed = Vec::new();
    for change in changes {
        match change {
            Change::Number => {
                let (name, kind) = (text(NUMBER, &mut next)?, text("I", &mut next)?);
                for part in [PUBLIC_TRANSIENT | SYNTHETIC, name, kind, 0] {
                    new_fields.extend_from_slice(&part.to_be_bytes());
                }
            }
            Change::Take { name, kind } => {
                let method = methods.iter().find(|m| {
                    texts[m.name as usize] == name.as_bytes()
                        && texts[m.kind as usize] == kind.as_bytes()
                })?;
                // Without code there is nothing to take.
                if method.flags & (NATIVE | 0x0400) != 0 {
                    return None;
                }
                renamed.push((method.at + 2, text(&original(name), &mut next)?));
                for part in [method.flags | NATIVE, method.name, method.kind, 0] {
                    new_methods.extend_from_slice(&part.to_be_bytes());
                }
            }
        }
    }

    let mut result = Vec::with_capacity(bytes.len() + more.len() + 64);
    result.extend_from_slice(&bytes[..8]);
    result.extend_from_slice(&next.to_be_bytes());
    result.extend_from_slice(&bytes[10..pool]);
    result.extend_from_slice(&more);
    let grown = more.len();
    result.extend_from_slice(&bytes[pool..fields_end]);
    let fields = u16::try_from(fields.len() + new_fields.len() / 8).ok()?;
    result[fields_at + grown..][..2].copy_from_slice(&fields.to_be_bytes());
    result.extend_from_slice(&new_fields);
    let shift = grown + new_fields.len();
    result.extend_from_slice(&bytes[methods_at..methods_end]);
    let methods_count = u16::try_from(methods.len() + new_methods.len() / 8).ok()?;
    result[methods_at + shift..][..2].copy_from_slice(&methods_count.to_be_bytes());
    for (at, name) in renamed {
        result[at + shift..][..2].copy_from_slice(&name.to_be_bytes());
    }
    result.extend_from_slice(&new_methods);
    result.extend_from_slice(&bytes[methods_end..]);
    Some(result)
}

/// A class that implements `land` with nothing but these native methods, each with its form.
pub fn stand_in(name: &str, land: &str, methods: &[[&str; 2]]) -> Vec<u8> {
    let mut class = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 50];
    let mut texts = vec![name, "java/lang/Object", land];
    texts.extend(methods.iter().flatten());
    let short = |class: &mut Vec<u8>, value: usize| {
        class.extend_from_slice(&(value as u16).to_be_bytes());
    };
    // Three classes, whose names follow them.
    short(&mut class, 3 + texts.len() + 1);
    for i in 0..3 {
        class.push(7);
        short(&mut class, 4 + i);
    }
    for text in texts {
        class.push(1);
        short(&mut class, text.len());
        class.extend_from_slice(text.as_bytes());
    }
    // Public, itself, its parent, one interface, no fields, the methods, nothing else.
    for value in [0x0021, 1, 2, 1, 3, 0, methods.len()] {
        short(&mut class, value);
    }
    for i in 0..methods.len() {
        for value in [0x0101, 7 + i * 2, 8 + i * 2, 0] {
            short(&mut class, value);
        }
    }
    short(&mut class, 0);
    class
}
