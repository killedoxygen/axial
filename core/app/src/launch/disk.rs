//! A start asks for thousands of small parts of its files, and a disk with moving parts gives
//! about a hundred of them a second. From there each file is read in one piece as Java starts.

use super::{compiler, linking::Linked, model::ValidatedLaunchCommand};
use crate::install::artifacts::InstalledVersionReceipt;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

/// The largest file of Java itself that a start reads. This is its name on Linux, where
/// reading it at once was measured. Others have no such file.
const JAVA_LIBRARY: &str = "lib/server/libjvm.so";

/// The disk that a start reads from. It is asked once.
#[derive(Clone)]
pub(super) struct Disk {
    file: PathBuf,
    is_far: Arc<OnceLock<bool>>,
}

impl Disk {
    pub(super) fn of(installed: &InstalledVersionReceipt) -> Self {
        Self {
            file: installed.client_jar().to_owned(),
            is_far: Arc::default(),
        }
    }

    pub(super) async fn is_far(&self) -> bool {
        let disk = self.clone();
        let asked = tokio::task::spawn_blocking(move || disk.ask());
        asked.await.unwrap_or(false)
    }

    fn ask(&self) -> bool {
        let is_far = || axial_fs::is_far(&self.file).unwrap_or(false);
        *self.is_far.get_or_init(is_far)
    }
}

/// Reads ahead from right before Java starts, until the result is dropped with the start.
/// Nobody waits for this, and what can't be read is left to the game. The launch record is
/// written before, because on such a disk everything else waits behind it. The prepared files
/// are asked for on every disk, the image first, which comes last in their list.
pub(super) fn read_ahead(
    command: &ValidatedLaunchCommand,
    linked: Option<&Linked>,
    args: &[String],
    game: &Path,
) -> Arc<()> {
    let disk = command.disk.clone();
    let java = compiler::java_home(command.program());
    let java = java.map(|home| Path::new(&home).join(JAVA_LIBRARY));
    let prepared = linked.map(Linked::files);
    let mut archives = named(args, &command.library_dir);
    if command.delivery.is_none() {
        // A loader finds some of them by itself.
        archives.extend(command.installed.libraries());
    }
    // On Windows nobody could replace a mod that is just being read.
    let mods = cfg!(target_os = "linux").then(|| game.join("mods"));
    let start = Arc::new(());
    let running = Arc::downgrade(&start);
    tokio::task::spawn_blocking(move || {
        // Reading ahead does nothing on macOS today.
        let is_far = !cfg!(target_os = "macos") && disk.ask();
        if is_far {
            let _ = java.and_then(|java| axial_fs::read_ahead(&java));
        }
        let mut prepared = prepared.iter().flat_map(|files| files.iter().rev());
        while let Some(file) = prepared.next().filter(|_| running.strong_count() > 0) {
            let _ = file.read_ahead();
        }
        if !is_far {
            return;
        }
        let mods = mods.and_then(|mods| fs::read_dir(mods).ok());
        let mods = mods.into_iter().flatten().flatten().map(|mods| mods.path());
        let mut archives = archives
            .into_iter()
            .chain(mods.filter(|path| is_archive(path)));
        while let Some(archive) = archives.next().filter(|_| running.strong_count() > 0) {
            let _ = axial_fs::read_ahead(&archive);
        }
    });
    start
}

/// The archives below `library` that a command names, in whatever option.
fn named(args: &[String], library: &Path) -> Vec<PathBuf> {
    let values = args
        .iter()
        .map(|arg| arg.split_once('=').map_or(arg.as_str(), |(_, value)| value));
    let paths = values.flat_map(|value| env::split_paths(value).collect::<Vec<_>>());
    paths
        .filter(|path| path.starts_with(library) && is_archive(path))
        .collect()
}

fn is_archive(path: &Path) -> bool {
    path.extension().is_some_and(|kind| kind == "jar")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_names_archives_in_every_option() {
        let library = env::temp_dir().join("library");
        let jar = |name: &str| library.join("libraries").join(name);
        let paths = |paths: &[PathBuf]| env::join_paths(paths).unwrap().into_string().unwrap();
        let args = [
            "-Xmx2G".to_owned(),
            format!("-Dnatives={}", library.join("natives").display()),
            format!("-DlegacyClassPath={}", paths(&[jar("a.jar"), jar("b.jar")])),
            "-cp".into(),
            paths(&[jar("c.jar"), env::temp_dir().join("other.jar")]),
            "Main".into(),
        ];
        let expected = [jar("a.jar"), jar("b.jar"), jar("c.jar")];
        assert_eq!(named(&args, &library), expected);
    }
}
