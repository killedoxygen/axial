//! Small changes to a class before the machine loads it.

/// What a class gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The method becomes native, and its own code stays under another name.
    Take { name: String, kind: String },
    /// Another copy of the method under this name, whose loops over the sixteen blocks of a section
    /// do nothing.
    Rest { name: String, kind: String },
    /// A number of ours in every object.
    Number,
}

/// The number that Axial keeps in an object of the game.
pub const NUMBER: &str = "axial$number";

/// The name of a copy without its loops.
pub const REST: &str = "axial$rest";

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

struct Member<'a> {
    /// Where its flags lie, and where it ends.
    at: usize,
    end: usize,
    flags: u16,
    name: u16,
    kind: u16,
    /// What is written about it: the number of a name and the bytes.
    about: Vec<(u16, &'a [u8])>,
}

fn members<'a>(read: &mut Read<'a>) -> Option<(usize, Vec<Member<'a>>)> {
    let count = read.at;
    let mut all = Vec::new();
    for _ in 0..read.short()? {
        let at = read.at;
        let (flags, name, kind) = (read.short()?, read.short()?, read.short()?);
        let mut about = Vec::new();
        for _ in 0..read.short()? {
            let what = read.short()?;
            let length = read.long()?;
            about.push((what, read.take(length as usize)?));
        }
        all.push(Member {
            at,
            end: read.at,
            flags,
            name,
            kind,
            about,
        });
    }
    Some((count, all))
}

/// What the numbers in a class stand for.
struct Pool<'a> {
    texts: Vec<&'a [u8]>,
    /// The numbers that an entry consists of itself, of classes, members and their names.
    parts: Vec<(u8, [u16; 2])>,
}

impl<'a> Pool<'a> {
    fn read(read: &mut Read<'a>) -> Option<Self> {
        let count = read.short()? as usize;
        let mut pool = Self {
            texts: vec![&[]; count],
            parts: vec![(0, [0; 2]); count],
        };
        let mut i = 1;
        while i < count {
            let tag = read.take(1)?[0];
            match tag {
                1 => {
                    let length = read.short()?;
                    pool.texts[i] = read.take(length as usize)?;
                }
                9..=12 => pool.parts[i] = (tag, [read.short()?, read.short()?]),
                7 => pool.parts[i] = (tag, [read.short()?, 0]),
                3 | 4 | 17 | 18 => {
                    read.take(4)?;
                }
                5 | 6 => {
                    read.take(8)?;
                    i += 1;
                }
                8 | 16 | 19 | 20 => {
                    read.take(2)?;
                }
                15 => {
                    read.take(3)?;
                }
                _ => return None,
            }
            i += 1;
        }
        Some(pool)
    }

    fn text(&self, number: u16) -> &'a [u8] {
        self.texts.get(number as usize).copied().unwrap_or_default()
    }

    /// The class, the name and the kind of a method that is called.
    fn called(&self, number: u16) -> Option<[&'a [u8]; 3]> {
        let part = |number: u16| self.parts.get(number as usize).copied();
        let (10 | 11, [class, member]) = part(number)? else {
            return None;
        };
        let [name, kind] = part(member)?.1;
        Some([part(class)?.1[0], name, kind].map(|text| self.text(text)))
    }
}

/// A class as far as its methods.
struct Class<'a> {
    pool: Pool<'a>,
    /// Where the numbers end.
    body: usize,
    name: &'a [u8],
    fields: (usize, Vec<Member<'a>>, usize),
    methods: (usize, Vec<Member<'a>>, usize),
}

impl<'a> Class<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let mut read = Read { bytes, at: 8 };
        let pool = Pool::read(&mut read)?;
        let body = read.at;
        read.take(2)?;
        let own = read.short()?;
        let name = pool.text(pool.parts.get(own as usize)?.1[0]);
        read.take(2)?;
        let interfaces = read.short()?;
        read.take(interfaces as usize * 2)?;
        let (at, all) = members(&mut read)?;
        let fields = (at, all, read.at);
        let (at, all) = members(&mut read)?;
        Some(Self {
            pool,
            body,
            name,
            fields,
            methods: (at, all, read.at),
        })
    }
}

/// Who else put code into these methods: the mixin that a method came with, or the class that is
/// called and belongs to nobody known. A method is its name and its kind, if that counts.
pub fn guests(bytes: &[u8], methods: &[(String, String)], known: &[&str]) -> Option<Vec<String>> {
    const MERGED: &[u8] = b"Lorg/spongepowered/asm/mixin/transformer/meta/MixinMerged;";
    let class = Class::read(bytes)?;
    let pool = &class.pool;
    // A text in an annotation is a letter and its number, behind the number of its name.
    let mixin = |method: &Member| {
        let notes = method.about.iter();
        let notes = notes.filter(|(what, _)| pool.text(*what) == b"RuntimeVisibleAnnotations");
        notes.flat_map(|(_, note)| note.windows(9)).find_map(|n| {
            let number = |i: usize| u16::from_be_bytes([n[i], n[i + 1]]);
            let fits =
                pool.text(number(0)) == MERGED && pool.text(number(4)) == b"mixin" && n[6] == b's';
            fits.then(|| String::from_utf8_lossy(pool.text(number(7))).replace('.', "/"))
        })
    };
    let mut guests = Vec::new();
    let mut add = |name: String| {
        if !known.iter().any(|known| name.starts_with(known)) && !guests.contains(&name) {
            guests.push(name);
        }
    };
    let is = |m: &Member, name: &[u8], kind: &[u8]| {
        pool.text(m.name) == name && (kind.is_empty() || pool.text(m.kind) == kind)
    };
    let all = &class.methods.1;
    let wanted = |m: &&Member| {
        let mut methods = methods.iter();
        methods.any(|(name, kind)| is(m, name.as_bytes(), kind.as_bytes()))
    };
    for method in all.iter().filter(wanted) {
        mixin(method).into_iter().for_each(&mut add);
        let code = method
            .about
            .iter()
            .find(|(what, _)| pool.text(*what) == b"Code");
        // The sizes come before the code, and tables after it.
        let Some((length, code)) = code.and_then(|(_, code)| code.get(4..)?.split_first_chunk())
        else {
            continue;
        };
        let code = &code[..code.len().min(u32::from_be_bytes(*length) as usize)];
        for call in code.windows(3).filter(|c| (0xB6..=0xB9).contains(&c[0])) {
            let Some([owner, name, kind]) = pool.called(u16::from_be_bytes([call[1], call[2]]))
            else {
                continue;
            };
            if owner != class.name {
                let owner = String::from_utf8_lossy(owner);
                if owner.contains('/') && !owner.starts_with('[') {
                    add(owner.into_owned());
                }
            } else if let Some(mixin) = all.iter().find(|m| is(m, name, kind)).and_then(mixin) {
                add(mixin);
            }
        }
    }
    Some(guests)
}

/// The class with all of its changes, or nothing if one of them doesn't fit.
pub fn change(bytes: &[u8], changes: &[Change]) -> Option<Vec<u8>> {
    const NATIVE: u16 = 0x0100;
    const SYNTHETIC: u16 = 0x1000;
    const PUBLIC_TRANSIENT: u16 = 0x0081;
    let class = Class::read(bytes)?;
    let (pool, texts) = (class.body, &class.pool.texts);
    let count = u16::from_be_bytes([bytes[8], bytes[9]]);
    let (fields_at, fields, fields_end) = class.fields;
    let (methods_at, methods, methods_end) = class.methods;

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
    let mut more_methods = 0;
    let find = |name: &str, kind: &str| {
        methods.iter().find(|m| {
            texts[m.name as usize] == name.as_bytes() && texts[m.kind as usize] == kind.as_bytes()
        })
    };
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
                let method = find(name, kind)?;
                // Without code there is nothing to take.
                if method.flags & (NATIVE | 0x0400) != 0 {
                    return None;
                }
                renamed.push((method.at + 2, text(&original(name), &mut next)?));
                for part in [method.flags | NATIVE, method.name, method.kind, 0] {
                    new_methods.extend_from_slice(&part.to_be_bytes());
                }
                more_methods += 1;
            }
            Change::Rest { name, kind } => {
                let method = find(name, kind)?;
                let mut copy = bytes[method.at..method.end].to_vec();
                copy[2..4].copy_from_slice(&text(REST, &mut next)?.to_be_bytes());
                // Sixteen more than where the section begins, which is where each loop ends.
                const END: [u8; 3] = [0x10, 16, 0x60];
                let ends: Vec<usize> = (0..copy.len().saturating_sub(2))
                    .filter(|&at| copy[at..at + 3] == END)
                    .collect();
                if ends.len() != 3 {
                    return None;
                }
                ends.iter().for_each(|&at| copy[at + 1] = 0);
                new_methods.extend_from_slice(&copy);
                more_methods += 1;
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
    let methods_count = u16::try_from(methods.len() + more_methods).ok()?;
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
