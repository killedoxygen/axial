//! Prism Launcher and MultiMC. Both write the same files; see `docs/IMPORT.md`.

use super::{
    Found, Launcher, Note, Problem, Version, moment,
    outside::Outside,
    settings::{java_arguments, memory, window},
};
use crate::settings::InstanceSettings;
use axial_fs::EntryKind;
use axial_minecraft::LoaderComponentId;
use serde::Deserialize;
use std::{collections::BTreeMap, io, path::Path};

const CONFIGS: [&str; 3] = ["prismlauncher.cfg", "multimc.cfg", "polymc.cfg"];
const TEXT_LIMIT: u64 = 1024 * 1024;
const MAX_FOLDERS: usize = 32;

pub(super) fn is_root(folder: &Outside) -> bool {
    CONFIGS.iter().any(|name| folder.has_file(name))
}

pub(super) fn is_instance(folder: &Outside) -> bool {
    folder.has_file("instance.cfg")
}

/// Everything in the instance folders that the launcher is set to use.
pub(super) fn instances(root: &Outside) -> io::Result<Vec<Found>> {
    let name = CONFIGS.iter().find(|name| root.has_file(name));
    let config = Ini::parse(&root.read(name.unwrap_or(&CONFIGS[0]), TEXT_LIMIT)?);
    let launcher = match name {
        Some(&"multimc.cfg") => Launcher::MultiMc,
        _ => Launcher::Prism,
    };
    let folder = |key, usual| {
        let set = config.text(key).filter(|folder| !folder.is_empty());
        root.path().join(Path::new(set.unwrap_or(usual)))
    };
    let icons = root.elsewhere(&folder("IconsDir", "icons"));
    let icons = icons.and_then(|icons| Ok((icons.names(EntryKind::File)?, icons)));
    let more = config
        .text("AdditionalInstanceDirs")
        .and_then(|list| serde_json::from_str::<Vec<String>>(list).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|folder| root.path().join(folder));
    let mut found = Vec::new();
    for path in std::iter::once(folder("InstanceDir", "instances"))
        .chain(more)
        .take(MAX_FOLDERS)
    {
        let folder = match root.elsewhere(&path) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for name in folder.names(EntryKind::Directory)? {
            let Ok(folder) = folder.folder(&name) else {
                continue;
            };
            if is_instance(&folder) {
                let (mut instance, icon) = read(&folder);
                instance.launcher = launcher;
                instance.picture = icons.as_ref().ok().and_then(|(names, icons)| {
                    let stem = |name: &str| name.rsplit_once('.').map(|(stem, _)| stem.to_owned());
                    let name = names.iter().find(|name| stem(name) == icon)?;
                    icons.picture(name)
                });
                found.push(instance);
            }
        }
    }
    Ok(found)
}

pub(super) fn instance(folder: &Outside) -> Found {
    read(folder).0
}

/// An instance and the key of its picture in the launcher's own folder.
fn read(folder: &Outside) -> (Found, Option<String>) {
    let config = folder
        .read("instance.cfg", TEXT_LIMIT)
        .map(|bytes| Ini::parse(&bytes))
        .unwrap_or_default();
    let game = ["minecraft", ".minecraft"]
        .iter()
        .find_map(|name| folder.folder(name).ok());
    let mut found = Found::new(
        Launcher::Prism,
        config.text("name").unwrap_or(&folder.folder_name()),
        game.as_ref().unwrap_or(folder).path(),
    );
    found.last_played = config
        .number("lastLaunchTime")
        .and_then(|milliseconds| moment(milliseconds / 1000));
    found.version = match game {
        Some(_) => pack(folder),
        None => Err(Problem::NoGameFolder),
    };
    found.settings = settings(&config, found.settings);
    if config.on("OverrideCommands") || config.on("OverrideEnv") {
        found.notes.push(Note::StartCommands);
    }
    // These change the game itself, so the copy would be a different game.
    let has_files = |name: &&str| {
        folder
            .folder(name)
            .and_then(|folder| folder.names(EntryKind::File))
            .is_ok_and(|files| !files.is_empty())
    };
    if ["patches", "jarmods"].iter().any(has_files) {
        found.notes.push(Note::Patches);
    }
    (found, config.text("iconKey").map(str::to_owned))
}

#[derive(Deserialize)]
struct Pack {
    #[serde(default)]
    components: Vec<Component>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Component {
    uid: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    disabled: bool,
}

fn pack(folder: &Outside) -> Result<Version, Problem> {
    let pack: Pack = folder
        .json("mmc-pack.json", TEXT_LIMIT)
        .map_err(|_| Problem::Damaged)?;
    let mut minecraft = None;
    let mut loader = None;
    for component in pack
        .components
        .into_iter()
        .filter(|component| !component.disabled)
    {
        if component.uid == "net.minecraft" {
            minecraft = Some(component.version);
        } else if let Some(id) = LoaderComponentId::parse(&component.uid) {
            loader = Some((id, component.version));
        } else if component.uid == "com.mumfrey.liteloader" {
            return Err(Problem::Loader("LiteLoader".into()));
        }
    }
    Version::new(
        minecraft.ok_or(Problem::Damaged)?,
        loader
            .as_ref()
            .map(|(component, version)| (*component, version.as_str())),
    )
}

/// Each setting counts only when its switch is on.
fn settings(config: &Ini, mut settings: InstanceSettings) -> InstanceSettings {
    if config.on("OverrideJavaArgs") {
        java_arguments(&mut settings, config.text("JvmArgs").unwrap_or_default());
    }
    if config.on("OverrideMemory") {
        let (max, min) = (config.number("MaxMemAlloc"), config.number("MinMemAlloc"));
        memory(&mut settings, max, min);
    }
    if config.on("OverrideWindow") && !config.on("LaunchMaximized") {
        let (width, height) = ("MinecraftWinWidth", "MinecraftWinHeight");
        window(&mut settings, config.number(width), config.number(height));
    }
    settings
}

/// `instance.cfg`: a QSettings file, or the older list of lines without
/// sections that MultiMC still writes.
#[derive(Debug, Default)]
struct Ini(BTreeMap<String, String>);

impl Ini {
    fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let modern = text
            .lines()
            .any(|line| line.trim_start().starts_with("ConfigVersion"));
        let mut general = true;
        let mut values = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[') {
                general = section
                    .trim_end_matches(']')
                    .eq_ignore_ascii_case("general");
                continue;
            }
            if !general || line.starts_with(['#', ';']) {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let value = if modern {
                quoted(value)
            } else {
                unescape(without_comment(value))
            };
            values.insert(key.trim().to_owned(), value);
        }
        Self(values)
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    fn number(&self, key: &str) -> Option<i64> {
        self.text(key)?.trim().parse().ok()
    }

    fn on(&self, key: &str) -> bool {
        self.text(key)
            .is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1")
    }
}

/// QSettings writes text with special characters in quotes.
fn quoted(value: &str) -> String {
    let inner = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'));
    unescape(inner.unwrap_or(value))
}

fn without_comment(value: &str) -> &str {
    let mut escaped = false;
    for (index, character) in value.char_indices() {
        if character == '#' && !escaped {
            return value[..index].trim_end();
        }
        escaped = character == '\\' && !escaped;
    }
    value
}

fn unescape(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        if character != '\\' {
            text.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('r') => text.push('\r'),
            Some('x') => {
                let mut code = 0_u32;
                while let Some(digit) = characters.peek().and_then(|digit| digit.to_digit(16)) {
                    code = code.wrapping_mul(16).wrapping_add(digit);
                    characters.next();
                }
                text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            Some(other) => text.push(other),
            None => text.push('\\'),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_generations_of_the_settings_file_are_read() {
        let modern = Ini::parse(
            b"[General]\nConfigVersion=1.3\nname=\"Caf\\xe9, \\\"night\\\"\"\nOverrideMemory=true\nMaxMemAlloc=6144\nJvmArgs=-XX:+UseZGC -Da=b\n[UI]\nname=other\n",
        );
        assert_eq!(modern.text("name"), Some("Caf\u{e9}, \"night\""));
        assert!(modern.on("OverrideMemory"));
        assert_eq!(modern.number("MaxMemAlloc"), Some(6144));
        assert_eq!(modern.text("JvmArgs"), Some("-XX:+UseZGC -Da=b"));

        let old = Ini::parse(
            b"# written by hand\nname=Skyblock \\#3 # best one\nOverrideJavaArgs=false\nnotes=a\\nb\n",
        );
        assert_eq!(old.text("name"), Some("Skyblock #3"));
        assert_eq!(old.text("notes"), Some("a\nb"));
        assert!(!old.on("OverrideJavaArgs"));
    }

    #[test]
    fn a_setting_counts_only_when_its_switch_is_on() {
        let read = |text: &str| settings(&Ini::parse(text.as_bytes()), InstanceSettings::default());
        assert_eq!(
            read("ConfigVersion=1.3\nMaxMemAlloc=8192\nJvmArgs=-Xss2m\nMinecraftWinWidth=1280\n"),
            InstanceSettings::default()
        );
        assert_eq!(
            read(
                "ConfigVersion=1.3\nOverrideMemory=true\nMaxMemAlloc=8192\nMinMemAlloc=512\nOverrideJavaArgs=true\nJvmArgs=-Xmx4G -Xss2m\nOverrideWindow=true\nMinecraftWinWidth=1280\nMinecraftWinHeight=720\n"
            ),
            InstanceSettings {
                max_memory_mb: 8192,
                min_memory_mb: 512,
                extra_jvm_args: "-Xss2m".into(),
                window_width: 1280,
                window_height: 720,
                ..Default::default()
            }
        );
    }
}
