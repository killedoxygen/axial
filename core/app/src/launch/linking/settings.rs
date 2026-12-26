//! Mods choose their changes to the game from the player's files. Linking
//! therefore runs in a copy of the game folder and reports each path that
//! anything looked at. A linked launch needs those paths, whether they exist or
//! not, to be in one of the two states that they had around that run.

use super::{refused, translated};
use crate::{
    files::{PortableName, ScopedDirectory, ScopedPath},
    launch::compiler::java_path,
};
use axial_minecraft::managed_path::ManagedLibraryOperation;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Component, Path, PathBuf},
};

const FML: &str = "config/fml.toml";
const EARLY_WINDOW: &str = "earlyWindow";
/// Known to matter only to a running game, and often large.
const LEFT: [&str; 6] = [
    "saves",
    "screenshots",
    "resourcepacks",
    "shaderpacks",
    "logs",
    "crash-reports",
];
const MAX_FILES: usize = 4096;
/// Some mods keep libraries that they downloaded in the game folder.
const MAX_FILE: u64 = 64 << 20;
/// A larger folder holds data.
const MAX_FOLDER: u64 = 256 << 20;
const MAX_PATHS: usize = 8192;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub(super) struct Settings(BTreeMap<String, Look>);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Look {
    seen: Seen,
    /// An unchanged original needs no second read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    states: [State; 2],
}

/// What the loader learned about a path. A later kind includes the earlier ones.
#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Seen {
    Presence,
    Contents,
    Names,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Absent,
    Present,
    File(String),
    Folder,
    Names(String),
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A comment like `#Tue Dec 22 16:59:35 CET 2026`.
fn is_date(line: &str) -> bool {
    let parts: Vec<_> = line.split(' ').collect();
    matches!(parts[..], [day, month, date, time, _, year]
        if day.starts_with('#') && day.len() == 4 && month.len() == 3
            && date.parse::<u8>().is_ok() && year.parse::<u16>().is_ok()
            && time.len() == 8 && time.split(':').all(|part| part.parse::<u8>().is_ok()))
}

/// What a file means to its reader.
fn content(path: &str, bytes: &[u8]) -> String {
    let lines = || std::str::from_utf8(bytes).ok().map(str::lines);
    if path == FML
        && let Some(lines) = lines()
    {
        // Forge completes this file as it starts, but not with every empty default.
        let mut lines: Vec<_> = lines
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with(['#']))
            .filter(|line| !line.starts_with(EARLY_WINDOW) && !line.ends_with("= {}"))
            .collect();
        lines.sort_unstable();
        return sha(lines.join("\n").as_bytes());
    }
    // Some mods write their keys in a new order each time.
    if path.ends_with(".json")
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes)
    {
        return sha(value.to_string().as_bytes());
    }
    // Java's own settings writer puts the time into a comment.
    if let Some(lines) = lines()
        && bytes.starts_with(b"#")
    {
        let lines: Vec<_> = lines.filter(|line| !is_date(line)).collect();
        return sha(lines.join("\n").as_bytes());
    }
    sha(bytes)
}

fn is_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Long numbers in the name of a file are a time or a process of an earlier run.
fn without_runs(name: &str) -> String {
    let mut kept = String::with_capacity(name.len());
    for part in name.split_inclusive(|c: char| !c.is_ascii_digit()) {
        let digits = part.trim_end_matches(|c: char| !c.is_ascii_digit());
        if digits.len() >= 4 {
            kept.push('#');
            kept.push_str(&part[digits.len()..]);
        } else {
            kept.push_str(part);
        }
    }
    kept
}

/// What a system or a program leaves behind. Nothing chooses its changes from
/// that. A cache only repeats what its mod can read elsewhere.
fn is_passing(name: &str) -> bool {
    const ENDS: [&str; 4] = [".tmp", ".lock", ".log", ".cache"];
    name == ".DS_Store" || ENDS.iter().any(|end| name.ends_with(end))
}

fn names(folder: &ScopedDirectory) -> io::Result<BTreeSet<String>> {
    let listing = folder.entries(axial_fs::MAX_DIRECTORY_LIST_ENTRIES)?;
    listing
        .entries()
        .iter()
        .map(|entry| entry.utf8_name().map(str::to_owned).ok_or_else(refused))
        .filter(|name| !name.as_deref().is_ok_and(is_passing))
        .map(|name| name.map(|name| without_runs(&name)))
        .collect()
}

/// The state of a path, unless it is still the file with the `known` revision.
fn observe(
    game: &ScopedDirectory,
    path: &str,
    seen: Seen,
    known: Option<&str>,
) -> io::Result<Option<(State, Option<String>)>> {
    let state = |folder: ScopedDirectory| {
        Ok(Some((
            if seen == Seen::Names {
                State::Names(sha(names(&folder)?
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join("\n")
                    .as_bytes()))
            } else {
                State::Folder
            },
            None,
        )))
    };
    if path.is_empty() {
        return state(game.clone());
    }
    let absent = Ok(Some((State::Absent, None)));
    let (parent, name) = match path.rsplit_once('/') {
        Some((parent, name)) => {
            let parent = ScopedPath::new_exact(parent).map_err(|_| refused())?;
            match game.directory(&parent) {
                Ok(parent) => (parent, name),
                Err(error) if is_absent(&error) => return absent,
                Err(error) => return Err(error),
            }
        }
        None => (game.clone(), path),
    };
    let name = PortableName::new_exact(name).map_err(|_| refused())?;
    match parent.open_file(&name) {
        Ok(_) if seen == Seen::Presence => Ok(Some((State::Present, None))),
        Ok(file) => {
            let revision = file.revision()?.observation().witness().ok();
            let revision = revision.map(hex::encode);
            if known.is_some() && known == revision.as_deref() {
                return Ok(None);
            }
            let bytes = file.read_bounded(MAX_FILE)?;
            Ok(Some((State::File(content(path, &bytes)), revision)))
        }
        Err(error) if is_absent(&error) => absent,
        Err(error) => match parent.open_directory(&name) {
            Ok(folder) => state(folder),
            Err(_) => Err(error),
        },
    }
}

/// The bytes in a folder, or nothing when it has too many files to be settings.
fn size(source: &Path, folder: &ScopedDirectory) -> Option<u64> {
    let mut size = 0;
    let count = folder.walk(MAX_FILES, &mut |path, _, _| {
        size += fs::metadata(source.join(path))?.len();
        Ok(())
    });
    count.is_ok().then_some(size)
}

pub(super) struct Copy {
    folder: PathBuf,
    /// The revision that each copied file had.
    files: BTreeMap<String, Option<String>>,
    /// Files and contents of folders that stayed behind.
    left: BTreeSet<String>,
}

impl Copy {
    /// Fills a fresh folder with what a loader can read before it enters the game.
    pub(super) fn of(
        game: &ScopedDirectory,
        folder: PathBuf,
        opens_window: bool,
    ) -> io::Result<Self> {
        fs::create_dir(&folder)?;
        let mut copy = Self {
            folder,
            files: BTreeMap::new(),
            left: BTreeSet::new(),
        };
        let source = game.read_projection()?;
        let listing = game.entries(axial_fs::MAX_DIRECTORY_LIST_ENTRIES)?;
        for entry in listing.entries() {
            let Some(name) = entry.utf8_name() else {
                continue;
            };
            let Ok(leaf) = PortableName::new_exact(name) else {
                continue;
            };
            match entry.kind() {
                axial_fs::EntryKind::File if fs::metadata(source.join(name))?.len() <= MAX_FILE => {
                    copy.add(&source, name.to_owned(), game, &leaf)?;
                }
                axial_fs::EntryKind::Directory if !is_private(name) || name == "mods" => {
                    fs::create_dir(copy.folder.join(name))?;
                    if LEFT.contains(&name) {
                        copy.left.insert(name.to_owned());
                    } else {
                        let folder = game.open_directory(&leaf)?;
                        let size = size(&source.join(name), &folder);
                        if name == "mods" || size.is_some_and(|size| size <= MAX_FOLDER) {
                            copy.add_all(&source, name, &folder)?;
                            // The loader finds these during Play as well.
                            if name == "mods"
                                && let Some(folder) = translated::folder(game)?
                            {
                                copy.add_all(&source, translated::FOLDER, &folder)?;
                            }
                        } else {
                            let mut room = MAX_FOLDER;
                            copy.add_folder(&source, name, &folder, &mut room)?;
                        }
                    }
                }
                _ => {}
            }
        }
        if opens_window {
            copy.without_early_window()?;
        }
        Ok(copy)
    }

    /// A large folder can have settings beside its data, at any depth. What is small comes
    /// along first, as long as there is room.
    fn add_folder(
        &mut self,
        source: &Path,
        name: &str,
        folder: &ScopedDirectory,
        room: &mut u64,
    ) -> io::Result<()> {
        let mut parts = Vec::new();
        let listing = folder.entries(axial_fs::MAX_DIRECTORY_LIST_ENTRIES)?;
        for entry in listing.entries() {
            let Some(leaf) = entry.utf8_name().filter(|leaf| !leaf.starts_with('.')) else {
                continue;
            };
            let path = format!("{name}/{leaf}");
            let Ok(leaf) = PortableName::new_exact(leaf) else {
                continue;
            };
            let (inner, size) = match entry.kind() {
                axial_fs::EntryKind::File => (None, Some(fs::metadata(source.join(&path))?.len())),
                axial_fs::EntryKind::Directory => {
                    fs::create_dir(self.folder.join(&path))?;
                    let inner = folder.open_directory(&leaf)?;
                    let size = size(&source.join(&path), &inner);
                    (Some(inner), size)
                }
                _ => continue,
            };
            parts.push((size.unwrap_or(u64::MAX), path, leaf, inner));
        }
        parts.sort_by_key(|(size, ..)| *size);
        for (size, path, leaf, inner) in parts {
            match inner {
                Some(inner) if size <= *room => {
                    *room -= size;
                    self.add_all(source, &path, &inner)?;
                }
                Some(inner) if size < u64::MAX => self.add_folder(source, &path, &inner, room)?,
                None if size <= MAX_FILE.min(*room) => {
                    *room -= size;
                    self.add(source, path, folder, &leaf)?;
                }
                inner => {
                    if inner.is_none() {
                        // Its name is still there for a loader that lists the folder.
                        fs::File::create(self.folder.join(&path))?;
                    }
                    self.left.insert(path);
                }
            }
        }
        Ok(())
    }

    fn add_all(&mut self, source: &Path, name: &str, folder: &ScopedDirectory) -> io::Result<()> {
        folder.walk(MAX_FILES, &mut |path, folder, leaf| {
            self.add(source, format!("{name}/{path}"), folder, leaf)
        })
    }

    fn add(
        &mut self,
        source: &Path,
        path: String,
        folder: &ScopedDirectory,
        name: &PortableName,
    ) -> io::Result<()> {
        let revision = folder.open_file(name)?.revision()?.observation().witness();
        let target = self.folder.join(&path);
        fs::create_dir_all(target.parent().ok_or_else(refused)?)?;
        fs::copy(source.join(&path), target)?;
        self.files.insert(path, revision.ok().map(hex::encode));
        Ok(())
    }

    /// Forge opens a window before it reads any mod. Nobody asked for one here.
    fn without_early_window(&self) -> io::Result<()> {
        let path = self.folder.join(FML);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        const CONTROL: &str = "earlyWindowControl";
        let kept = text
            .lines()
            .filter(|line| !line.trim_start().starts_with(CONTROL));
        let text: Vec<_> = std::iter::once("earlyWindowControl = false")
            .chain(kept)
            .collect();
        fs::create_dir_all(path.parent().ok_or_else(refused)?)?;
        fs::write(path, text.join("\n") + "\n")
    }

    /// The states of every path in the report, in the game folder and in this copy.
    pub(super) fn settle(self, game: &ScopedDirectory, report: &Path) -> io::Result<Settings> {
        let copy = copied(game)?;
        let mut settings = Settings::default();
        for (path, seen) in self.looks(&fs::read_to_string(report)?)? {
            let Some((before, revision)) = observe(game, &path, seen, None)? else {
                return Err(refused());
            };
            let Some((after, _)) = observe(&copy, &path, seen, None)? else {
                return Err(refused());
            };
            let mut ends = path
                .match_indices('/')
                .map(|(end, _)| end)
                .chain([path.len()]);
            let unseen = ends.any(|end| self.left.contains(&path[..end]))
                && before != after
                && before != State::Absent;
            if unseen {
                tracing::debug!("A loader read what was left behind");
                return Err(refused());
            }
            if let State::File(_) = before
                && self.files.get(&path) != Some(&revision)
            {
                // The player changed it meanwhile. The next run starts from there.
                return Err(io::ErrorKind::Interrupted.into());
            }
            settings.0.insert(
                path,
                Look {
                    seen,
                    revision,
                    states: [before, after],
                },
            );
            if settings.0.len() > MAX_PATHS {
                return Err(refused());
            }
        }
        Ok(settings)
    }

    /// Paths inside the game folder.
    fn looks(&self, report: &str) -> io::Result<BTreeMap<String, Seen>> {
        let mut looks = BTreeMap::new();
        // Windows has two spellings of an absolute path. Axial uses one and Java the other.
        let folder = PathBuf::from(java_path(&self.folder)?);
        for entry in report.split('\0') {
            let Some((kind, path)) = entry.split_at_checked(1) else {
                continue;
            };
            let seen = match kind {
                "p" => Seen::Presence,
                "n" => Seen::Names,
                _ => Seen::Contents,
            };
            let path = java_path(Path::new(path)).unwrap_or_else(|_| path.to_owned());
            let mut inside = PathBuf::new();
            for part in folder.join(path).components() {
                match part {
                    Component::ParentDir => {
                        inside.pop();
                    }
                    Component::CurDir => {}
                    part => inside.push(part),
                }
            }
            let Ok(path) = inside.strip_prefix(&folder) else {
                continue;
            };
            let Some(names) = path
                .iter()
                .map(|name| name.to_str())
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            if names.first().is_some_and(|name| is_private(name))
                || names.last().is_some_and(|name| is_passing(name))
                || names
                    .iter()
                    .any(|name| PortableName::new_exact(name).is_err())
            {
                continue;
            }
            let known = looks.entry(names.join("/")).or_insert(seen);
            *known = seen.max(*known);
        }
        Ok(looks)
    }
}

/// The copy of this game folder.
pub(super) fn copied(game: &ScopedDirectory) -> io::Result<ScopedDirectory> {
    let folder = ScopedPath::new_exact(&format!("{}/game", ManagedLibraryOperation::WORKSPACE))
        .map_err(|_| refused())?;
    game.pin().files()?.directory(&folder)
}

/// The mods have their own evidence. A loader owns its caches and its log.
fn is_private(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "mods" | "logs")
}

impl Settings {
    pub(super) fn hold(&self, game: &ScopedDirectory) -> bool {
        let changed = self.0.iter().find(|(path, look)| {
            match observe(game, path, look.seen, look.revision.as_deref()) {
                Ok(Some((state, _))) => !look.states.contains(&state),
                Ok(None) => false,
                Err(_) => true,
            }
        });
        if let Some((path, _)) = changed {
            tracing::debug!(path, "A setting changed since its launch was linked");
        }
        changed.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::temporary, *};
    use crate::library::LibraryLifecycle;

    /// A game folder, its copy after a loader ran there, and what that loader looked at.
    /// Java names a file in `COPY` in its own spelling.
    fn linked_settings(
        window: bool,
        loader: impl FnOnce(&Path),
        looks: &[&str],
        test: impl FnOnce(&Path, &ScopedDirectory, io::Result<Settings>),
    ) {
        let temp = temporary();
        let folder = temp.path().join("game");
        for (path, text) in [
            ("config/read.toml", "read"),
            ("config/rewritten.toml", "old"),
            ("runs/84500_1797957906627.info", "crash"),
            ("config/keys.json", "{\"a\": 1, \"b\": [2, 3]}"),
            (
                "config/plain.properties",
                "#Mon Dec 21 16:59:35 CET 2026\nkey=a\\\n#b",
            ),
            ("config/media/film.toml", "data"),
            ("mods/one.jar", "mod"),
            ("options.txt", "options"),
            ("saves/world/level.dat", "world"),
            (".cache/remapped.jar", "cache"),
            ("mods/.connector/temp/two.jar", "translated"),
        ] {
            let path = folder.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let film = fs::File::create(folder.join("config/media/film")).unwrap();
        film.set_len(MAX_FOLDER).unwrap();
        let owner = LibraryLifecycle::open(temp.path()).unwrap();
        let root = owner.admit().unwrap().files().unwrap();
        let game = root
            .open_directory(&crate::files::PortableName::new_exact("game").unwrap())
            .unwrap();
        let target = crate::launch::linking::folder(temp.path());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let copy = Copy::of(&game, target.clone(), window).unwrap();
        assert!(target.join("saves").is_dir() && !target.join("saves/world").exists());
        assert!(!target.join(".cache").exists());
        assert_eq!(fs::read(target.join("mods/one.jar")).unwrap(), b"mod");
        let translated = target.join("mods/.connector/temp/two.jar");
        assert_eq!(fs::read(translated).unwrap(), b"translated");
        loader(&target);
        let report = temp.path().join("report");
        let looks = looks.join("\0") + "\0";
        fs::write(&report, looks.replace("COPY", &java_path(&target).unwrap())).unwrap();
        test(&folder, &game, copy.settle(&game, &report));
        drop((game, root));
    }

    #[test]
    fn a_linked_launch_needs_the_paths_that_its_loader_saw() {
        let loader = |copy: &Path| {
            fs::write(copy.join("config/rewritten.toml"), "new").unwrap();
            fs::write(copy.join("config/created.toml"), "default").unwrap();
        };
        let looks = [
            "p",
            "rCOPY/config/read.toml",
            "rconfig/rewritten.toml",
            "rconfig/created.toml",
            "r./config/../config/absent.toml",
            "rconfig/plain.properties",
            "rconfig/keys.json",
            "poptions.txt",
            "pconfig/created.toml",
            "nconfig/listed",
            "r.cache/remapped.jar",
            "nmods",
            "r/elsewhere/settings",
        ];
        linked_settings(false, loader, &looks, |folder, game, settings| {
            let settings = settings.unwrap();
            assert!(settings.hold(game));
            let set = |name: &str, text: &str| {
                fs::write(folder.join("config").join(name), text).unwrap();
            };
            // The first real launch leaves the same files behind as the copy did.
            set("created.toml", "default");
            set("rewritten.toml", "new");
            set(
                "plain.properties",
                "#Tue Dec 22 07:00:01 GMT+01:00 2026\nkey=a\\\n#b",
            );
            set("keys.json", "{\"b\":[2,3],\"a\":1}");
            set("unread.toml", "written by a mod in the running game");
            fs::write(folder.join("options.txt"), "another volume").unwrap();
            fs::remove_file(folder.join(".cache/remapped.jar")).unwrap();
            assert!(settings.hold(game));
            for (name, text, original) in [
                ("read.toml", "changed", Some("read")),
                ("created.toml", "changed", Some("default")),
                ("rewritten.toml", "changed", Some("new")),
                (
                    "keys.json",
                    "{\"b\":[3,2],\"a\":1}",
                    Some("{\"a\":1,\"b\":[2,3]}"),
                ),
                ("plain.properties", "key=a\\\n#c", Some("key=a\\\n#b")),
                ("absent.toml", "", None),
                ("listed/new.toml", "", None),
            ] {
                fs::create_dir_all(folder.join("config").join(name).parent().unwrap()).unwrap();
                set(name, text);
                assert!(!settings.hold(game), "{name}");
                match original {
                    Some(original) => set(name, original),
                    None => fs::remove_file(folder.join("config").join(name)).unwrap(),
                }
                let _ = fs::remove_dir(folder.join("config/listed"));
                assert!(settings.hold(game), "{name}");
            }
            fs::remove_file(folder.join("options.txt")).unwrap();
            assert!(!settings.hold(game));
        });
    }

    #[test]
    fn only_what_a_run_leaves_behind_can_change_in_a_listed_folder() {
        let looks = ["nruns", "rruns/loader.log"];
        linked_settings(
            false,
            |_| {},
            &looks,
            |folder, game, settings| {
                let settings = settings.unwrap();
                let run = |name: &str| folder.join("runs").join(name);
                fs::rename(run("84500_1797957906627.info"), run("901234_18.info")).unwrap();
                assert!(!settings.hold(game));
                fs::rename(run("901234_18.info"), run("901234_1897957906627.info")).unwrap();
                assert!(settings.hold(game));
                fs::write(run("renderer12.tmp"), "").unwrap();
                fs::write(run("loader.log"), "").unwrap();
                fs::write(run("scan.cache"), "").unwrap();
                assert!(settings.hold(game));
                fs::write(run("1_2.info"), "").unwrap();
                assert!(!settings.hold(game));
            },
        );
    }

    #[test]
    fn a_loader_cannot_depend_on_what_the_copy_left_out() {
        let known = [
            "psaves",
            "nconfig",
            "nconfig/media",
            "rconfig/read.toml",
            "rconfig/media/film.toml",
        ];
        linked_settings(
            false,
            |_| {},
            &known,
            |_, _, settings| {
                assert!(settings.is_ok());
            },
        );
        for left in ["rsaves/world/level.dat", "rconfig/media/film"] {
            linked_settings(
                false,
                |_| {},
                &[left],
                |_, _, settings| {
                    assert!(settings.is_err(), "{left}");
                },
            );
        }
    }

    #[test]
    fn only_the_early_window_of_a_copy_differs() {
        let written = "earlyWindowControl = true\nearlyWindowWidth = 854\n#threads\nmaxThreads = -1\nempty = {}\n";
        let loader = |copy: &Path| {
            let path = copy.join("config/fml.toml");
            let text = fs::read_to_string(&path).unwrap();
            assert_eq!(text, "earlyWindowControl = false\n");
            fs::write(path, text + "#threads\nmaxThreads = -1\n").unwrap();
        };
        linked_settings(
            true,
            loader,
            &["rconfig/fml.toml"],
            |folder, game, settings| {
                let settings = settings.unwrap();
                let path = folder.join("config/fml.toml");
                assert!(settings.hold(game));
                fs::write(&path, written).unwrap();
                assert!(settings.hold(game));
                fs::write(&path, written.replace("-1", "4")).unwrap();
                assert!(!settings.hold(game));
            },
        );
    }
}
