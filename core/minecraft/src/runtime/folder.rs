//! The folder with the Java runtimes that Axial installed, each in a folder of its own. A
//! runtime is there when its list is, because the list is written last.

use super::manifest::RuntimeList;
use super::model::{JavaRuntimeResult, RuntimeId, RuntimeOverride};
use super::probe::JavaAnswers;
use crate::files::GameFile;
use crate::launch::{JAVA_RUNTIMES, JavaVersion, java_component_for_major};
use axial_fs::Stamp;
use sha2::Digest as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const LIST: &str = ".axial-runtime-manifest.json";

/// The program that starts games.
pub(super) const JAVA: &str = if cfg!(target_os = "windows") {
    "bin/javaw.exe"
} else if cfg!(target_os = "macos") {
    "jre.bundle/Contents/Home/bin/java"
} else {
    "bin/java"
};

#[derive(Clone)]
pub struct ManagedRuntimeCache(Arc<Inner>);

struct Inner {
    root: PathBuf,
    _retained: Option<Arc<dyn Send + Sync>>,
    #[cfg(any(test, feature = "test-support"))]
    _test_root: Option<tempfile::TempDir>,
}

impl std::fmt::Debug for ManagedRuntimeCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedRuntimeCache")
            .finish_non_exhaustive()
    }
}

impl ManagedRuntimeCache {
    /// `retained` lives as long as anything that uses this folder.
    pub fn new(root: PathBuf, retained: Arc<dyn Send + Sync>) -> Self {
        Self(Arc::new(Inner {
            root,
            _retained: Some(retained),
            #[cfg(any(test, feature = "test-support"))]
            _test_root: None,
        }))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn isolated_for_test() -> io::Result<Self> {
        let root = tempfile::Builder::new()
            .prefix("axial-managed-runtime-")
            .tempdir_in(std::env::temp_dir().canonicalize()?)?;
        Ok(Self(Arc::new(Inner {
            root: root.path().to_path_buf(),
            _retained: None,
            _test_root: Some(root),
        })))
    }

    pub fn root(&self) -> &Path {
        &self.0.root
    }

    /// One of the runtimes that Axial knows, whether it is installed or not.
    pub fn component(&self, component: &str) -> Option<ManagedRuntimeComponent> {
        is_known_runtime_component(component).then(|| ManagedRuntimeComponent {
            root: self.0.root.join(component),
            component: component.to_owned(),
            cache: self.clone(),
        })
    }

    /// The runtime that these games ask for.
    pub fn component_for(&self, java: &JavaVersion) -> Option<ManagedRuntimeComponent> {
        self.component(&preferred_runtime_component(java))
    }

    pub fn list(&self) -> Vec<JavaRuntimeResult> {
        JAVA_RUNTIMES
            .iter()
            .filter_map(|&(component, major)| Some((self.component(component)?, major)))
            .filter(|(component, _)| component.is_installed())
            .map(|(installed, major)| JavaRuntimeResult {
                path: installed.java_executable_path().to_string_lossy().into(),
                component: installed.component,
                major,
                source: "managed".into(),
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct ManagedRuntimeComponent {
    cache: ManagedRuntimeCache,
    component: String,
    root: PathBuf,
}

impl ManagedRuntimeComponent {
    pub fn component(&self) -> &str {
        &self.component
    }

    pub fn root_path(&self) -> &Path {
        &self.root
    }

    pub fn java_executable_path(&self) -> PathBuf {
        self.root.join(JAVA)
    }

    /// The same Java for tools that write to a console.
    pub(crate) fn console_path(&self) -> PathBuf {
        let name = if cfg!(windows) { "java.exe" } else { "java" };
        self.java_executable_path().with_file_name(name)
    }

    pub fn is_installed(&self) -> bool {
        self.root.join(LIST).is_file() && self.java_executable_path().is_file()
    }

    fn list_bytes(&self) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(LIST)).ok()
    }

    /// What was installed, if the installation finished.
    pub(super) fn list(&self) -> Option<RuntimeList> {
        serde_json::from_slice(&self.list_bytes()?).ok()
    }

    /// Which build this is, if every file is there and right. They are read when they are
    /// installed, and again only when the disk says something new about one of the folders.
    pub fn verified(&self) -> Option<[u8; 32]> {
        let known = self.known();
        if let Some(known) = &known
            && known.stamps.iter().all(|(path, stamp)| {
                Stamp::of(&self.root.join(path)).is_ok_and(|now| now == *stamp)
            })
        {
            return Some(known.build);
        }
        let bytes = self.list_bytes()?;
        let list = serde_json::from_slice::<RuntimeList>(&bytes).ok()?;
        // Before the check, so that no later change can hide behind it.
        let stamps = self.stamps().ok()?;
        let is_right = |file: GameFile| file.check(&self.root, true).is_ok();
        let is_whole = list.files().into_iter().all(is_right)
            && list.links().all(|(path, target)| {
                std::fs::read_link(self.root.join(path)).is_ok_and(|to| to == Path::new(target))
            });
        if !is_whole || !self.is_installed() {
            return None;
        }
        let build = sha2::Sha256::digest(&bytes).into();
        let answers = known
            .filter(|known| known.build == build)
            .and_then(|known| known.answers);
        self.store(&Known {
            build,
            stamps,
            answers,
        });
        Some(build)
    }

    /// Ends an installation whose files are all right.
    pub(super) fn finish(&self, list: &RuntimeList) -> io::Result<()> {
        axial_fs::flush(&self.root)?;
        let bytes = list.bytes();
        axial_fs::write(&self.root.join(LIST), &bytes)?;
        let build = sha2::Sha256::digest(&bytes).into();
        self.store(&Known {
            build,
            stamps: self.stamps()?,
            answers: None,
        });
        Ok(())
    }

    /// From here on until `finish` this runtime is not installed.
    pub(super) fn begin(&self) -> io::Result<()> {
        self.doubt()?;
        gone(std::fs::remove_file(self.root.join(LIST)))
    }

    /// Has the next check read every file, after a game with this Java did not come up.
    pub fn doubt(&self) -> io::Result<()> {
        gone(std::fs::remove_file(self.known_file()))
    }

    fn known_file(&self) -> PathBuf {
        let name = format!(".{}.stamps.json", self.component);
        self.cache.0.root.join(name)
    }

    fn known(&self) -> Option<Known> {
        let json = std::fs::read(self.known_file()).ok()?;
        serde_json::from_slice(&json).ok()
    }

    /// What this build of Java answered when it was asked first.
    pub fn answers(&self, build: &[u8; 32]) -> Option<JavaAnswers> {
        self.known().filter(|known| known.build == *build)?.answers
    }

    pub fn remember(&self, build: &[u8; 32], answers: JavaAnswers) {
        if let Some(mut known) = self.known().filter(|known| known.build == *build) {
            known.answers = Some(answers);
            self.store(&known);
        }
    }

    /// Without it, the next check reads the files again and asks Java again.
    fn store(&self, known: &Known) {
        let written = serde_json::to_vec(known)
            .map_err(io::Error::from)
            .and_then(|json| axial_fs::write(&self.known_file(), &json));
        if let Err(error) = written {
            tracing::debug!(kind = ?error.kind(), "What is known about Java could not be stored");
        }
    }

    /// Of the folders, and of the files beside the program and the list of files. On a disk
    /// that does not date its folders, of all files.
    fn stamps(&self) -> io::Result<Vec<(PathBuf, Stamp)>> {
        let dates_folders = axial_fs::dates_folders(&self.root);
        let programs = Path::new(JAVA).parent();
        let mut stamps = Vec::new();
        let mut folders = vec![PathBuf::new()];
        while let Some(folder) = folders.pop() {
            let path = self.root.join(&folder);
            stamps.push((folder.clone(), Stamp::of_folder(&path)?));
            let is_trusted = dates_folders
                && !folder.as_os_str().is_empty()
                && programs.is_none_or(|programs| folder != programs);
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                let name = folder.join(entry.file_name());
                if kind.is_dir() {
                    folders.push(name);
                } else if kind.is_file() && !is_trusted {
                    stamps.push((name, Stamp::of_file(&entry.path())?));
                }
            }
        }
        Ok(stamps)
    }

    pub fn launch_receipt(&self) -> io::Result<ManagedRuntimeLaunchReceipt> {
        Ok(ManagedRuntimeLaunchReceipt {
            program: Stamp::of_file(&self.java_executable_path())?,
            component: self.clone(),
        })
    }

    /// Installs a runtime whose only file is `java` with these bytes.
    #[cfg(any(test, feature = "test-support"))]
    pub fn write_for_test(&self, java: &[u8]) -> io::Result<PathBuf> {
        let mut files = vec![(JAVA, java)];
        if cfg!(windows) {
            files.push(("lib/jvm.cfg", b"jvm"));
        }
        let mut list = RuntimeList::default();
        for (path, bytes) in files {
            let target = self.root.join(path);
            std::fs::create_dir_all(target.parent().unwrap_or(&self.root))?;
            std::fs::write(&target, bytes)?;
            crate::files::allow_running(&target)?;
            list.add_file(path, bytes, true, "https://example.invalid/java");
        }
        std::fs::write(self.root.join(LIST), list.bytes())?;
        self.doubt()?;
        Ok(self.java_executable_path())
    }
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// What the disk said about a runtime before all of its files turned out right, and what that
/// Java says about itself.
#[derive(serde::Serialize, serde::Deserialize)]
struct Known {
    build: [u8; 32],
    stamps: Vec<(PathBuf, Stamp)>,
    answers: Option<JavaAnswers>,
}

/// The runtime that a game starts with, as it was when it was checked.
#[derive(Clone, Debug)]
pub struct ManagedRuntimeLaunchReceipt {
    component: ManagedRuntimeComponent,
    program: Stamp,
}

impl ManagedRuntimeLaunchReceipt {
    pub fn component(&self) -> &ManagedRuntimeComponent {
        &self.component
    }

    pub fn validate_program(&self, program: &Path) -> io::Result<()> {
        let is_same = program == self.component.java_executable_path()
            && Stamp::of_file(program)? == self.program;
        is_same
            .then_some(())
            .ok_or_else(|| io::Error::other("the Java of this game was replaced"))
    }
}

pub fn parse_runtime_override(value: &str) -> RuntimeOverride {
    let value = value.trim();
    if value.is_empty() {
        RuntimeOverride::None
    } else if is_known_runtime_component(value) {
        RuntimeOverride::Component(RuntimeId(value.to_owned()))
    } else {
        RuntimeOverride::ExecutablePath(PathBuf::from(value))
    }
}

pub fn preferred_runtime_component(java: &JavaVersion) -> String {
    match java.component.trim() {
        "" => java_component_for_major(java.major_version).unwrap_or("java-runtime-delta"),
        component => component,
    }
    .to_owned()
}

pub fn is_known_runtime_component(value: &str) -> bool {
    JAVA_RUNTIMES.iter().any(|&(id, _)| id == value)
}
