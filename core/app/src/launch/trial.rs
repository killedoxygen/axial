//! Starts a private copy of a game with some of its mods, to see whether it
//! starts. The copy has no account, no sound and no way back to the instance.

use super::{
    QuickPlay,
    coordinator::{LaunchCoordinator, launch_options},
    linking,
    model::{LaunchAuthContext, LaunchPlanRequest, ValidatedLaunchCommand},
    resources,
    tool::{Stop, blocking},
};
use crate::{
    files::{ScopedDirectory, ScopedPath},
    install::vanilla::NativeUse,
    instances::model::InstanceId,
    tasks::CancellationToken,
};
use axial_minecraft::{
    VersionBundleReadGuard,
    managed_path::ManagedLibraryOperation,
    process::{self, OwnedProcess, ProcessOutput, SpawnError},
};
use regex::Regex;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// What the copy holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct Contents {
    /// Files in the mods folder, with their paths from there.
    pub(crate) mods: BTreeSet<String>,
    /// More mods, with their file names.
    pub(crate) extra: Vec<(String, Arc<Vec<u8>>)>,
    /// Files and folders of the instance that the copy does without.
    pub(crate) without: BTreeSet<String>,
    /// The world to open. Without one the title screen is the goal.
    pub(crate) world: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// It reached the title screen, or stayed in the world.
    Good,
    Failed,
    /// It printed nothing for so long that it hangs or waits for an answer.
    Silent,
}

#[derive(Debug)]
pub(crate) struct Ended {
    pub(crate) end: End,
    pub(crate) log: String,
    pub(crate) report: String,
    pub(crate) took: Duration,
}

/// Why a start gave no answer.
#[derive(Debug)]
pub(crate) enum NoStart {
    /// It gave way to a real game, an install or the player.
    Stopped,
    Impossible,
}

impl From<io::Error> for NoStart {
    fn from(error: io::Error) -> Self {
        tracing::info!(kind = ?error.kind(), "A test start was not possible");
        Self::Impossible
    }
}

/// The game draws its title screen soon after its last picture is ready.
const SETTLES: Duration = Duration::from_millis(3000);
/// A crash in a world comes back this soon, or needs more than opening it.
const IN_WORLD: Duration = Duration::from_secs(25);
/// The report follows the message that announces it.
const REPORTS: Duration = Duration::from_millis(1500);
const SILENCE: Duration = Duration::from_secs(60);
const LIMIT: Duration = Duration::from_secs(600);
const MAX_FILE: u64 = 64 << 20;
const MAX_FOLDER: u64 = 256 << 20;
const MAX_FILES: usize = 8192;
const MAX_WORLD: u64 = 4 << 30;
const MAX_TEXT: u64 = 8 << 20;

/// Folders that a test start neither reads nor may show.
const LEFT: [&str; 5] = ["mods", "saves", "logs", "crash-reports", "screenshots"];
/// Java writes this file when it crashes itself. An old one is no answer.
const NATIVE_REPORT: &str = "hs_err";

static READY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Created: (?:.*atlas|\d+x\d+.*-atlas)").unwrap());
static FATAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "Crash report saved to|Missing or unsupported mandatory dependencies|\
         Some of your mods are incompatible|has failed to load correctly|\
         Failed to start Minecraft|Failed to complete lifecycle event|LoadingFailedException|\
         ModLoadingException|A fatal error has been detected|Incompatible mods? (?:set )?found|\
         Error loading mods|MissingModsException|DuplicateModsFoundException|\
         This is not a supported|Mod loading has failed|Loading errors encountered|\
         FormattedException|requires mod(?: version)?s \\[[^\\]]*\\] to be available",
    )
    .unwrap()
});

/// The options of the copy. The player's own file stays as it is.
const OPTIONS: [(&str, &str); 7] = [
    ("pauseOnLostFocus", "false"),
    ("soundCategory_master", "0.0"),
    ("tutorialStep", "none"),
    ("skipMultiplayerWarning", "true"),
    ("joinedFirstServer", "true"),
    ("onboardAccessibility", "false"),
    ("fullscreen", "false"),
];

fn fill(source: &Path, target: &Path, contents: &Contents) -> io::Result<()> {
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let kind = entry.file_type()?;
        if name.starts_with('.')
            || name.starts_with(NATIVE_REPORT)
            || LEFT.contains(&name)
            || contents.without.contains(name)
        {
            continue;
        }
        if kind.is_file() && entry.metadata()?.len() <= MAX_FILE {
            fs::copy(entry.path(), target.join(name))?;
        } else if kind.is_dir() {
            copy_folder(&entry.path(), target, name, contents, MAX_FOLDER)?;
        }
    }
    let mods = target.join("mods");
    fs::create_dir(&mods)?;
    for name in &contents.mods {
        if let Some((folder, _)) = name.rsplit_once('/') {
            fs::create_dir_all(mods.join(folder))?;
        }
        fs::copy(source.join("mods").join(name), mods.join(name))?;
    }
    for (name, bytes) in &contents.extra {
        fs::write(mods.join(name), bytes.as_slice())?;
    }
    if let Some(world) = &contents.world {
        fs::create_dir(target.join("saves"))?;
        let path = format!("saves/{world}");
        copy_folder(&source.join(&path), target, &path, contents, MAX_WORLD)?;
    }
    let path = target.join("options.txt");
    let own = fs::read_to_string(&path).unwrap_or_default();
    let is_ours = |line: &&str| {
        let key = line.split(':').next().unwrap_or_default();
        !line.is_empty() && OPTIONS.iter().all(|(name, _)| *name != key)
    };
    let mut options: Vec<_> = own.lines().filter(is_ours).map(str::to_owned).collect();
    options.extend(OPTIONS.map(|(name, value)| format!("{name}:{value}")));
    fs::write(path, options.join("\n") + "\n")
}

/// Copies one folder with everything in it. A folder over the limit holds data
/// that no start needs, so only its place stays.
fn copy_folder(
    source: &Path,
    target: &Path,
    name: &str,
    contents: &Contents,
    max: u64,
) -> io::Result<()> {
    let mut files = Vec::new();
    let mut open = vec![name.to_owned()];
    let mut folders = Vec::new();
    let mut size = 0;
    while let Some(folder) = open.pop() {
        let inside = folder.strip_prefix(name).unwrap_or_default();
        for entry in fs::read_dir(source.join(inside.trim_start_matches('/')))? {
            let entry = entry?;
            let Some(leaf) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = format!("{folder}/{leaf}");
            if contents.without.contains(&path) || leaf == "session.lock" {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                open.push(path);
            } else if kind.is_file() {
                size += entry.metadata()?.len();
                files.push((entry.path(), path));
            }
        }
        folders.push(folder);
        if size > max || files.len() > MAX_FILES {
            return fs::create_dir_all(target.join(name));
        }
    }
    for folder in folders {
        fs::create_dir_all(target.join(folder))?;
    }
    for (from, to) in files {
        fs::copy(from, target.join(to))?;
    }
    Ok(())
}

/// The newest file that `is` accepts, unless it was there before.
fn newest(folder: &Path, since: Option<std::time::SystemTime>, is: fn(&str) -> bool) -> String {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let newest = files
        .filter(|file| file.file_name().to_str().is_some_and(is))
        .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file.path())))
        .filter(|(time, _)| since.is_none_or(|since| *time >= since))
        .max();
    newest.map_or(String::new(), |(_, path)| text(&path))
}

fn text(path: &Path) -> String {
    use io::Read as _;
    let mut bytes = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        let _ = file.take(MAX_TEXT).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The log and the crash report that a start left in its game folder.
pub(crate) fn left_in(
    game: &ScopedDirectory,
    since: std::time::SystemTime,
) -> io::Result<(String, String)> {
    Ok(left(&game.read_projection()?, Some(since)))
}

fn left(game: &Path, since: Option<std::time::SystemTime>) -> (String, String) {
    let report = newest(&game.join("crash-reports"), since, |name| {
        name.ends_with(".txt")
    });
    let native = |name: &str| name.starts_with(NATIVE_REPORT) && name.ends_with(".log");
    let report = if report.is_empty() {
        newest(game, since, native)
    } else {
        report
    };
    let log = newest(&game.join("logs"), since, |name| name == "latest.log");
    (log, report)
}

/// Whether the title screen came, and whether something failed.
pub(crate) fn shown(log: &str) -> (bool, bool) {
    (READY.is_match(log), FATAL.is_match(log))
}

fn has_report(game: &Path) -> bool {
    let has = |folder: &Path, start: &str| {
        fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .any(|file| file.file_name().to_string_lossy().starts_with(start))
    };
    has(&game.join("crash-reports"), "crash-") || has(game, NATIVE_REPORT)
}

impl LaunchCoordinator {
    /// Test starts go before launches that are only prepared ahead of Play.
    pub(crate) fn set_testing(&self, is_testing: bool) {
        self.ahead.testing.store(is_testing, Ordering::Relaxed);
        self.ahead.changed.notify_one();
    }

    /// Whether a game runs or something installs. A test start gives way to both.
    pub(crate) fn is_needed_elsewhere(&self) -> bool {
        axial_resource::process_physical_work().activity().count != 0 || !self.installs.is_idle()
    }

    /// Starts the game once with these contents and follows it to an answer.
    pub(crate) async fn try_start(
        &self,
        id: &InstanceId,
        contents: Contents,
        cancel: &CancellationToken,
        stop: Stop,
    ) -> Result<Ended, NoStart> {
        let _turn = tokio::select! {
            turn = self.ahead.turn.lock() => turn,
            () = cancel.cancelled() => return Err(NoStart::Stopped),
        };
        if stop() {
            return Err(NoStart::Stopped);
        }
        let planned = Box::pin(self.plan_trial(id, contents, cancel)).await;
        let planned = planned.ok_or(NoStart::Impossible)?;
        let result = if stop() {
            Err(NoStart::Stopped)
        } else {
            planned.run(&stop).await
        };
        let Planned {
            workspace, command, ..
        } = planned;
        super::prepare::settle_natives(command.prepared_natives.clone()).await;
        blocking(move || workspace.clear()).await?;
        result
    }

    /// The launch as Play would do it, but plain: nothing that was made ahead,
    /// and the Java of the release.
    async fn plan_trial(
        &self,
        id: &InstanceId,
        contents: Contents,
        cancel: &CancellationToken,
    ) -> Option<Planned> {
        let admitted = self.instances.admit_read(id).ok()?;
        let instance = &admitted.record().instance;
        let game = admitted.game_directory();
        let pin = game.pin();
        let library_lease = self
            .instances
            .exclusions()
            .try_acquire_read_artifacts(
                std::iter::empty::<String>(),
                [crate::install::queue::library_artifact(
                    &pin.library_id().to_string(),
                )],
            )
            .ok()?;
        let global = self.settings.current().ok()?;
        let settings = instance.settings.effective(&global).ok()?;
        let host = resources::capture_host();
        let heap = resources::decide_heap(settings.heap, host.capacity_mb, 0);
        let (maximum, minimum, _) = settings.heap_bounds(heap.max_mb);
        let mut options = launch_options(&settings, maximum, minimum).ok()?;
        let operation = pin.managed_library().ok()?;
        let library = pin.read_projection().ok()?;
        let installed = self
            .installs
            .ready_version(pin, &instance.version_id)
            .await
            .ok()?;
        // Releases before 1.6 write their own files into the game folder first.
        let (installed, old) = installed.prepare_game_libraries(None).await.ok()?;
        if old.is_some() {
            return None;
        }
        let version_guard = VersionBundleReadGuard::acquire(&operation).ok()?;
        let required = installed.version().java_for(&instance.minecraft_version);
        let runtime = Box::pin(
            self.runtime_discovery(&settings, &required)
                .prepare_for_launch(&required, &settings.java_path, cancel),
        )
        .await
        .ok()?;
        options.launcher_args = super::jvm::proven_launcher_args(
            options.performance_mode,
            &options.jvm_preset,
            &runtime.probe,
            runtime.managed.is_some(),
            cancel.cancelled(),
        )
        .await
        .ok()?;

        let op = operation.clone();
        let source = game.read_projection().ok()?;
        let folder = linking::folder(&library);
        let (target, wanted) = (folder.clone(), contents.clone());
        let workspace = blocking(move || {
            let workspace = op.workspace()?;
            fill(&source, &target, &wanted)?;
            Ok(workspace)
        })
        .await
        .inspect_err(|error| tracing::info!(kind = ?error.kind(), "No copy for a test start"))
        .ok()?;
        let copy =
            ScopedPath::new_exact(&format!("{}/game", ManagedLibraryOperation::WORKSPACE)).ok()?;
        let copy = pin.files().ok()?.directory(&copy).ok()?;
        let quick_play = match &contents.world {
            Some(name) => {
                let world = QuickPlay::World { name: name.clone() };
                Some(world.prepare(&copy).ok()?)
            }
            None => None,
        };
        drop(copy);
        let environment = super::plan::environment(options.resolution.is_some());
        let natives = installed
            .prepare_natives(
                &operation,
                &library,
                &environment,
                Some(self.installs.natives()),
                NativeUse::Launch,
            )
            .await
            .ok()?
            .map(Arc::new);
        let java = required.major_version;
        let command = super::plan::build_admitted(
            LaunchPlanRequest {
                quick_play,
                library_operation: operation,
                game_dir: folder.clone(),
                library_dir: library,
                target_version_id: instance.minecraft_version.clone(),
                auth: LaunchAuthContext::offline("Player"),
                runtime: runtime.probe,
                managed_launch: runtime.managed,
                newer: None,
                installed,
                version_guard,
                prepared_natives: natives.clone(),
                game_assets: None,
                settings: options,
            },
            &axial_resource::process_physical_work(),
            cancel,
        )
        .await;
        let Ok(command) = command else {
            super::prepare::settle_natives(natives).await;
            return None;
        };
        Some(Planned {
            command,
            folder,
            workspace,
            java,
            is_world: contents.world.is_some(),
            _library: library_lease,
        })
    }
}

struct Planned {
    command: ValidatedLaunchCommand,
    folder: PathBuf,
    workspace: axial_minecraft::managed_path::ManagedWorkspace,
    java: i32,
    is_world: bool,
    _library: crate::tasks::ExclusionLease,
}

/// What the output of a running game has shown so far.
struct Watch {
    began: Instant,
    last: Instant,
    ready: Option<Instant>,
    fatal: Option<Instant>,
}

impl Watch {
    fn see(&mut self, line: &str, is_world: bool) {
        self.last = Instant::now();
        let is_ready = if is_world {
            self.ready.is_none() && line.contains(" joined the game")
        } else {
            READY.is_match(line)
        };
        if is_ready {
            self.ready = Some(self.last);
        }
        if self.fatal.is_none() && FATAL.is_match(line) {
            self.fatal = Some(self.last);
        }
    }

    fn end(&self, is_world: bool) -> Option<End> {
        let settles = if is_world { IN_WORLD } else { SETTLES };
        if self.fatal.is_some_and(|at| at.elapsed() > REPORTS) {
            Some(End::Failed)
        } else if self.fatal.is_none() && self.ready.is_some_and(|at| at.elapsed() > settles) {
            Some(End::Good)
        } else if self.began.elapsed() > LIMIT
            || self.last.elapsed() > SILENCE && self.ready.is_none()
        {
            Some(End::Silent)
        } else {
            None
        }
    }
}

impl Planned {
    async fn run(&self, stop: &Stop) -> Result<Ended, NoStart> {
        let mut command = process::java(self.command.program());
        // Nobody asked for anything from the network.
        for kind in ["http.proxy", "https.proxy", "socksProxy"] {
            command.args([format!("-D{kind}Host=127.0.0.1"), format!("-D{kind}Port=9")]);
        }
        if self.java > 8 {
            // Fabric would show its own error window.
            command.arg("-Djava.awt.headless=true");
        }
        command.args(self.command.args()).current_dir(&self.folder);
        if cfg!(target_os = "macos") {
            // After a crash the system asks whether to open the windows again, and waits.
            command.args(["-ApplePersistenceIgnoreState", "YES"]);
        }
        let (mut process, output) = match OwnedProcess::spawn(command) {
            Ok(started) => started,
            Err(SpawnError::BeforeSpawn(error)) => return Err(error.into()),
            Err(SpawnError::Unsettled(mut process, _, error)) => {
                process.settle().await;
                return Err(error.into());
            }
        };
        let began = Instant::now();
        let mut printed = String::new();
        let end = self.follow(&mut process, output, stop, &mut printed).await;
        process.settle().await;
        let took = began.elapsed();
        let folder = self.folder.clone();
        let (log, report) = blocking(move || Ok(left(&folder, None))).await?;
        let ended = Ended {
            end: end?,
            log: if log.is_empty() { printed } else { log },
            report,
            took,
        };
        tracing::info!(end = ?ended.end, took_ms = took.as_millis() as u64, "A test start ended");
        Ok(ended)
    }

    async fn follow(
        &self,
        process: &mut OwnedProcess,
        output: ProcessOutput,
        stop: &Stop,
        printed: &mut String,
    ) -> Result<End, NoStart> {
        let now = Instant::now();
        let mut watch = Watch {
            began: now,
            last: now,
            ready: None,
            fatal: None,
        };
        let (sender, mut lines) = tokio::sync::mpsc::channel::<String>(256);
        let out = tokio::spawn(forward(output.stdout, sender.clone()));
        let err = tokio::spawn(forward(output.stderr, sender));
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        let mut has_exited = false;
        let end = loop {
            tokio::select! {
                line = lines.recv() => match line {
                    Some(line) => {
                        watch.see(&line, self.is_world);
                        if (printed.len() as u64) < MAX_TEXT {
                            printed.push_str(&line);
                            printed.push('\n');
                        }
                    }
                    // Everything that it printed has been read.
                    None => break Ok(End::Failed),
                },
                exit = process.wait(), if !has_exited => {
                    has_exited = true;
                    if exit.is_err() {
                        break Err(NoStart::Impossible);
                    }
                    // A child of the game can keep the output open.
                    watch.fatal.get_or_insert_with(Instant::now);
                }
                _ = tick.tick() => {
                    if stop() {
                        break Err(NoStart::Stopped);
                    }
                    if watch.fatal.is_none() && has_report(&self.folder) {
                        watch.fatal = Some(Instant::now());
                    }
                    if let Some(end) = watch.end(self.is_world) {
                        break Ok(end);
                    }
                }
            }
        };
        out.abort();
        err.abort();
        end
    }
}

async fn forward(
    pipe: impl AsyncRead + Unpin,
    lines: tokio::sync::mpsc::Sender<String>,
) -> io::Result<()> {
    let mut pipe = BufReader::new(pipe);
    let mut line = Vec::new();
    while pipe.read_until(b'\n', &mut line).await? > 0 {
        let text = String::from_utf8_lossy(&line).trim_end().to_owned();
        line.clear();
        if lines.send(text).await.is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_holds_the_chosen_mods_and_leaves_the_instance_alone() {
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("instance");
        for (path, text) in [
            ("options.txt", "fov:0.5\nsoundCategory_master:1.0\n"),
            ("config/a.json", "a"),
            ("config/b/b.json", "b"),
            ("mods/a.jar", "a"),
            ("mods/b.jar", "b"),
            ("mods/c.jar.disabled", "c"),
            ("saves/Meadow/level.dat", "world"),
            ("saves/Other/level.dat", "world"),
            ("logs/latest.log", "old"),
            ("crash-reports/crash-1.txt", "old"),
            ("hs_err_pid1.log", "old"),
        ] {
            let path = game.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let copy = folder.path().join("copy");
        let contents = Contents {
            mods: ["b.jar".to_owned()].into(),
            without: ["config/a.json".to_owned()].into(),
            world: Some("Meadow".into()),
            ..Contents::default()
        };
        fill(&game, &copy, &contents).unwrap();
        for (path, is_there) in [
            ("mods/b.jar", true),
            ("mods/a.jar", false),
            ("config/b/b.json", true),
            ("config/a.json", false),
            ("saves/Meadow/level.dat", true),
            ("saves/Other", false),
            ("logs", false),
            ("crash-reports", false),
            ("hs_err_pid1.log", false),
        ] {
            assert_eq!(copy.join(path).exists(), is_there, "{path}");
        }
        let options = fs::read_to_string(copy.join("options.txt")).unwrap();
        assert!(options.starts_with("fov:0.5\n"));
        assert!(options.contains("soundCategory_master:0.0\n"));
        assert_eq!(
            fs::read_to_string(game.join("options.txt")).unwrap(),
            "fov:0.5\nsoundCategory_master:1.0\n"
        );
    }

    #[test]
    fn a_failure_after_the_title_screen_still_counts() {
        let past = |millis| Instant::now().checked_sub(Duration::from_millis(millis));
        let mut watch = Watch {
            began: past(9000).unwrap(),
            last: past(5000).unwrap(),
            ready: past(5000),
            fatal: None,
        };
        assert_eq!(watch.end(false), Some(End::Good));
        watch.see("---- Failed to start Minecraft: java.lang.Error", false);
        assert_eq!(watch.end(false), None);
        watch.fatal = past(2000);
        assert_eq!(watch.end(false), Some(End::Failed));
    }
}
