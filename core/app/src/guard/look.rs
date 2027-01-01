//! Looks in the classes of an archive for what a mod never needs and a thief can't
//! do without. The classes are read, never run. Code that hides all of it is not
//! found.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
    sync::LazyLock,
};
use ts_rs::TS;

const MAX_ENTRY: u64 = 64 << 20;
const MAX_DEPTH: u8 = 3;
const MAX_SHOWN: usize = 200;
const ARCHIVE_END: &[u8] = b"PK\x05\x06";
/// The first parameters of a method that picks the target of a call.
const LINKER: &str = "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;";

/// Something that no player wants from a mod.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Sign {
    /// It is another file than the one that Axial has downloaded.
    Changed,
    /// It knows where other programs keep their logins.
    Logins,
    /// It takes the player's session where it also talks to the internet.
    Session,
    /// It reports to an address of its author.
    Reports,
    /// It runs code from the internet.
    Loads,
    /// It starts with the computer, or switches its protection off.
    Stays,
    /// It looks for the tools that would examine it.
    Watches,
    /// It hides what it talks to.
    Hides,
    /// Its code is made so that nobody can read it.
    Scrambled,
    /// It holds something that could not be examined.
    Unread,
}

/// Each sign with the text or the class that shows it.
pub(super) type Signs = BTreeMap<Sign, String>;

macro_rules! words {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).unwrap());
    };
}

words!(
    LOGINS,
    r"(?i)^(?:.*[\\/])?(?:login data|local state|web data|logins\.json|key4\.db|cookies\.sqlite|wallet\.dat|launcher_accounts(?:_microsoft_store)?\.json|microsoft_accounts\.json|loginusers\.vdf|tdata|exodus\.wallet)$|discord(?:canary|ptb)|local storage[\\/]+leveldb|dQw4w9WgXcQ:"
);
words!(
    REPORTS,
    r"(?i)discord(?:app)?\.com/api/(?:v\d+/)?webhooks/\d{10,}|api\.telegram\.org/bot\d+|\beth_call\b"
);
words!(
    STAYS,
    r"(?i)currentversion\\+run\b|\bschtasks\b|start menu\\+programs\\+startup|add-mppreference|disablerealtimemonitoring|library/launchagents"
);
words!(
    WATCHES,
    r"(?i)^(?:wireshark|fiddler|processhacker|httpdebuggerui|x64dbg|x32dbg|ollydbg|ida64|vboxservice|vboxtray|vmtoolsd|vmwaretray|vmwareuser|joeboxserver|ksdumper(?:client)?|dnspy|qemu-ga)(?:\.exe)?$"
);
words!(
    HIDDEN,
    r"(?i)^(?:https?://|wss?://|java[./](?:lang|net|io|nio)[./]\w|discord|powershell|cmd(?:\.exe)? /c)|/api/webhooks/"
);
words!(
    TALKS,
    r"^java/net/(?:URL\.open(?:Stream|Connection)|Socket\.<init>|HttpURLConnection\.|http/HttpClient)|^javax/net/ssl/HttpsURLConnection\.|okhttp3/OkHttpClient\.|org/apache/http/client/methods/"
);
words!(
    DEFINES,
    r"\.define(?:Hidden|Anonymous)?Class$|^java/net/URLClassLoader\.(?:<init>|newInstance)$"
);
words!(
    ADDRESSES,
    r"^java/net/(?:URL\.<init>|URI\.(?:<init>|create)|Socket\.<init>)|^okhttp3/Request|^org/apache/http/client/methods/"
);
words!(
    STARTS,
    r"^java/lang/(?:ProcessBuilder\.<init>|Runtime\.exec)$"
);
words!(
    PROGRAMS,
    r"(?i)\.(?:exe|bat|cmd|msi|ps1|scr|vbs)$|^(?:powershell|javaw)\b"
);
words!(
    // Names that nobody would choose.
    SCRAMBLED,
    r"(?:^|\.)(?:[Il1]{6,}|[O0]{6,})(?:\.|$)|[^\w$.+-]"
);
words!(
    // Compilers that let their own code pick the target of a call.
    LINKERS,
    r"^(?:java|scala|org/(?:codehaus|apache)/groovy)/|^architectury_inject"
);
words!(
    // What the game calls the login of its player, under every kind of names.
    SESSION,
    r"^net/minecraft/.*(?:User|Session)\.(?:getAccessToken|getSessionId|getSessionID|getToken)$|(?:^|\.)(?:method_167[45]|field_1983|m_9254[47]_|f_92537_|func_(?:111286_b|148254_d)|field_148258_c)$|^sun\.java\.command$"
);

/// What one class says about itself.
#[derive(Default)]
struct Class {
    name: String,
    /// The texts that it holds.
    texts: Vec<String>,
    /// The methods and fields that it uses, as `package/Class.name`.
    uses: Vec<String>,
    /// The classes that decide only while it runs what it calls.
    linkers: Vec<String>,
}

type Archive<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self) -> Option<usize> {
        let bytes = self.take(2)?;
        Some(usize::from(bytes[0]) << 8 | usize::from(bytes[1]))
    }
}

impl Class {
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut data = Bytes(bytes);
        data.take(8)?;
        let count = data.number()?;
        let mut texts = vec![None; count];
        // Every other constant is one or two places of others.
        let mut links = vec![(0, 0, 0); count];
        let mut i = 1;
        while i < count {
            let tag = data.take(1)?[0];
            match tag {
                1 => {
                    let size = data.number()?;
                    texts[i] = Some(String::from_utf8_lossy(data.take(size)?));
                }
                7 | 8 | 16 | 19 | 20 => links[i] = (tag, data.number()?, 0),
                9..=12 | 17 | 18 => links[i] = (tag, data.number()?, data.number()?),
                3 | 4 => drop(data.take(4)?),
                15 => {
                    data.take(1)?;
                    links[i] = (tag, data.number()?, 0);
                }
                5 | 6 => {
                    data.take(8)?;
                    i += 1;
                }
                _ => return None,
            }
            i += 1;
        }
        let text = |i: usize| texts.get(i)?.as_deref();
        let link = |i: usize| links.get(i).copied();
        data.number()?;
        let mut found = Self {
            name: text(link(data.number()?)?.1)?.replace('/', "."),
            ..Self::default()
        };
        for (tag, a, b) in &links {
            match tag {
                8 => found.texts.extend(text(*a).map(str::to_owned)),
                9..=11 => {
                    let class = link(*a).and_then(|(_, name, _)| text(name));
                    let member = link(*b).and_then(|(_, name, _)| text(name));
                    let both = class.zip(member);
                    found
                        .uses
                        .extend(both.map(|(class, member)| format!("{class}.{member}")));
                }
                15 => {
                    let method = link(*a);
                    let shape = method.and_then(|(_, _, both)| text(link(both)?.2));
                    let class = method.and_then(|(_, class, _)| text(link(class)?.1));
                    if shape.is_some_and(|shape| shape.starts_with(LINKER)) {
                        found.linkers.extend(class.map(str::to_owned));
                    }
                }
                _ => (),
            }
        }
        Some(found)
    }

    fn is_using(&self, words: &Regex) -> bool {
        self.uses.iter().any(|name| words.is_match(name))
    }
}

/// Texts that the code puts together from single numbers.
fn spelled(code: &[u8]) -> Vec<String> {
    const NEW_BYTES: [u8; 3] = [0xbc, 8, 0x59];
    const NEW_CHARS: [u8; 3] = [0xbc, 5, 0x59];
    let push = |data: &mut Bytes| -> Option<i32> {
        Some(match data.take(1)?[0] {
            small @ 2..=8 => i32::from(small) - 3,
            0x10 => i32::from(data.take(1)?[0] as i8),
            0x11 => i32::from(data.number()? as u16 as i16),
            _ => return None,
        })
    };
    let mut out = Vec::new();
    for at in 0..code.len().saturating_sub(3) {
        if code[at..at + 3] != NEW_BYTES && code[at..at + 3] != NEW_CHARS {
            continue;
        }
        let mut data = Bytes(&code[at + 2..]);
        let mut text = String::new();
        while data.take(1) == Some(&[0x59]) {
            let place = push(&mut data);
            let value = push(&mut data).and_then(|value| u8::try_from(value).ok());
            let stored = data.take(1).map(|op| op[0]);
            let (Some(_), Some(value), Some(0x54 | 0x55)) = (place, value, stored) else {
                break;
            };
            text.push(char::from(value));
        }
        out.push(text);
    }
    out
}

/// What a text says once it is read backwards or decoded.
fn unhidden(text: &str) -> impl Iterator<Item = String> {
    let is_long = text.len() >= 12;
    let backwards = is_long.then(|| text.chars().rev().collect());
    let decoded = is_long.then(|| STANDARD.decode(text).ok()).flatten();
    let decoded = decoded.and_then(|bytes| String::from_utf8(bytes).ok());
    [backwards, decoded].into_iter().flatten()
}

/// Everything in this archive and in those inside it that gives it away.
pub(super) fn look(archive: &[u8]) -> Signs {
    let mut look = Look::default();
    look.archive(archive, 0);
    for package in look.packages.values() {
        let Some(talks) = package.talks.as_ref().filter(|_| package.addresses) else {
            continue;
        };
        for (sign, is_there) in [
            (Sign::Session, package.session),
            (Sign::Loads, package.defines),
        ] {
            if is_there {
                look.signs.entry(sign).or_insert_with(|| talks.clone());
            }
        }
    }
    // One of these can have an innocent reason.
    for (sign, names) in [(Sign::Logins, look.logins), (Sign::Watches, look.watched)] {
        if names.len() > 1 {
            look.signs
                .insert(sign, names.into_iter().collect::<Vec<_>>().join(", "));
        }
    }
    look.signs
}

/// What the classes of one package do together.
#[derive(Default)]
struct Package {
    /// The class that uses the internet.
    talks: Option<String>,
    /// It chooses itself whom it talks to.
    addresses: bool,
    session: bool,
    /// It runs code that no class of the archive contains.
    defines: bool,
}

#[derive(Default)]
struct Look {
    signs: Signs,
    packages: BTreeMap<String, Package>,
    logins: BTreeSet<String>,
    watched: BTreeSet<String>,
}

impl Look {
    fn archive(&mut self, bytes: &[u8], depth: u8) {
        let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            // Without an end, Java can't open it either.
            if bytes
                .windows(ARCHIVE_END.len())
                .any(|end| end == ARCHIVE_END)
            {
                self.add(Sign::Unread, "archive");
            }
            return;
        };
        for i in 0..archive.len() {
            let name = archive.name_for_index(i).and_then(Result::ok);
            let name = name.unwrap_or_default().into_owned();
            if self.entry(&mut archive, i, depth).is_none() {
                self.add(Sign::Unread, &name);
            }
        }
    }

    /// Nothing if it could not be examined.
    fn entry(&mut self, archive: &mut Archive, i: usize, depth: u8) -> Option<()> {
        let mut entry = archive.by_index(i).ok()?;
        // Whatever it is called, only its content counts.
        let mut whole = Vec::new();
        entry.by_ref().take(8).read_to_end(&mut whole).ok()?;
        if whole.len() < 8 {
            return Some(());
        }
        let is_class = whole[..4] == [0xca, 0xfe, 0xba, 0xbe] && whole[7] >= 45;
        let is_archive = whole[..4] == *b"PK\x03\x04";
        if !is_class && !is_archive {
            return Some(());
        }
        if is_archive && depth == MAX_DEPTH || entry.size() > MAX_ENTRY {
            return None;
        }
        entry.take(MAX_ENTRY).read_to_end(&mut whole).ok()?;
        if whole.len() as u64 > MAX_ENTRY {
            return None;
        }
        if is_archive {
            self.archive(&whole, depth + 1);
        } else {
            self.class(Class::read(&whole)?, &whole);
        }
        Some(())
    }

    fn class(&mut self, class: Class, code: &[u8]) {
        let hidden = class.texts.iter().flat_map(|text| unhidden(text));
        for text in hidden.chain(spelled(code)) {
            if HIDDEN.is_match(&text) {
                self.add(Sign::Hides, &text);
            }
            self.text(&text);
        }
        for text in &class.texts {
            self.text(text);
        }
        let odd = class.linkers.iter().find(|name| !LINKERS.is_match(name));
        let odd = odd.or(Some(&class.name).filter(|name| SCRAMBLED.is_match(name)));
        if let Some(odd) = odd {
            self.add(Sign::Scrambled, odd);
        }
        let package = class
            .name
            .rsplit_once('.')
            .map_or("", |(package, _)| package);
        let package = self.packages.entry(package.to_owned()).or_default();
        package.session |=
            class.is_using(&SESSION) || class.texts.iter().any(|text| SESSION.is_match(text));
        package.defines |= class.is_using(&DEFINES);
        // One that starts a program does so for a file that it has just fetched.
        package.defines |=
            class.is_using(&STARTS) && class.texts.iter().any(|text| PROGRAMS.is_match(text));
        package.addresses |= class.is_using(&ADDRESSES);
        if package.talks.is_none() && class.is_using(&TALKS) {
            package.talks = Some(class.name);
        }
    }

    fn text(&mut self, text: &str) {
        for (words, sign) in [(&REPORTS, Sign::Reports), (&STAYS, Sign::Stays)] {
            if words.is_match(text) {
                self.add(sign, text);
            }
        }
        for (words, seen) in [(&LOGINS, &mut self.logins), (&WATCHES, &mut self.watched)] {
            if let Some(found) = words.find(text) {
                seen.insert(found.as_str().to_lowercase());
            }
        }
    }

    fn add(&mut self, sign: Sign, shown: &str) {
        let shown = || shown.chars().take(MAX_SHOWN).collect();
        self.signs.entry(sign).or_insert_with(shown);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::testing::zip as jar;

    /// A class with these texts that uses these methods. It has no code that could run.
    pub(in crate::guard) fn class(texts: &[&str], uses: &[&str], code: &[u8]) -> Vec<u8> {
        let mut pool = Vec::new();
        let mut count: u16 = 0;
        let mut put = |tag: u8, parts: &[&[u8]]| {
            pool.push(tag);
            pool.extend(parts.concat());
            count += 1;
            count.to_be_bytes()
        };
        let text = |put: &mut dyn FnMut(u8, &[&[u8]]) -> [u8; 2], text: &str| {
            put(1, &[&(text.len() as u16).to_be_bytes(), text.as_bytes()])
        };
        let name = text(&mut put, "a/Fake");
        let own = put(7, &[&name]);
        for one in texts {
            let one = text(&mut put, one);
            put(8, &[&one]);
        }
        for one in uses {
            let (class, method) = one.rsplit_once('.').unwrap();
            let class = text(&mut put, class);
            let class = put(7, &[&class]);
            let method = text(&mut put, method);
            let method = put(12, &[&method, &method]);
            let method = put(10, &[&class, &method]);
            put(15, &[&[6], &method]);
        }
        let count = (count + 1).to_be_bytes();
        let start: &[&[u8]] = &[&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 61], &count, &pool];
        [&start.concat(), &[0, 1][..], &own, code].concat()
    }

    /// What Java makes of `new byte[] { 'h', … }`.
    fn spells(text: &str) -> Vec<u8> {
        let mut code = vec![0x10, text.len() as u8, 0xbc, 8];
        for (i, letter) in text.bytes().enumerate() {
            code.extend([0x59, 0x10, i as u8, 0x10, letter, 0x54]);
        }
        code
    }

    fn signs(archive: &[u8]) -> Vec<Sign> {
        look(archive).into_keys().collect()
    }

    #[test]
    fn it_sees_what_thieves_do() {
        let (address, talks) = ("java/net/URL.<init>", "java/net/URL.openStream");
        let loads = ["java/net/URLClassLoader.<init>", address, talks];
        let starts = ["java/lang/Runtime.exec", address, talks];
        let session = ["net/minecraft/class_320.method_1674", address, talks];
        let hook = "https://discord.com/api/webhooks/123456789012345678/abc";
        let logins = [
            r"\Chrome\User Data\Default\Login Data",
            r"\discordcanary\Local Storage",
        ];
        let encoded = STANDARD.encode("https://example.org/next");
        let backwards: String = "https://example.org/next".chars().rev().collect();
        let mut odd = class(&[], &[], &[]);
        let name = odd.windows(6).position(|name| name == b"a/Fake").unwrap();
        odd[name..name + 6].copy_from_slice("a/F\u{200b}".as_bytes());
        for (sign, class) in [
            (Sign::Loads, class(&[], &loads, &[])),
            (Sign::Loads, class(&["update.exe"], &starts, &[])),
            (Sign::Session, class(&[], &session, &[])),
            (Sign::Reports, class(&[hook], &[], &[])),
            (Sign::Logins, class(&logins, &[], &[])),
            (
                Sign::Stays,
                class(&["schtasks /create /sc onlogon"], &[], &[]),
            ),
            (
                Sign::Watches,
                class(&["Wireshark.exe", "vmtoolsd"], &[], &[]),
            ),
            (Sign::Hides, class(&[&encoded], &[], &[])),
            (Sign::Hides, class(&[&backwards], &[], &[])),
            (
                Sign::Hides,
                class(&[], &[], &spells("java.net.URLClassLoader")),
            ),
            (
                Sign::Scrambled,
                class(&[], &[&format!("a/Key.{LINKER}")], &[]),
            ),
            (Sign::Scrambled, odd),
        ] {
            let mod_file = jar(&[("a/Fake.class", &class)]);
            assert_eq!(signs(&mod_file), [sign]);
            // It stays the same thing in another archive and under another name.
            let inside = jar(&[("assets/icon.png", &mod_file)]);
            assert_eq!(signs(&inside), [sign]);
        }
    }

    #[test]
    fn an_ordinary_mod_shows_nothing() {
        let skin = STANDARD.encode(r#"{"textures":{"SKIN":{"url":"http://textures.example/1"}}}"#);
        for class in [
            class(&[&skin, "Local State", "https://example.org"], &[], &[]),
            class(&[], &["java/net/URL.openStream", "a/B.getSessionId"], &[]),
            class(&[], &["net/minecraft/class_320.method_1674"], &[]),
            class(&[], &[&format!("scala/runtime/X.{LINKER}")], &[]),
            // Many class loaders open the files that they already know this way.
            class(
                &[],
                &[
                    "java/net/URL.openStream",
                    "java/lang/ClassLoader.defineClass",
                ],
                &[],
            ),
            class(
                &[],
                &["java/lang/invoke/MethodHandles$Lookup.defineClass"],
                &[],
            ),
        ] {
            assert_eq!(signs(&jar(&[("a/Fake.class", &class)])), []);
        }
        assert_eq!(signs(b"no archive"), []);
    }

    #[test]
    fn what_it_cannot_examine_is_not_clean() {
        let class = class(&[], &[], &[]);
        let inside = |mut file: Vec<u8>, times| {
            for _ in 0..times {
                file = jar(&[("inner.jar", &file)]);
            }
            file
        };
        let plain = jar(&[("a/Fake.class", &class)]);
        assert_eq!(signs(&inside(plain.clone(), 3)), []);
        assert_eq!(signs(&inside(plain.clone(), 4)), [Sign::Unread]);
        let mut large = class.clone();
        large.resize(MAX_ENTRY as usize + 1, 0);
        assert_eq!(signs(&jar(&[("a/Fake.class", &large)])), [Sign::Unread]);
        assert_eq!(
            signs(&jar(&[("a/Fake.class", &class[..20])])),
            [Sign::Unread]
        );
        // Something else of that size is no code.
        large[0] = 0;
        assert_eq!(signs(&jar(&[("a/music.ogg", &large)])), []);
        let mut broken = plain;
        let end = broken.windows(4).rposition(|end| end == ARCHIVE_END);
        broken[end.unwrap() + 16..][..4].fill(0xff);
        assert_eq!(signs(&broken), [Sign::Unread]);
    }
}
