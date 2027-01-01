//! A shader pack shows only with a mod that runs it, and only once that mod's settings name
//! the pack. Everything about both is here.

use super::{
    catalog::{ContentResult, ContentService},
    change::{Change, Source},
    install::{PlannedFile, Proof},
    model::{CanonicalId, ContentKind},
    provenance::ContentManifest,
    resolve::{ResolutionSelection, ResolutionTarget},
};
use crate::resources::{
    metadata::mod_id,
    mods::list_mods,
    packs::{PackFolder, list_packs},
};
use serde::Serialize;
use std::{fs, io, path::Path};
use ts_rs::TS;

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
const PACK: &str = "shaderPack";
const ENABLED: &str = "enableShaders";

/// A mod that runs shader packs. All of them keep the pack in the same way.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ShaderLoader {
    id: &'static str,
    pub(crate) title: &'static str,
    mod_id: &'static str,
    settings: &'static str,
}

/// What Axial can bring along, the first one where it exists.
pub(crate) const OFFERED: [ShaderLoader; 2] = [
    ShaderLoader {
        id: "modrinth:YL57xq9U",
        title: "Iris",
        mod_id: "iris",
        settings: "config/iris.properties",
    },
    ShaderLoader {
        id: "modrinth:GchcoXML",
        title: "Oculus",
        mod_id: "oculus",
        settings: "config/oculus.properties",
    },
];

/// What only the player brings.
const OTHERS: [ShaderLoader; 2] = [
    ShaderLoader {
        id: "modrinth:XN5jnYB4",
        title: "Angelica",
        mod_id: "angelica",
        settings: "config/shaders.properties",
    },
    // Is no mod to the loaders, and its file is known by its name.
    ShaderLoader {
        id: "",
        title: "OptiFine",
        mod_id: "optifine",
        settings: "optionsshaders.txt",
    },
];

impl ShaderLoader {
    fn is(&self, id: &CanonicalId) -> bool {
        self.id == id.as_str()
    }

    pub(crate) fn selection(&self) -> ResolutionSelection {
        ResolutionSelection {
            canonical_id: self.id.into(),
            kind: ContentKind::Mod,
            version_id: None,
        }
    }
}

/// What the shader packs of an instance need to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ShaderSupport {
    Runs {
        /// The name of the pack that the game shows.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        on: Option<String>,
    },
    /// The player has disabled the mod that runs them.
    Disabled {
        title: String,
        /// The name of its file.
        name: String,
    },
    /// This comes along with the next shader pack.
    Needs {
        canonical_id: String,
        title: String,
        /// The mod loader that it brings in turn, because the instance has none.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        loader_key: Option<String>,
    },
    /// Nothing runs shaders on this game.
    Missing,
}

/// The shader loader in a game folder, and the name of its file.
pub(super) fn installed(
    game: &Path,
    manifest: &ContentManifest,
) -> Option<(&'static ShaderLoader, String)> {
    let mods = list_mods(game).ok()?;
    let known = || OFFERED.iter().chain(&OTHERS);
    mods.into_iter().find_map(|file| {
        let plain = file.name.trim_end_matches(".disabled");
        let recorded = manifest.entries().iter().find(|entry| {
            entry.kind() == ContentKind::Mod
                && entry
                    .managed_filename()
                    .is_some_and(|name| name.as_str() == plain)
        });
        let loader = match recorded {
            Some(entry) => known().find(|loader| loader.is(entry.canonical_id())),
            None if plain.to_ascii_lowercase().contains("optifine") => OTHERS.last(),
            None => {
                let id = mod_id(&game.join("mods").join(&file.name))?;
                known().find(|loader| loader.mod_id == id)
            }
        };
        Some((loader?, file.name))
    })
}

/// What this game folder alone tells about its shaders.
pub(super) fn support(game: &Path, manifest: &ContentManifest) -> Option<ShaderSupport> {
    let (loader, name) = installed(game, manifest)?;
    if name.ends_with(".disabled") {
        let title = loader.title.into();
        return Some(ShaderSupport::Disabled { title, name });
    }
    let settings = read(game, loader).ok().flatten().unwrap_or_default();
    let is_on = value(&settings, ENABLED).as_deref() != Some("false");
    let on = value(&settings, PACK).filter(|pack| is_on && packs(game).contains(pack));
    Some(ShaderSupport::Runs { on })
}

/// The one of Axial's shader loaders that has a version for this game.
pub(crate) async fn for_game(
    service: &ContentService,
    target: &ResolutionTarget,
) -> ContentResult<Option<&'static ShaderLoader>> {
    let filter = target.filter_for(ContentKind::Mod);
    for loader in &OFFERED {
        let id = CanonicalId(loader.id.into());
        match service.versions(&id, &filter).await {
            Ok(versions) if versions.iter().any(|it| it.primary_file().is_some()) => {
                return Ok(Some(loader));
            }
            Err(error) if !error.is_not_found() => return Err(error),
            _ => {}
        }
    }
    Ok(None)
}

pub(super) fn is_chosen(selections: &[ResolutionSelection]) -> bool {
    selections.iter().any(|selection| {
        let mut known = OFFERED.iter().chain(&OTHERS);
        known.any(|loader| loader.id == selection.canonical_id)
    })
}

/// Names the pack in the settings that is to show after a change of the content: the new one, or
/// for a new shader loader the only one. A pack that the player has chosen stays chosen, also
/// when its update has another name, and so do shaders that they have switched off.
pub(super) fn switch_on(
    game: &Path,
    before: &ContentManifest,
    files: &[PlannedFile],
) -> Option<Change> {
    let old_name = |file: &PlannedFile| before.find(&file.canonical_id)?.managed_filename();
    let is_new = |file: &&PlannedFile| before.find(&file.canonical_id).is_none();
    let is_coming = |loader: &&ShaderLoader| {
        files
            .iter()
            .filter(is_new)
            .any(|it| loader.is(&it.canonical_id))
    };
    let coming = OFFERED.iter().find(is_coming);
    let shaders = || files.iter().filter(|it| it.kind == ContentKind::ShaderPack);
    if coming.is_none() && shaders().next().is_none() {
        return None;
    }
    let loader = coming.or_else(|| Some(installed(game, before)?.0))?;
    let old = read(game, loader).ok()?;
    let settings = old.as_deref().unwrap_or_default();
    let chosen = value(settings, PACK);
    let is_chosen = |name: &str| chosen.as_deref() == Some(name);
    let there = packs(game);
    let update = shaders().find(|file| old_name(file).is_some_and(|name| is_chosen(name.as_str())));
    let next = if let Some(update) = update {
        update.file.filename.as_str()
    } else if there.iter().any(|name| is_chosen(name))
        || value(settings, ENABLED).as_deref() == Some("false")
    {
        return None;
    } else {
        let new: Vec<_> = shaders().filter(is_new).collect();
        match (new.as_slice(), there.as_slice()) {
            ([new], _) => &new.file.filename,
            ([], [only]) if coming.is_some() => only,
            _ => return None,
        }
    };
    if is_chosen(next) {
        return None;
    }
    let new = with(settings, PACK, next);
    Some(Change {
        path: loader.settings.into(),
        before: old.as_deref().map(Proof::bytes),
        after: Some(Proof::bytes(&new)),
        source: Some(Source::Written(new)),
    })
}

/// Shows this pack from the next start on.
pub(crate) fn turn_on(game: &Path, manifest: &ContentManifest, name: &str) -> io::Result<()> {
    let (loader, _) = installed(game, manifest).ok_or(io::ErrorKind::NotFound)?;
    if !packs(game).iter().any(|pack| pack == name) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut settings = with(&read(game, loader)?.unwrap_or_default(), PACK, name);
    if value(&settings, ENABLED).as_deref() == Some("false") {
        settings = with(&settings, ENABLED, "true");
    }
    let file = axial_fs::inside(game, loader.settings)?;
    fs::create_dir_all(file.parent().unwrap_or(game))?;
    axial_fs::write(&file, &settings)
}

/// The names of the packs that the game can show.
fn packs(game: &Path) -> Vec<String> {
    let listed = list_packs(game, PackFolder::ShaderPacks).unwrap_or_default();
    let listed = listed.into_iter().filter(|pack| pack.enabled);
    listed.map(|pack| pack.name).collect()
}

fn read(game: &Path, loader: &ShaderLoader) -> io::Result<Option<Vec<u8>>> {
    match axial_fs::read(
        &axial_fs::inside(game, loader.settings)?,
        MAX_SETTINGS_BYTES,
    ) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        settings => settings.map(Some),
    }
}

/// What a line of Java properties gives this key.
fn in_line<'a>(line: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let rest = line.trim_ascii_start().strip_prefix(key.as_bytes())?;
    let rest = rest.trim_ascii_start();
    let value = rest
        .strip_prefix(b"=")
        .or_else(|| rest.strip_prefix(b":"))?;
    Some(value.trim_ascii())
}

fn value(settings: &[u8], key: &str) -> Option<String> {
    let mut lines = settings.rsplit(|byte| *byte == b'\n');
    let raw = lines.find_map(|line| in_line(line, key))?;
    // They are Latin-1, with a backslash as the escape character.
    let mut raw = raw.iter().map(|byte| char::from(*byte));
    let mut units = Vec::new();
    while let Some(letter) = raw.next() {
        let letter = match letter {
            '\\' => raw.next()?,
            letter => {
                units.push(letter as u16);
                continue;
            }
        };
        if letter == 'u' {
            let code: String = raw.by_ref().take(4).collect();
            units.push(u16::from_str_radix(&code, 16).ok()?);
        } else {
            units.push(letter as u16);
        }
    }
    String::from_utf16(&units).ok()
}

/// The same settings with this value, and every other line as it was.
fn with(settings: &[u8], key: &str, value: &str) -> Vec<u8> {
    let mut line = format!("{key}={}", escaped(value)).into_bytes();
    line.push(b'\n');
    let mut is_written = false;
    let mut written = Vec::with_capacity(settings.len() + line.len());
    for old in settings.split_inclusive(|byte| *byte == b'\n') {
        if in_line(old, key).is_none() {
            written.extend_from_slice(old);
        } else if !is_written {
            written.extend_from_slice(&line);
            is_written = true;
        }
    }
    if !is_written {
        if written.last().is_some_and(|last| *last != b'\n') {
            written.push(b'\n');
        }
        written.extend_from_slice(&line);
    }
    written
}

fn escaped(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for unit in value.encode_utf16() {
        match unit {
            0x5c => escaped.push_str("\\\\"),
            0x20..=0x7e => escaped.push(char::from(unit as u8)),
            _ => escaped.push_str(&format!("\\u{unit:04x}")),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::model::{FileRef, ProviderId};
    use crate::content::provenance::ManifestEntry;

    fn planned(project: &str, kind: ContentKind, filename: &str) -> PlannedFile {
        PlannedFile::new(
            CanonicalId::for_project(ProviderId::Modrinth, project),
            ProviderId::Modrinth,
            project.into(),
            "version".into(),
            kind,
            FileRef {
                url: format!("https://cdn.modrinth.com/{project}"),
                filename: filename.into(),
                sha1: None,
                sha512: Some("a".repeat(128)),
                size: Some(1),
                primary: true,
            },
            Vec::new(),
            None,
        )
        .unwrap()
    }

    fn iris() -> PlannedFile {
        planned("YL57xq9U", ContentKind::Mod, "iris.jar")
    }

    fn pack(project: &str, filename: &str) -> PlannedFile {
        planned(project, ContentKind::ShaderPack, filename)
    }

    /// An instance with these files of Axial, and with these packs of the player.
    fn game(files: &[PlannedFile], own: &[&str]) -> (tempfile::TempDir, ContentManifest) {
        let game = tempfile::tempdir().unwrap();
        let mut manifest = ContentManifest::default();
        for folder in ["mods", "shaderpacks", "config"] {
            fs::create_dir(game.path().join(folder)).unwrap();
        }
        for it in files {
            let folder = it.kind.install_subdir().unwrap();
            fs::write(game.path().join(folder).join(&it.file.filename), "x").unwrap();
            let entry = ManifestEntry::managed(
                it.canonical_id.clone(),
                it.provider,
                it.project_id.clone(),
                it.version_id.clone(),
                it.kind,
                &it.file,
                Vec::new(),
                None,
            );
            manifest.try_upsert(entry.unwrap()).unwrap();
        }
        for name in own {
            fs::write(game.path().join("shaderpacks").join(name), "x").unwrap();
        }
        (game, manifest)
    }

    fn settings(change: Option<Change>) -> Option<String> {
        let Some(Source::Written(bytes)) = change?.source else {
            panic!("settings are written");
        };
        Some(String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn a_new_pack_is_on_and_a_new_loader_turns_on_the_only_one() {
        let (empty, none) = game(&[], &[]);
        let on = |files: &[PlannedFile]| settings(switch_on(empty.path(), &none, files));
        let first = on(&[iris(), pack("light", "Lumière.zip")]);
        assert_eq!(first.as_deref(), Some("shaderPack=Lumi\\u00e8re.zip\n"));
        assert_eq!(on(&[iris()]), None);
        assert_eq!(on(&[pack("light", "light.zip")]), None);
        assert_eq!(on(&[iris(), pack("a", "a.zip"), pack("b", "b.zip")]), None);

        let (waiting, none) = game(&[], &["old.zip"]);
        let on = |files: &[PlannedFile]| settings(switch_on(waiting.path(), &none, files));
        assert_eq!(on(&[iris()]).as_deref(), Some("shaderPack=old.zip\n"));
        let both = on(&[iris(), pack("light", "light.zip")]);
        assert_eq!(both.as_deref(), Some("shaderPack=light.zip\n"));
    }

    #[test]
    fn what_the_player_has_chosen_stays() {
        let (game, manifest) = game(&[iris(), pack("light", "light-1.zip")], &["own.zip"]);
        let file = game.path().join("config/iris.properties");
        let after = |now: &str, files: &[PlannedFile]| {
            fs::write(&file, now).unwrap();
            settings(switch_on(game.path(), &manifest, files))
        };
        let second = [pack("dark", "dark.zip")];
        for now in [
            "shaderPack=light-1.zip\n",
            "shaderPack=own.zip\n",
            "enableShaders=false\nshaderPack=\n",
        ] {
            assert_eq!(after(now, &second), None, "{now}");
        }
        // Nothing is chosen, or a pack that is gone.
        let comment = "#Iris\r\ncolorSpace=SRGB\r\n";
        for none in ["shaderPack=\r\n", "shaderPack=gone.zip\r\n"] {
            let now = format!("{comment}{none}enableShaders=true");
            let turned = format!("{comment}shaderPack=dark.zip\nenableShaders=true");
            assert_eq!(after(&now, &second), Some(turned));
        }
        // An update follows the pack, and turns on nothing else.
        let update = [pack("light", "light-2.zip")];
        let followed = after("enableShaders=false\nshaderPack=light-1.zip\n", &update);
        let expected = "enableShaders=false\nshaderPack=light-2.zip\n";
        assert_eq!(followed.as_deref(), Some(expected));
        assert_eq!(after("shaderPack=\n", &update), None);
    }

    #[test]
    fn the_folder_tells_which_pack_shows_and_another_one_can_be_chosen() {
        let (game, manifest) = game(&[pack("light", "light.zip")], &["Größe 光.zip"]);
        let game = game.path();
        assert_eq!(support(game, &manifest), None);
        // A file of the player is known by what it says about itself.
        let jar =
            crate::resources::metadata::tests::jar(&[("fabric.mod.json", br#"{"id":"iris"}"#)]);
        fs::write(game.join("mods/mine.jar"), jar).unwrap();
        let runs = |on: Option<&str>| {
            let on = on.map(str::to_owned);
            assert_eq!(support(game, &manifest), Some(ShaderSupport::Runs { on }));
        };
        runs(None);
        let file = game.join("config/iris.properties");
        fs::write(
            &file,
            "enableShaders=false\nshaderPack=light.zip\nkeep=me\n",
        )
        .unwrap();
        runs(None);
        turn_on(game, &manifest, "Größe 光.zip").unwrap();
        runs(Some("Größe 光.zip"));
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "enableShaders=true\nshaderPack=Gr\\u00f6\\u00dfe \\u5149.zip\nkeep=me\n"
        );
        assert!(turn_on(game, &manifest, "gone.zip").is_err());
        fs::rename(
            game.join("mods/mine.jar"),
            game.join("mods/mine.jar.disabled"),
        )
        .unwrap();
        let disabled = ShaderSupport::Disabled {
            title: "Iris".into(),
            name: "mine.jar.disabled".into(),
        };
        assert_eq!(support(game, &manifest), Some(disabled));
    }
}
