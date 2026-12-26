//! MultiMC and the launchers that began as a copy of it. All of them write the
//! same files; see `docs/IMPORT.md`.

use super::{
    Found, Launcher, Note, Problem, Version, moment,
    notes::Notes,
    outside::Outside,
    settings::{java_arguments, memory, window},
};
use crate::settings::InstanceSettings;
use axial_fs::EntryKind;
use axial_minecraft::LoaderComponentId;
use std::{collections::BTreeMap, io, path::Path};

/// Every launcher names its settings after itself.
const CONFIGS: [(&str, Launcher); 7] = [
    ("prismlauncher.cfg", Launcher::Prism),
    ("multimc.cfg", Launcher::Multimc),
    ("polymc.cfg", Launcher::Polymc),
    ("ultimmc.cfg", Launcher::Ultimmc),
    ("elyprismlauncher.cfg", Launcher::Elyprism),
    ("freesmlauncher.cfg", Launcher::Freesm),
    ("fjordlauncher.cfg", Launcher::Fjord),
];
const MAX_FOLDERS: usize = 32;

/// Everything in the instance folders that the launcher is set to use, when
/// this is the folder of such a launcher.
pub(super) fn instances(root: &Outside) -> Option<io::Result<Vec<Found>>> {
    let (name, launcher) = CONFIGS.iter().find(|(name, _)| root.has_file(name))?;
    let config = root.text(name).map(|text| Ini::parse(&text));
    Some(config.and_then(|config| read_all(root, *launcher, &config)))
}

fn read_all(root: &Outside, launcher: Launcher, config: &Ini) -> io::Result<Vec<Found>> {
    let folder = |key, usual| {
        let set = config.text(key).filter(|folder| !folder.is_empty());
        root.path().join(Path::new(set.unwrap_or(usual)))
    };
    let icons = root.elsewhere(&folder("IconsDir", "icons"));
    let icons = icons.and_then(|icons| Ok((icons.names(EntryKind::File)?, icons)));
    let more = config.text("AdditionalInstanceDirs").unwrap_or_default();
    let more: Vec<String> = serde_json::from_str(more).unwrap_or_default();
    let mut folders = vec![folder("InstanceDir", "instances")];
    folders.extend(more.iter().map(|folder| root.path().join(folder)));
    let mut found = Vec::new();
    for path in folders.iter().take(MAX_FOLDERS) {
        let folder = match root.elsewhere(path) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for folder in folder.folders()? {
            let Some((mut instance, icon)) = read(&folder) else {
                continue;
            };
            instance.launcher = launcher;
            instance.picture = icons.as_ref().ok().and_then(|(names, icons)| {
                let stem = |name: &str| name.rsplit_once('.').map(|(stem, _)| stem.to_owned());
                let name = names.iter().find(|name| stem(name) == icon)?;
                icons.picture(name)
            });
            found.push(instance);
        }
    }
    Ok(found)
}

pub(super) fn instance(folder: &Outside) -> Option<Found> {
    read(folder).map(|(found, _)| found)
}

/// An instance and the key of its picture in the launcher's own folder.
fn read(folder: &Outside) -> Option<(Found, Option<String>)> {
    let config = Ini::parse(&folder.text("instance.cfg").ok()?);
    let name = config.text("name").map(str::to_owned);
    let mut found = Found::new(Launcher::Multimc, name, folder);
    let played = config.number("lastLaunchTime");
    found.last_played = played.and_then(|milliseconds| moment(milliseconds / 1000));
    found.version = pack(folder);
    let mut found = found.plays_in(folder, &["minecraft", ".minecraft"]);
    settings(&config, &mut found.settings);
    if config.on("OverrideCommands") || config.on("OverrideEnv") {
        found.notes.push(Note::StartCommands);
    }
    // These change the game itself, so the copy would be a different game.
    let has_files = |name: &&str| {
        let files = folder.folder(name);
        let files = files.and_then(|folder| folder.names(EntryKind::File));
        files.is_ok_and(|files| !files.is_empty())
    };
    if ["patches", "jarmods"].iter().any(has_files) {
        found.notes.push(Note::Patches);
    }
    Some((found, config.text("iconKey").map(str::to_owned)))
}

fn pack(folder: &Outside) -> Result<Version, Problem> {
    let pack: Notes = folder.json("mmc-pack.json").map_err(|_| Problem::Damaged)?;
    let components: Vec<Notes> = pack.get("components").unwrap_or_default();
    let (mut minecraft, mut loader) = (None, None);
    let switched_on = |component: &Notes| component.get("disabled") != Some(true);
    for component in components.into_iter().filter(switched_on) {
        let uid = component.text("uid").unwrap_or_default();
        if uid == "net.minecraft" {
            minecraft = component.text("version");
        } else if let Some(id) = LoaderComponentId::parse(&uid) {
            let version = component.text("version").unwrap_or_default();
            loader = Some((id.short_key().to_owned(), version));
        } else if uid == "com.mumfrey.liteloader" {
            return Err(Problem::Loader("LiteLoader".into()));
        }
    }
    Version::new(minecraft.ok_or(Problem::Damaged)?, loader)
}

/// Each setting counts only when its switch is on.
fn settings(config: &Ini, settings: &mut InstanceSettings) {
    if config.on("OverrideJavaArgs") {
        java_arguments(settings, config.text("JvmArgs").unwrap_or_default());
    }
    if config.on("OverrideMemory") {
        let (max, min) = (config.number("MaxMemAlloc"), config.number("MinMemAlloc"));
        memory(settings, max, min);
    }
    if config.on("OverrideWindow") && !config.on("LaunchMaximized") {
        let (width, height) = ("MinecraftWinWidth", "MinecraftWinHeight");
        window(settings, config.number(width), config.number(height));
    }
}

/// `instance.cfg`: a QSettings file, or the older list of lines without
/// sections that MultiMC still writes.
#[derive(Debug, Default)]
struct Ini(BTreeMap<String, String>);

impl Ini {
    fn parse(text: &str) -> Self {
        let mut lines = text.lines().map(str::trim);
        let modern = lines.any(|line| line.starts_with("ConfigVersion"));
        let mut general = true;
        let mut values = BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[') {
                general = section.eq_ignore_ascii_case("general]");
            } else if general
                && !line.starts_with(['#', ';'])
                && let Some((key, value)) = line.split_once('=')
            {
                let value = value.trim();
                let value = if modern {
                    quoted(value)
                } else {
                    unescape(without_comment(value))
                };
                values.insert(key.trim().to_owned(), value);
            }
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

/// Qt writes `\xe9` for one letter, Java `\u00e9`.
pub(super) fn unescape(value: &str) -> String {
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
            Some('x' | 'u') => {
                let mut code = 0;
                for _ in 0..4 {
                    let digit = characters.peek().and_then(|digit| digit.to_digit(16));
                    let Some(digit) = digit else { break };
                    code = code * 16 + digit;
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
            "[General]\nConfigVersion=1.3\nname=\"Caf\\xe9, \\\"night\\\"\"\nOverrideMemory=true\nMaxMemAlloc=6144\nJvmArgs=-XX:+UseZGC -Da=b\n[UI]\nname=other\n",
        );
        assert_eq!(modern.text("name"), Some("Caf\u{e9}, \"night\""));
        assert!(modern.on("OverrideMemory"));
        assert_eq!(modern.number("MaxMemAlloc"), Some(6144));
        assert_eq!(modern.text("JvmArgs"), Some("-XX:+UseZGC -Da=b"));

        let old = Ini::parse(
            "# written by hand\nname=Skyblock \\#3 # best one\nOverrideJavaArgs=false\nnotes=a\\nb\n",
        );
        assert_eq!(old.text("name"), Some("Skyblock #3"));
        assert_eq!(old.text("notes"), Some("a\nb"));
        assert!(!old.on("OverrideJavaArgs"));
    }

    #[test]
    fn a_setting_counts_only_when_its_switch_is_on() {
        let read = |text: &str| {
            let mut read = InstanceSettings::default();
            settings(&Ini::parse(text), &mut read);
            read
        };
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
