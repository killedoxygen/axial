//! Prism Launcher and MultiMC. Both write the same files; see `docs/IMPORT.md`.

use super::{
    Found, Launcher, Note, Problem, Settings, Version,
    outside::Outside,
    settings::{split_memory, window},
};
use axial_fs::EntryKind;
use axial_minecraft::LoaderComponentId;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

const CONFIGS: [&str; 3] = ["prismlauncher.cfg", "multimc.cfg", "polymc.cfg"];
const TEXT_LIMIT: u64 = 1024 * 1024;
const MAX_FOLDERS: usize = 32;

pub(super) fn is_root(folder: &Outside) -> bool {
    CONFIGS.iter().any(|name| folder.has_file(name))
}

pub(super) fn is_instance(folder: &Outside) -> bool {
    folder.has_file("instance.cfg")
}

pub(super) fn launcher(folder: &Outside) -> Launcher {
    if folder.has_file("multimc.cfg") && !folder.has_file("prismlauncher.cfg") {
        Launcher::MultiMc
    } else {
        Launcher::Prism
    }
}

/// Instance folders the launcher is set to use, the usual one first.
pub(super) fn instance_folders(root: &Outside) -> Vec<PathBuf> {
    let config = CONFIGS
        .iter()
        .find_map(|name| root.read(name, TEXT_LIMIT).ok())
        .map(|bytes| Ini::parse(&bytes))
        .unwrap_or_default();
    let main = config
        .text("InstanceDir")
        .filter(|folder| !folder.is_empty())
        .unwrap_or("instances")
        .to_owned();
    let more = config
        .text("AdditionalInstanceDirs")
        .and_then(|list| serde_json::from_str::<Vec<String>>(list).ok())
        .unwrap_or_default();
    let mut folders = Vec::new();
    for folder in std::iter::once(main).chain(more).take(MAX_FOLDERS) {
        let folder = root.path().join(Path::new(&folder));
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

pub(super) fn instances(folder: &Outside, launcher: Launcher) -> io::Result<Vec<Found>> {
    Ok(folder
        .names(EntryKind::Directory)?
        .iter()
        .filter_map(|name| folder.folder(name).ok())
        .filter(is_instance)
        .map(|folder| instance(&folder, launcher))
        .collect())
}

pub(super) fn instance(folder: &Outside, launcher: Launcher) -> Found {
    let config = folder
        .read("instance.cfg", TEXT_LIMIT)
        .map(|bytes| Ini::parse(&bytes))
        .unwrap_or_default();
    let game = ["minecraft", ".minecraft"]
        .iter()
        .find_map(|name| folder.folder(name).ok());
    let mut found = Found::new(
        launcher,
        config
            .text("name")
            .map(str::to_owned)
            .unwrap_or_else(|| folder.folder_name()),
        game.as_ref().unwrap_or(folder).path().to_owned(),
    );
    found.last_played = config
        .number("lastLaunchTime")
        .and_then(|milliseconds| super::moment(milliseconds / 1000));
    found.version = match (game.is_some(), pack(folder)) {
        (true, Ok(version)) => version,
        (false, _) => Version::Unknown(Problem::NoGameFolder),
        (true, Err(problem)) => Version::Unknown(problem),
    };
    found.settings = settings(&config);
    if config.on("OverrideCommands") || config.on("OverrideEnv") {
        found.notes.push(Note::StartCommands);
    }
    // These change the game itself, so the copy would be a different game.
    for (name, what) in [("patches", Note::Patches), ("jarmods", Note::Patches)] {
        if folder
            .folder(name)
            .and_then(|folder| folder.names(EntryKind::File))
            .is_ok_and(|files| !files.is_empty())
            && !found.notes.contains(&what)
        {
            found.notes.push(what);
        }
    }
    found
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
    Version::known(minecraft.ok_or(Problem::Damaged)?, loader)
}

fn settings(config: &Ini) -> Settings {
    let mut settings = Settings::default();
    if config.on("OverrideJavaArgs") {
        split_memory(config.text("JvmArgs").unwrap_or_default(), &mut settings);
    }
    if config.on("OverrideMemory") {
        settings.set_memory(config.number("MaxMemAlloc"), config.number("MinMemAlloc"));
    }
    if config.on("OverrideWindow") && !config.on("LaunchMaximized") {
        window(
            config.number("MinecraftWinWidth"),
            config.number("MinecraftWinHeight"),
            &mut settings,
        );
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
        let read = |text: &str| settings(&Ini::parse(text.as_bytes()));
        assert_eq!(
            read("ConfigVersion=1.3\nMaxMemAlloc=8192\nJvmArgs=-Xss2m\nMinecraftWinWidth=1280\n"),
            Settings::default()
        );
        assert_eq!(
            read(
                "ConfigVersion=1.3\nOverrideMemory=true\nMaxMemAlloc=8192\nMinMemAlloc=512\nOverrideJavaArgs=true\nJvmArgs=-Xmx4G -Xss2m\nOverrideWindow=true\nMinecraftWinWidth=1280\nMinecraftWinHeight=720\n"
            ),
            Settings {
                max_memory_mb: 8192,
                min_memory_mb: 512,
                java_arguments: "-Xss2m".into(),
                window_width: 1280,
                window_height: 720,
            }
        );
    }
}
