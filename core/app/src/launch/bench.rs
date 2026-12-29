//! Starts private copies of a game with some of its mods, to see how far each of
//! them comes. A copy has no account, no sound, no window and no way back to the instance.

use super::{
    ahead::{Copy, Help},
    compiler::java_path,
    coordinator::LaunchCoordinator,
    delivery::planned,
    linking::{self, LOADER_CACHES, Lent},
    model::ValidatedLaunchCommand,
    resources,
    tool::blocking,
};
use crate::{files::ScopedDirectory, instances::model::InstanceId, tasks::CancellationToken};
use axial_minecraft::{
    managed_path::{ManagedLibraryOperation, ManagedWorkspace},
    process::{self, OwnedProcess, ProcessOutput, SpawnError},
};
use regex::Regex;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

/// How far a game came. Each stage has every earlier one behind it.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Stage {
    #[default]
    Begun,
    /// The game itself runs, and most loaders have made their mods.
    Created,
    /// It loads its textures and sounds.
    Loading,
    Loaded,
    /// The title screen is there and stays.
    Title,
    /// The player is in the world and stays there.
    World,
}

static PICTURE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Created: (?:.*atlas|\d+x\d+.*-atlas)").unwrap());
static FATAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "Crash report saved to|Missing or unsupported mandatory dependencies|\
         Some of your mods are incompatible|has failed to load correctly|\
         Failed to start Minecraft|Failed to complete lifecycle event|LoadingFailedException|\
         ModLoadingException|A fatal error has been detected|Incompatible mods? (?:set )?found|\
         Error loading mods|MissingModsException|DuplicateModsFoundException|\
         This is not a supported|Mod loading has failed|Loading errors encountered|\
         FormattedException|requires mod(?: version)?s \\[[^\\]]*\\] to be available|\
         Exception in thread \"(?:main|Render thread|Client thread|Minecraft main thread)\"",
    )
    .unwrap()
});

impl Stage {
    fn shown(line: &str) -> Self {
        if line.contains("Sound engine started") || PICTURE.is_match(line) {
            Self::Loaded
        } else if line.contains("Reloading ResourceManager") {
            Self::Loading
        } else if line.contains("Setting user: ") {
            Self::Created
        } else {
            Self::Begun
        }
    }

    /// How far the game came that wrote this. The title screen leaves no line of its own.
    pub(crate) fn of(log: &str) -> Self {
        log.lines().map(Self::shown).max().unwrap_or_default()
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::Begun => Self::Created,
            Self::Created => Self::Loading,
            Self::Loading => Self::Loaded,
            Self::Loaded | Self::Title => Self::Title,
            Self::World => Self::World,
        }
    }
}

/// Whether the log holds something that a loader or the game gives up at.
pub(crate) fn is_fatal(log: &str) -> bool {
    FATAL.is_match(log) || lacks_window(log)
}

/// Whether Forge or NeoForge says that it got no window in time.
pub(super) fn lacks_window(log: &str) -> bool {
    log.contains("Failed to initialize graphics window ")
        || log.contains("Failed to initialize the mod loading system and display")
}

/// Whether the game has loaded with this line, as far as its log tells.
pub(super) fn has_loaded(line: &str) -> bool {
    // Before 1.7 the sound is the last sign on the way to the title.
    Stage::shown(line) == Stage::Loaded || line.trim() == "OpenAL initialized."
}

/// Whether this crash report comes from a game that had not finished loading. Its log can
/// already have said so, because textures and sounds come before the rest.
pub(super) fn is_from_loading(report: &str) -> bool {
    report.contains("Description: Initializing game")
        || report.contains("Reload reason: initial") && report.contains("Finished: No")
}

/// Whether Forge or NeoForge wrote this report. The loader then stays open with a page about
/// the mods that failed, and closing that page is an ordinary end of the game.
pub(super) fn is_loader_page(report: &str) -> bool {
    report.contains("Mod Loading has failed") || report.contains("Mod loading has failed")
}

/// What one start gets.
#[derive(Clone, Debug, Default)]
pub(crate) struct Contents {
    /// Files in the mods folder, with their paths from there.
    pub(crate) mods: BTreeSet<String>,
    /// More mods, with their file names.
    pub(crate) extra: Vec<(String, Arc<Vec<u8>>)>,
    /// Files and folders of the instance that the start does without.
    pub(crate) without: BTreeSet<String>,
    /// The classes of every mod that differs from the linked ones, one in a line. Without
    /// this the game starts as if Axial had prepared nothing.
    pub(crate) others: Option<Vec<Arc<str>>>,
}

/// A start that failed.
#[derive(Debug)]
pub(crate) struct Failed {
    pub(crate) log: String,
    pub(crate) report: String,
    /// Who ended the game, or where it stands still.
    pub(crate) last: String,
    pub(crate) is_silent: bool,
}

/// Why a start gave no answer.
#[derive(Debug)]
pub(crate) enum NoStart {
    /// Nobody needs its answer any more.
    Stopped,
    Impossible,
}

impl From<io::Error> for NoStart {
    fn from(error: io::Error) -> Self {
        tracing::info!(kind = ?error.kind(), "A test start was not possible");
        Self::Impossible
    }
}

/// The game draws its title screen soon after its last picture is ready, a slow computer later.
const SETTLES: Duration = Duration::from_millis(2500);
/// Where the companion sees that it draws, this much of it is enough.
const DRAWS: (u32, Duration) = (8, Duration::from_secs(1));
/// The report follows the message that announces it.
const REPORTS: Duration = Duration::from_millis(1500);
/// The companion tells about a game that only waits. One that works can say nothing for up to
/// 30 s, and a start from a hard disk takes several times as long as others.
const SILENCE: Duration = Duration::from_secs(180);
const LIMIT: Duration = Duration::from_secs(600);
const MAX_FILE: u64 = 64 << 20;
const MAX_FOLDER: u64 = 256 << 20;
const MAX_FILES: usize = 8192;
const MAX_WORLD: u64 = 4 << 30;
const MAX_TEXT: u64 = 8 << 20;

/// Keeps the window hidden and says what a start does that ends or stands still without a word.
const COMPANION: &[u8] = include_bytes!("../../../../runtime/libraries/trial.jar");
const SAYS: &str = "Axial trial: ";

/// Folders that a start neither reads nor may show.
const LEFT: [&str; 5] = ["mods", "saves", "logs", "crash-reports", "screenshots"];
/// Java writes this file when it crashes itself. An old one is no answer.
const NATIVE_REPORT: &str = "hs_err";
const OPTIONS_FILE: &str = "options.txt";
const OPTIONS: [(&str, &str); 7] = [
    ("pauseOnLostFocus", "false"),
    ("soundCategory_master", "0.0"),
    ("tutorialStep", "none"),
    ("skipMultiplayerWarning", "true"),
    ("joinedFirstServer", "true"),
    ("onboardAccessibility", "false"),
    ("fullscreen", "false"),
];

/// The options of a start. The player's own file stays as it is.
fn options(own: &str) -> String {
    let is_other = |line: &&str| {
        let key = line.split(':').next().unwrap_or_default();
        !line.is_empty() && OPTIONS.iter().all(|(name, _)| *name != key)
    };
    let own = own.lines().filter(is_other).map(|line| format!("{line}\n"));
    let ours = OPTIONS.map(|(name, value)| format!("{name}:{value}\n"));
    own.chain(ours).collect()
}

/// Copies what the instance has apart from its mods. A folder over the limit holds data
/// that no start needs, so only its place stays.
fn copy_game(source: &Path, base: &Path, world: Option<&str>) -> io::Result<()> {
    fs::create_dir(base)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(NATIVE_REPORT) || LEFT.contains(&name) || name.starts_with('.') {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_file() && entry.metadata()?.len() <= MAX_FILE {
            fs::copy(entry.path(), base.join(name))?;
        } else if kind.is_dir() {
            copy_folder(source, base, name, MAX_FOLDER, &|_| true)?;
        }
    }
    for cache in LOADER_CACHES {
        if source.join(cache).is_dir() {
            copy_folder(source, base, cache, MAX_WORLD, &|_| true)?;
        }
    }
    if let Some(world) = world {
        let is_wanted = |path: &str| !path.ends_with("/session.lock");
        let world = format!("saves/{world}");
        copy_folder(source, base, &world, MAX_WORLD, &is_wanted)?;
    }
    let path = base.join(OPTIONS_FILE);
    let own = fs::read_to_string(&path).unwrap_or_default();
    fs::write(path, options(&own))
}

fn copy_folder(
    source: &Path,
    target: &Path,
    name: &str,
    max: u64,
    is_wanted: &dyn Fn(&str) -> bool,
) -> io::Result<()> {
    let (mut files, mut size) = (Vec::new(), 0);
    let (mut folders, mut open) = (Vec::new(), vec![name.to_owned()]);
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(source.join(&folder))? {
            let entry = entry?;
            let leaf = entry.file_name();
            let Some(leaf) = leaf.to_str() else { continue };
            let path = match folder.as_str() {
                "" => leaf.to_owned(),
                folder => format!("{folder}/{leaf}"),
            };
            let kind = entry.file_type()?;
            if !is_wanted(&path) {
                continue;
            } else if kind.is_dir() {
                open.push(path);
            } else if kind.is_file() {
                size += entry.metadata()?.len();
                files.push(path);
            }
        }
        folders.push(folder);
        if size > max || max == MAX_FOLDER && files.len() > MAX_FILES {
            return fs::create_dir_all(target.join(name));
        }
    }
    for folder in folders {
        fs::create_dir_all(target.join(folder))?;
    }
    for file in files {
        fs::copy(source.join(&file), target.join(&file))?;
    }
    Ok(())
}

/// Lays out the folder of one start. A game writes into its files, but not into its mods,
/// so those are links to the one copy of them.
fn lay_out(base: &Path, store: &Path, target: &Path, contents: &Contents) -> io::Result<()> {
    let is_wanted = |path: &str| !contents.without.contains(path);
    copy_folder(base, target, "", u64::MAX, &is_wanted)?;
    if !is_wanted(OPTIONS_FILE) {
        fs::write(target.join(OPTIONS_FILE), options(""))?;
    }
    let mods = target.join("mods");
    fs::create_dir_all(&mods)?;
    for name in &contents.mods {
        let (from, to) = (store.join(name), mods.join(name));
        fs::create_dir_all(to.parent().unwrap_or(&mods))?;
        if fs::hard_link(&from, &to).is_err() {
            fs::copy(from, to)?;
        }
    }
    for (name, bytes) in &contents.extra {
        fs::write(mods.join(name), bytes.as_slice())?;
    }
    Ok(())
}

/// The newest file that `is` accepts, unless it was there before.
fn newest(folder: &Path, since: Option<SystemTime>, is: fn(&str) -> bool) -> String {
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
pub(crate) fn left_in(game: &ScopedDirectory, since: SystemTime) -> io::Result<(String, String)> {
    Ok(left(&game.read_projection()?, Some(since)))
}

/// The crash report alone, of the game or of Java.
pub(super) fn report_in(game: &ScopedDirectory, since: SystemTime) -> io::Result<String> {
    Ok(report(&game.read_projection()?, Some(since)))
}

fn left(game: &Path, since: Option<SystemTime>) -> (String, String) {
    let log = newest(&game.join("logs"), since, |name| name == "latest.log");
    (log, report(game, since))
}

fn report(game: &Path, since: Option<SystemTime>) -> String {
    let report = newest(&game.join("crash-reports"), since, |name| {
        name.ends_with(".txt")
    });
    if !report.is_empty() {
        return report;
    }
    newest(game, since, |name| {
        name.starts_with(NATIVE_REPORT) && name.ends_with(".log")
    })
}

/// What Java printed when a thread that must not draw did it all the same. The game ends at once
/// and leaves no report. The calls that began it come first, because whose thread it is says
/// more than whom the game asked on the way.
pub(crate) fn aborted<'a>(printed: impl Iterator<Item = &'a str>) -> String {
    const ABORT: &str = "FATAL ERROR in native method: [LWJGL] Thread[";
    let mut printed = printed.skip_while(|line| !line.starts_with(ABORT));
    let head = printed.next();
    let calls = printed.filter(|line| line.trim_start().starts_with("at "));
    let calls: Vec<_> = calls.collect();
    let lines = head.into_iter().chain(calls.into_iter().rev());
    lines.collect::<Vec<_>>().join("\n")
}

fn has_report(game: &Path) -> bool {
    let has = |folder: &Path, start: &str| {
        let files = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut names = files.map(|file| file.file_name());
        names.any(|name| name.to_string_lossy().starts_with(start))
    };
    has(&game.join("crash-reports"), "crash-") || has(game, NATIVE_REPORT)
}

/// Everything that the starts of one search share.
pub(crate) struct Bench<'a> {
    plain: Copy,
    /// The launch with what Axial prepared for it.
    helped: Option<Copy>,
    /// The classes that it borrows.
    lent: Option<Lent>,
    /// How long a start stays in its world, if it opens one.
    stays: Option<Duration>,
    workspace: Option<ManagedWorkspace>,
    folder: PathBuf,
    count: AtomicU32,
    _turn: tokio::sync::MutexGuard<'a, ()>,
}

impl LaunchCoordinator {
    /// Test starts go before launches that are only prepared ahead of Play.
    pub(crate) fn set_testing(&self, is_testing: bool) {
        self.ahead.testing.store(is_testing, Ordering::Relaxed);
        self.ahead.changed.notify_one();
    }

    /// Whether a game runs or something installs. Test starts give way to both.
    pub(crate) fn is_needed_elsewhere(&self) -> bool {
        axial_resource::process_physical_work().activity().count != 0 || !self.installs.is_idle()
    }

    /// Copies the game and plans its launch once for all starts.
    pub(crate) async fn bench(
        &self,
        id: &InstanceId,
        mods: Vec<String>,
        world: Option<(String, Duration)>,
        cancel: &CancellationToken,
    ) -> Option<Bench<'_>> {
        let _turn = tokio::select! {
            turn = self.ahead.turn.lock() => turn,
            () = cancel.cancelled() => return None,
        };
        let (world, stays) = world.unzip();
        let (plain, helped) = tokio::join!(
            Box::pin(self.plan_copy(id, Help::None, world.as_deref(), cancel)),
            Box::pin(self.plan_copy(id, Help::Ready, world.as_deref(), cancel)),
        );
        let Some(plain) = plain else {
            if let Some(helped) = helped {
                helped.close().await;
            }
            return None;
        };
        let lent = match &helped {
            Some(Copy {
                command,
                mods: Some(mods),
                ..
            }) => linking::lend(&self.storage, id, command, mods).await,
            _ => None,
        };
        let op = plain.command.library_operation.clone();
        let library = &plain.command.library_dir;
        let folder = library.join(ManagedLibraryOperation::WORKSPACE);
        let (target, base, game) = (folder.clone(), linking::folder(library), plain.game.clone());
        let workspace = blocking(move || {
            let workspace = op.workspace()?;
            let source = game.read_projection()?;
            copy_game(&source, &base, world.as_deref())?;
            let store = target.join(STORE);
            for name in mods {
                let to = store.join(&name);
                fs::create_dir_all(to.parent().unwrap_or(&store))?;
                fs::copy(source.join("mods").join(name), to)?;
            }
            fs::write(target.join(COMPANION_FILE), COMPANION)?;
            Ok(workspace)
        });
        let bench = Bench {
            plain,
            helped,
            lent,
            stays,
            workspace: None,
            folder,
            count: AtomicU32::new(0),
            _turn,
        };
        match workspace.await {
            Ok(workspace) => Some(Bench {
                workspace: Some(workspace),
                ..bench
            }),
            Err(error) => {
                tracing::info!(kind = ?error.kind(), "No copy for test starts");
                bench.close().await;
                None
            }
        }
    }
}

const STORE: &str = "mods";
/// With fewer mods, a start is over before slower but better compiled code pays off.
const LARGE: usize = 100;
const COMPANION_FILE: &str = "trial.jar";

/// How many games of this size can start at the same time without slowing each other down much.
pub(crate) fn slots(mods: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    let free = resources::capture_host().available_mb.unwrap_or(0) as usize;
    let each = 1536 + 12 * mods;
    (cores / 3)
        .min(free.saturating_sub(1024) / each)
        .clamp(1, 4)
}

/// What the output of a running game has shown so far.
struct Watch {
    began: Instant,
    last: Instant,
    stage: Stage,
    /// It comes to rest from here on.
    ready: Option<Instant>,
    /// What it has drawn since.
    drawn: u32,
    fatal: Option<Instant>,
    says: String,
    waits: bool,
    stays: Option<Duration>,
}

impl Watch {
    fn new(stays: Option<Duration>) -> Self {
        let now = Instant::now();
        Self {
            began: now,
            last: now,
            stage: Stage::Begun,
            ready: None,
            drawn: 0,
            fatal: None,
            says: String::new(),
            waits: false,
            stays,
        }
    }

    fn see(&mut self, line: &str) {
        if line.is_empty() {
            self.drawn += 1;
            return;
        }
        if let Some(says) = line.strip_prefix(SAYS) {
            match says {
                "exits" | "works" | "waits" => self.says.clear(),
                "end" => (),
                _ => self.says += &format!("{says}\n"),
            }
            self.waits |= says == "waits";
            return;
        }
        self.last = Instant::now();
        self.stage = self.stage.max(Stage::shown(line));
        match self.stays {
            Some(_) if self.ready.is_none() && line.contains(" joined the game") => {
                self.ready = Some(self.last);
            }
            None if PICTURE.is_match(line) => (self.ready, self.drawn) = (Some(self.last), 0),
            _ => (),
        }
        if self.fatal.is_none() && is_fatal(line) {
            self.fatal = Some(self.last);
        }
    }

    /// Whether the start is over, and then whether it was good.
    fn end(&self) -> Option<bool> {
        let took = self.ready.map_or(SETTLES, |at| at - self.began);
        let settles = self.stays.unwrap_or(if self.drawn < DRAWS.0 {
            SETTLES.max(took / 6)
        } else {
            DRAWS.1.max(took / 12)
        });
        if self.fatal.is_some_and(|at| at.elapsed() > REPORTS) {
            Some(false)
        } else if self.fatal.is_none() && self.ready.is_some_and(|at| at.elapsed() > settles) {
            Some(true)
        } else if self.fatal.is_none() && self.is_silent() {
            Some(false)
        } else {
            None
        }
    }

    fn is_silent(&self) -> bool {
        let is_quiet = self.waits || self.last.elapsed() > SILENCE;
        self.ready.is_none() && is_quiet || self.began.elapsed() > LIMIT
    }
}

impl Bench<'_> {
    /// The mods that the prepared launch was made with. Starts with nearly the same ones are fast.
    pub(crate) fn linked_mods(&self) -> Option<&BTreeSet<String>> {
        self.lent.as_ref().map(|lent| &lent.mods)
    }

    /// Starts the game once and says how far it came, while it runs and at its end.
    pub(crate) async fn start(
        &self,
        contents: Contents,
        stop: &CancellationToken,
        reached: impl Fn(Stage),
    ) -> Result<Option<Failed>, NoStart> {
        let number = self.count.fetch_add(1, Ordering::Relaxed);
        let game = self.folder.join(format!("start-{number}"));
        let others = self.folder.join(format!("start-{number}.txt"));
        let helped = self.helped.as_ref().zip(self.lent.as_ref());
        let helped = helped.filter(|_| contents.others.is_some());
        let (copy, linked, args) = match helped {
            Some((copy, lent)) => {
                let command = &copy.command;
                let args = planned(command.delivery.as_ref(), &command.args).args;
                let (is_linked, args) = lent.linked.apply(args);
                let others = java_path(&others)?;
                let more = is_linked.then(|| format!("-Daxial.others={others}"));
                let natives = command.natives.iter().filter(|_| is_linked).cloned();
                let more = more.into_iter().chain(natives);
                let linked = Some(&lent.linked).filter(|_| is_linked);
                (copy, linked, more.chain(args.into_owned()).collect())
            }
            None => (&self.plain, None, self.plain.command.args.clone()),
        };
        let mut command = self.command(&copy.command, &args, &game, contents.mods.len())?;
        command.current_dir(&game);
        let (base, store) = (
            linking::folder(&copy.command.library_dir),
            self.folder.join(STORE),
        );
        let target = game.clone();
        let lacks_some = helped.is_some_and(|(_, lent)| lent.lacks_some);
        blocking(move || {
            if let Some(names) = &contents.others {
                // An empty name first says that some of them are gone.
                let gone = if lacks_some { "\n" } else { "" };
                fs::write(others, gone.to_owned() + &names.join("\n"))?;
            }
            lay_out(&base, &store, &target, &contents)
        })
        .await?;
        if stop.is_cancelled() {
            return Err(NoStart::Stopped);
        }
        let _reading = super::disk::read_ahead(&copy.command, linked, &args, &game);
        let (mut process, output) = match OwnedProcess::spawn(command) {
            Ok(started) => started,
            Err(SpawnError::BeforeSpawn(error)) => return Err(error.into()),
            Err(SpawnError::Unsettled(mut process, error)) => {
                process.settle().await;
                return Err(error.into());
            }
        };
        let mut watch = Watch::new(self.stays);
        let mut printed = String::new();
        let followed = follow(
            &mut process,
            output,
            &game,
            stop,
            &mut watch,
            &mut printed,
            &reached,
        );
        let is_good = followed.await;
        process.settle().await;
        let is_good = is_good?;
        tracing::info!(
            is_good,
            is_helped = helped.is_some(),
            stage = ?watch.stage,
            took_ms = watch.began.elapsed().as_millis() as u64,
            "A test start ended"
        );
        let is_silent = watch.fatal.is_none() && watch.is_silent();
        let has_world = self.stays.is_some();
        let (log, report) = blocking(move || {
            let left = match is_good {
                true => Default::default(),
                false => left(&game, None),
            };
            if has_world {
                // Nothing else in the folder of a start is large.
                fs::remove_dir_all(game.join("saves"))?;
            }
            Ok(left)
        })
        .await?;
        if is_good {
            reached(self.stays.map_or(Stage::Title, |_| Stage::World));
            return Ok(None);
        }
        let report = match report.is_empty() {
            true => aborted(printed.lines()),
            false => report,
        };
        Ok(Some(Failed {
            log: if log.is_empty() { printed } else { log },
            report,
            last: watch.says,
            is_silent,
        }))
    }

    fn command(
        &self,
        launch: &ValidatedLaunchCommand,
        args: &[String],
        game: &Path,
        mods: usize,
    ) -> io::Result<tokio::process::Command> {
        let mut command = process::java(launch.program());
        let companion = java_path(&self.folder.join(COMPANION_FILE))?;
        command.arg(format!("-javaagent:{companion}"));
        if mods < LARGE {
            command.arg("-XX:TieredStopAtLevel=1");
        }
        // Nobody asked for anything from the network.
        for kind in ["http.proxy", "https.proxy", "socksProxy"] {
            command.args([format!("-D{kind}Host=127.0.0.1"), format!("-D{kind}Port=9")]);
        }
        if launch.runtime.info().major > 8 {
            // Fabric would show its own error window.
            command.arg("-Djava.awt.headless=true");
        }
        let (base, game) = (java_path(launch.cwd())?, java_path(game)?);
        command.args(args.iter().map(|arg| arg.replace(&base, &game)));
        if cfg!(target_os = "macos") {
            // After a crash the system asks whether to open the windows again, and waits.
            command.args(["-ApplePersistenceIgnoreState", "YES"]);
            command.env("SDL_MAC_BACKGROUND_APP", "1");
        }
        Ok(command)
    }

    /// Removes everything. No start may run any more.
    pub(crate) async fn close(self) {
        self.plain.close().await;
        if let Some(helped) = self.helped {
            helped.close().await;
        }
        let Some(workspace) = self.workspace else {
            return;
        };
        if let Err(error) = blocking(move || workspace.clear()).await {
            tracing::info!(kind = ?error.kind(), "The copy for test starts stays until the next one");
        }
    }
}

async fn follow(
    process: &mut OwnedProcess,
    output: ProcessOutput,
    game: &Path,
    stop: &CancellationToken,
    watch: &mut Watch,
    printed: &mut String,
    reached: &impl Fn(Stage),
) -> Result<bool, NoStart> {
    let (sender, mut lines) = tokio::sync::mpsc::channel::<String>(256);
    let out = tokio::spawn(forward(output.stdout, sender.clone(), false));
    let err = tokio::spawn(forward(output.stderr, sender, true));
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let mut has_exited = false;
    let end = loop {
        tokio::select! {
            line = lines.recv() => match line {
                Some(line) => {
                    let before = watch.stage;
                    watch.see(&line);
                    if watch.stage > before && watch.fatal.is_none() {
                        reached(watch.stage);
                    }
                    let is_said = line.is_empty() || line.starts_with(SAYS);
                    if (printed.len() as u64) < MAX_TEXT && !is_said {
                        printed.push_str(&line);
                        printed.push('\n');
                    }
                }
                // Everything that it printed has been read.
                None => break Ok(false),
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
                if watch.fatal.is_none() && has_report(game) {
                    watch.fatal = Some(Instant::now());
                }
                if let Some(is_good) = watch.end() {
                    break Ok(is_good);
                }
            }
            () = stop.cancelled() => break Err(NoStart::Stopped),
        }
    };
    out.abort();
    err.abort();
    end
}

/// An empty line means a picture, but only on the output where the companion leaves it. A crash
/// report has empty lines as well.
async fn forward(
    pipe: impl AsyncRead + Unpin,
    lines: tokio::sync::mpsc::Sender<String>,
    has_pictures: bool,
) -> io::Result<()> {
    let mut pipe = BufReader::new(pipe);
    let mut line = Vec::new();
    while pipe.read_until(b'\n', &mut line).await? > 0 {
        let text = String::from_utf8_lossy(&line).trim_end().to_owned();
        line.clear();
        if (has_pictures || !text.is_empty()) && lines.send(text).await.is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_gets_the_chosen_mods_and_leaves_the_instance_alone() {
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("instance");
        for (path, text) in [
            ("options.txt", "fov:0.5\nsoundCategory_master:1.0\n"),
            ("config/a.json", "a"),
            ("config/b/b.json", "b"),
            (".fabric/remapped.jar", "made"),
            ("saves/Meadow/level.dat", "world"),
            ("saves/Meadow/session.lock", ""),
            ("saves/Other/level.dat", "world"),
            ("logs/latest.log", "old"),
            ("crash-reports/crash-1.txt", "old"),
            ("hs_err_pid1.log", "old"),
        ] {
            let path = game.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let store = folder.path().join("store");
        fs::create_dir(&store).unwrap();
        for name in ["a.jar", "b.jar"] {
            fs::write(store.join(name), name).unwrap();
        }
        let base = folder.path().join("base");
        copy_game(&game, &base, Some("Meadow")).unwrap();
        let contents = Contents {
            mods: ["b.jar".to_owned()].into(),
            without: ["config/a.json".to_owned()].into(),
            ..Contents::default()
        };
        let start = folder.path().join("start");
        lay_out(&base, &store, &start, &contents).unwrap();
        for (path, is_there) in [
            ("mods/b.jar", true),
            ("mods/a.jar", false),
            ("config/b/b.json", true),
            ("config/a.json", false),
            (".fabric/remapped.jar", true),
            ("saves/Meadow/level.dat", true),
            ("saves/Meadow/session.lock", false),
            ("saves/Other", false),
            ("logs", false),
            ("crash-reports", false),
            ("hs_err_pid1.log", false),
        ] {
            assert_eq!(start.join(path).exists(), is_there, "{path}");
        }
        let options = |folder: &Path| fs::read_to_string(folder.join("options.txt")).unwrap();
        assert!(options(&start).starts_with("fov:0.5\n"));
        assert!(options(&start).contains("soundCategory_master:0.0\n"));
        assert_eq!(options(&game), "fov:0.5\nsoundCategory_master:1.0\n");
        fs::write(start.join("config/b/b.json"), "changed").unwrap();
        assert_eq!(
            fs::read_to_string(base.join("config/b/b.json")).unwrap(),
            "b"
        );
    }

    #[test]
    fn a_failure_after_the_title_screen_still_counts() {
        let past = |millis| Instant::now().checked_sub(Duration::from_millis(millis));
        let mut watch = Watch::new(None);
        watch.began = past(9000).unwrap();
        watch.see("Created: 256x256 minecraft:textures/atlas/gui.png-atlas");
        assert_eq!((watch.stage, watch.end()), (Stage::Loaded, None));
        watch.ready = past(5000);
        assert_eq!(watch.end(), Some(true));
        watch.see("---- Failed to start Minecraft: java.lang.Error");
        assert_eq!(watch.end(), None);
        watch.fatal = past(2000);
        assert_eq!(watch.end(), Some(false));
    }

    #[test]
    fn the_companion_tells_where_a_game_stands_still() {
        let mut watch = Watch::new(None);
        for line in [
            "works",
            "main",
            "\tat a.B.c(D.java)",
            "end",
            "waits",
            "main",
            "\tat e.F.g(H.java)",
        ] {
            watch.see(&format!("{SAYS}{line}"));
        }
        assert_eq!(watch.says, "main\n\tat e.F.g(H.java)\n");
        assert_eq!(watch.end(), Some(false));
    }

    #[tokio::test]
    async fn only_the_companion_reports_pictures() {
        let (sender, mut lines) = tokio::sync::mpsc::channel(9);
        let report = &b"Crash Report\n\n\nno\n"[..];
        forward(report, sender.clone(), false).await.unwrap();
        forward(&b"\n\n"[..], sender, true).await.unwrap();
        let mut all = Vec::new();
        while let Some(line) = lines.recv().await {
            all.push(line);
        }
        assert_eq!(all, ["Crash Report", "no", "", ""]);
    }
}
