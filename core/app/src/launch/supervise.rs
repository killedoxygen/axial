//! The session process actor. It spawns the validated command or gets a game
//! that was taken back, follows its output, observes startup and stop, then
//! settles the contained tree, the prepared natives and the outcome.
//!
//! Settlement retries back off and never give up: an unresolved tree stays
//! owned and visible until it settles.

use super::{
    bench::{is_from_loading, is_loader_page},
    logs::LogStream,
    outcome::{FailureClass, LaunchEvidence, SessionExitFacts, SessionExitReason, SessionOutcome},
    output::Output,
    prepare::{Again, PreparedSession},
    session::{STARTUP_OBSERVATION_TIMEOUT, SessionEntry, SessionPhase, SettledProcess, now_ms},
    tool::blocking,
};
use crate::{storage::MetadataStore, tasks::CancellationToken, telemetry::TelemetryErrorKind};
use axial_minecraft::process::{OwnedProcess, SpawnError, java};
use std::{
    process::ExitStatus,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

/// Settlement becomes visibly unresolved after this long; it still continues.
pub(super) const SETTLEMENT_DEADLINE: Duration = Duration::from_secs(5);
const SETTLE_RETRY_FIRST: Duration = Duration::from_millis(10);
const SETTLE_RETRY_LONGEST: Duration = Duration::from_secs(1);
/// How often a starting and a running game are asked for new output.
const STARTING_POLL: Duration = Duration::from_millis(10);
const RUNNING_POLL: Duration = Duration::from_millis(250);

type Natives = Option<Arc<crate::install::vanilla::PreparedNatives>>;

/// On a panic the task owner retains preparation and this sentinel marks the
/// session nonterminal. It never claims a child/tree was reaped by Drop.
struct SettlementSentinel(Arc<SessionEntry>);

impl Drop for SettlementSentinel {
    fn drop(&mut self) {
        if std::thread::panicking() && self.0.current().phase != SessionPhase::Exited {
            self.0.telemetry.failure(None);
            self.0.publish(|snapshot| {
                snapshot.phase = SessionPhase::Unresolved;
                snapshot.outcome = None;
            });
        }
    }
}

/// A start with prepared code that crashes before the title is followed by an ordinary one,
/// once in each Play.
pub(super) async fn run(
    mut prepared: Arc<PreparedSession>,
    mut again: Option<Again>,
    entry: Arc<SessionEntry>,
    cancellation: CancellationToken,
) {
    let _sentinel = SettlementSentinel(Arc::clone(&entry));
    loop {
        entry.publish(|snapshot| snapshot.is_signed_out = prepared.is_signed_out());
        let started = match start(&prepared, &entry, &cancellation).await {
            Ok(started) => started,
            Err(NotStarted { stopped }) => {
                return finish_without_process(&entry, stopped, prepared.natives()).await;
            }
        };
        let Started {
            process,
            output,
            delivered,
            linked,
            reading: _reading,
        } = started;
        let runtime = match (delivered, linked) {
            (false, false) => "original",
            (true, false) => "composed",
            (false, true) => "original_prelinked",
            (true, true) => "composed_prelinked",
        };
        entry.process_started(&process, runtime).await;
        let activity = &prepared.memory().activity;
        activity.set_running(true);
        let is_prepared = delivered || linked;
        let natives = prepared.natives();
        let ended = supervise(process, output, &entry, natives, &cancellation, is_prepared).await;
        activity.set_running(false);
        let Some(end) = ended else {
            return;
        };
        let refused = refuse(&prepared, entry.storage(), delivered, linked, end.blame);
        if refused.await.is_err() {
            tracing::warn!("A failed launch could not be recorded");
        }
        let again = again.take().filter(|_| end.is_early_crash && is_prepared);
        let second = match again {
            Some(again) => prepare_again(again, &entry).await,
            None => Err(NotStarted { stopped: false }),
        };
        prepared = match second {
            Ok(second) => Arc::new(second),
            Err(NotStarted { stopped: true }) => {
                return finish_without_process(&entry, true, None).await;
            }
            // Without a second start the first one is what the player gets to know.
            Err(NotStarted { stopped: false }) => return entry.finish(end.process).await,
        };
    }
}

/// Leaves the session as the first start left it, unless there is another one to go on with.
async fn prepare_again(again: Again, entry: &SessionEntry) -> Result<PreparedSession, NotStarted> {
    let mut stop = entry.stop.subscribe();
    let failed = NotStarted { stopped: false };
    if *stop.borrow() {
        return Err(failed);
    }
    entry.publish(|snapshot| {
        snapshot.phase = SessionPhase::Starting;
        snapshot.is_second_start = true;
    });
    let Ok(preparation) = again() else {
        return Err(failed);
    };
    let stopped = stop.wait_for(|stopped| *stopped);
    let Ok(Ok(mut prepared)) = preparation.join_or_stop(stopped).await else {
        let stopped = *entry.stop.borrow();
        return Err(NotStarted { stopped });
    };
    if entry.start_again(&mut prepared).await.is_err() {
        super::prepare::settle_natives(prepared.natives()).await;
        return Err(failed);
    }
    Ok(prepared)
}

/// Goes on with a game that an earlier Axial started.
pub(super) async fn take_over(
    process: OwnedProcess,
    output: Output,
    entry: Arc<SessionEntry>,
    cancellation: CancellationToken,
) {
    let _sentinel = SettlementSentinel(Arc::clone(&entry));
    // The next start removes its natives: only the Axial that made them knows them.
    if let Some(end) = supervise(process, output, &entry, None, &cancellation, false).await {
        entry.finish(end.process).await;
    }
}

struct Started {
    process: OwnedProcess,
    output: Output,
    delivered: bool,
    linked: bool,
    /// Files are read ahead as long as this exists.
    reading: Arc<()>,
}

struct NotStarted {
    stopped: bool,
}

async fn start(
    prepared: &PreparedSession,
    entry: &SessionEntry,
    cancellation: &CancellationToken,
) -> Result<Started, NotStarted> {
    let began = std::time::Instant::now();
    let mut stop = entry.stop.subscribe();
    // The command proof has this admission beside spawn.
    let work = axial_resource::process_physical_work();
    let admission = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(NotStarted { stopped: true }),
        _ = stop.wait_for(|stopped| *stopped) => return Err(NotStarted { stopped: true }),
        admission = work.admit(super::model::REVALIDATION) => admission,
    };
    let admission = admission.map_err(|error| {
        tracing::warn!(
            stage = "spawn_admission",
            cause = ?error,
            "Accepted launch could not start."
        );
        NotStarted { stopped: false }
    })?;
    // The exact proof, command and spawn run with no await between them; the
    // admission is released as soon as the process exists.
    let started = admission.run_inline(|workers| {
        if *stop.borrow() || cancellation.is_cancelled() {
            return Err(NoSpawn::Stopped);
        }
        prepared
            .validate_before_spawn(workers)
            .map_err(NoSpawn::Refused)?;
        let validated = prepared.validated_command();
        let super::delivery::Execution {
            is_delivered: delivered,
            args,
        } = super::delivery::select(validated.delivery.as_ref(), validated.args());
        let mut linked = false;
        let mut args = match &validated.linked {
            Some(candidate) => {
                let (applied, args) = candidate.apply(args);
                linked = applied;
                args
            }
            None => args,
        };
        if delivered || linked {
            args.to_mut()
                .splice(0..0, validated.natives.iter().cloned());
        }
        if let Some(start) = &validated.start {
            start.apply(args.to_mut());
        }
        tracing::info!(delivered, linked, "Selected launch runtime");
        let mut command = java(validated.program());
        command.args(args.iter()).current_dir(validated.cwd());
        let session = entry.current().session_id;
        let output = Output::create(&validated.library_dir, &session, &mut command);
        let linked_files = validated.linked.as_ref().filter(|_| linked);
        let reading = super::disk::read_ahead(validated, linked_files, &args, validated.cwd());
        let mut process = OwnedProcess::start(command)?;
        process.outlive_owner();
        Ok(Started {
            process,
            output,
            delivered,
            linked,
            reading,
        })
    });
    let (process, error) = match started {
        Ok(started) => {
            entry.milestone(super::reports::since("spawn", "Start Java", began));
            return Ok(started);
        }
        Err(NoSpawn::Stopped) => return Err(NotStarted { stopped: true }),
        Err(NoSpawn::Refused(error)) => {
            tracing::warn!(
                stage = "input_revalidation",
                cause = ?error,
                "Accepted launch could not start."
            );
            return Err(NotStarted { stopped: false });
        }
        Err(NoSpawn::Failed(SpawnError::BeforeSpawn(error))) => (None, error),
        Err(NoSpawn::Failed(SpawnError::Unsettled(process, error))) => (Some(process), error),
    };
    tracing::warn!(
        stage = if process.is_some() { "process_containment" } else { "process_spawn" },
        error_kind = ?error.kind(),
        os_error_code = error.raw_os_error(),
        "Accepted launch could not start."
    );
    entry
        .telemetry
        .failure(Some(TelemetryErrorKind::LaunchSpawnFailed));
    if let Some(mut process) = process {
        process.settle().await;
    }
    Err(NotStarted { stopped: false })
}

enum NoSpawn {
    Stopped,
    Refused(super::coordinator::LaunchError),
    Failed(SpawnError),
}

impl From<SpawnError> for NoSpawn {
    fn from(error: SpawnError) -> Self {
        Self::Failed(error)
    }
}

/// What the next start does without, or looks into again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blame {
    Nothing,
    /// Somebody ended a start that hung, or one that had given up without ending. That is no
    /// reason to doubt any file.
    Preparation,
    Everything,
}

/// Whatever this launch had beside its original command must not fail the same way twice,
/// and the next one looks into its files again.
async fn refuse(
    prepared: &Arc<PreparedSession>,
    storage: Arc<MetadataStore>,
    delivered: bool,
    linked: bool,
    blame: Blame,
) -> std::io::Result<()> {
    if blame == Blame::Nothing {
        return Ok(());
    }
    let newer = prepared.validated_command().newer.clone();
    if let Some(newer) = newer.filter(|_| blame == Blame::Everything) {
        newer.refuse().await?;
    }
    let prepared = Arc::clone(prepared);
    blocking(move || {
        let command = prepared.validated_command();
        if let Some(delivery) = command.delivery.as_ref().filter(|_| delivered) {
            delivery.refuse()?;
        }
        if let Some(linked) = command.linked.as_ref().filter(|_| linked) {
            linked.refuse()?;
        }
        if blame == Blame::Preparation {
            return Ok(());
        }
        if let Some(java) = &command.managed_launch {
            java.component().doubt()?;
        }
        crate::install::queue::doubt_version(&storage, &command.installed)
            .map_err(std::io::Error::other)
    })
    .await
}

/// A crash this soon keeps the player out of the game each time.
const STARTS: Duration = Duration::from_secs(300);

/// Whether a game that did start would crash the same way after every Play.
fn returns(outcome: &SessionOutcome, ran: Duration) -> bool {
    outcome.reason == SessionExitReason::CrashedAfterBoot
        && (ran < STARTS || outcome.failure_class == Some(FailureClass::ClasspathModuleConflict))
}

/// A start that somebody ends after this much silence was hanging. In more than 6,000 starts that
/// came to their title the longest silence was 17 s, in a large pack on Windows, and once 30 s.
/// A slow disk takes longer, so nobody but the player ends a silent game.
const HANGS: Duration = Duration::from_secs(45);

/// Whether a start crashed on the way to the title. Most exit codes alone say nothing about
/// that: a game that somebody ends from outside leaves one as well. At its page about failed
/// mods a loader has given up, although the game ends in order and may say that it has loaded.
fn is_early_crash(
    facts: &SessionExitFacts,
    evidence: &LaunchEvidence,
    report: &str,
    at_loader_page: bool,
) -> bool {
    /// How Windows ends a program after Ctrl+C.
    const CONTROL_C: i32 = 0xC000_013A_u32 as i32;
    let is_meant = facts.stop_requested
        || facts.exit_code == Some(0) && !at_loader_page
        || matches!(facts.exit_code, Some(130 | 137 | 143 | CONTROL_C))
        || matches!(facts.signal, Some(2 | 9 | 15));
    !is_meant
        && (evidence.gave_up || !report.is_empty() || is_native_crash(facts))
        && (!evidence.has_loaded || at_loader_page || is_from_loading(report))
}

/// Whether the system ended the game for a fault in native code. Java may not get to report one.
#[cfg(unix)]
fn is_native_crash(facts: &SessionExitFacts) -> bool {
    use libc::{SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV, SIGTRAP};
    let faults = [SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV, SIGTRAP];
    facts.signal.is_some_and(|signal| faults.contains(&signal))
}

#[cfg(windows)]
fn is_native_crash(facts: &SessionExitFacts) -> bool {
    use windows_sys::Win32::Foundation::{
        STATUS_ACCESS_VIOLATION as MEMORY, STATUS_HEAP_CORRUPTION as HEAP,
        STATUS_ILLEGAL_INSTRUCTION as INSTRUCTION, STATUS_STACK_BUFFER_OVERRUN as FAIL_FAST,
        STATUS_STACK_OVERFLOW as STACK,
    };
    let code = facts.exit_code;
    matches!(code, Some(MEMORY | HEAP | INSTRUCTION | FAIL_FAST | STACK))
}

/// What the end of a game says.
pub(super) struct End {
    pub(super) process: SettledProcess,
    pub(super) blame: Blame,
    pub(super) is_early_crash: bool,
}

/// How the live phase ended.
#[derive(Clone, Copy, Default)]
struct Ending {
    stop_requested: bool,
    /// The player ended a start that hung, here or from outside.
    hung: bool,
    /// Axial ended a prepared start whose loader had given up.
    gave_up: bool,
}

/// Follows a game to its end. When Axial closes, the game goes on without one, and the
/// next Axial takes it back.
pub(super) async fn supervise(
    mut process: OwnedProcess,
    mut output: Output,
    entry: &Arc<SessionEntry>,
    natives: Natives,
    cancellation: &CancellationToken,
    is_prepared: bool,
) -> Option<End> {
    let mut stop = entry.stop.subscribe();
    let began = tokio::time::Instant::now();
    // A game that was taken back came up before.
    let is_back = entry.current().phase == SessionPhase::Running;
    let mut startup_observed = is_back;
    if is_back {
        record_recency(entry).await;
    }
    let ending = loop {
        if *stop.borrow() {
            break Ending {
                stop_requested: true,
                hung: !is_back && hangs(entry, &output),
                ..Default::default()
            };
        }
        if cancellation.is_cancelled() {
            return None;
        }
        output.read(entry).await;
        if is_prepared
            && entry.evidence().names_loader_report
            && is_loader_page(&crash_report(entry).await)
        {
            // The loader only waits for the player now, and an ordinary start can take over.
            break Ending {
                gave_up: true,
                ..Default::default()
            };
        }
        if !startup_observed {
            match entry.startup_evidence() {
                // Without a log nobody knows better than that the game still runs.
                Some((boot, printed))
                    if entry.telemetry.observe_startup(
                        boot,
                        printed || output.is_lost(),
                        began.elapsed(),
                    ) =>
                {
                    startup_observed = true;
                    record_recency(entry).await;
                }
                // The game told that it cannot draw, and its window stays open.
                None if began.elapsed() >= STARTUP_OBSERVATION_TIMEOUT => {
                    break Ending::default();
                }
                _ => {}
            }
        }
        entry.publish(|snapshot| {
            snapshot.phase = if startup_observed {
                SessionPhase::Running
            } else {
                SessionPhase::Starting
            };
        });
        let poll = if startup_observed {
            RUNNING_POLL
        } else {
            STARTING_POLL
        };
        tokio::select! {
            _ = stop.changed() => {}
            () = cancellation.cancelled() => {}
            _ = process.wait() => {
                // A game that crashes has something to say, one that is ended by force has not.
                output.read(entry).await;
                break Ending {
                    hung: !is_back && hangs(entry, &output),
                    ..Default::default()
                };
            }
            () = tokio::time::sleep(poll) => {}
        }
    };
    let end = settle(
        process,
        output,
        entry,
        natives,
        startup_observed,
        is_prepared,
        ending,
    );
    Some(end.await)
}

fn hangs(entry: &SessionEntry, output: &Output) -> bool {
    let evidence = entry.evidence();
    !evidence.has_loaded && !evidence.gave_up && output.silence() >= HANGS
}

async fn record_recency(entry: &SessionEntry) {
    let Some(instance) = entry.instance() else {
        return;
    };
    let launched_at = entry.current().launched_at;
    if instance.record().instance.last_played_at == launched_at {
        return;
    }
    if !matches!(
        tokio::task::spawn_blocking(move || instance.record_successful_launch(&launched_at)).await,
        Ok(Ok(()))
    ) {
        // Recency is best effort. Its atomic failure leaves no file effect.
        tracing::warn!("Successful launch recency could not be saved.");
    }
}

/// Terminates and reaps the whole tree, reads the rest of the output and settles
/// natives.
async fn settle(
    mut process: OwnedProcess,
    mut output: Output,
    entry: &Arc<SessionEntry>,
    natives: Natives,
    mut startup_observed: bool,
    is_prepared: bool,
    ending: Ending,
) -> End {
    let settling_since = tokio::time::Instant::now();
    let mut retry = SETTLE_RETRY_FIRST;
    loop {
        let _ = process.terminate();
        let tree_settled = process.tree_settled().unwrap_or(false);
        let status = process.status();
        entry.publish(|snapshot| {
            snapshot.exit_code = status.and_then(|status| status.code());
            snapshot.tree_settled = tree_settled;
            snapshot.process_alive = !tree_settled;
            snapshot.phase = if settling_since.elapsed() >= SETTLEMENT_DEADLINE {
                SessionPhase::Unresolved
            } else if ending.stop_requested {
                SessionPhase::Stopping
            } else {
                SessionPhase::Settling
            };
        });
        if tree_settled {
            break;
        }
        output.read(entry).await;
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(SETTLE_RETRY_LONGEST);
    }
    // Nobody writes any more.
    output.finish(entry).await;
    let ran = entry
        .current()
        .started_at_ms
        .map_or(0, |started| now_ms().saturating_sub(started));
    if !startup_observed && !ending.stop_requested {
        // The boot marker may have come with the last output.
        let (boot, has_output) = entry.startup_evidence().unwrap_or_default();
        startup_observed = boot
            && entry
                .telemetry
                .observe_startup(boot, has_output, settling_since.elapsed());
    }
    settle_natives(entry, natives).await;
    let status = process.status();
    let report = crash_report(entry).await;
    let facts = SessionExitFacts {
        exit_code: status.and_then(|status| status.code()),
        signal: status.and_then(exit_signal),
        stop_requested: ending.stop_requested,
        was_running: startup_observed,
        left_crash_report: status.is_none() && !report.is_empty(),
    };
    let process = SettledProcess::ChildExited {
        facts,
        startup_stalled: ending.hung,
    };
    let evidence = entry.evidence();
    let at_loader_page = is_prepared && is_loader_page(&report);
    let is_early_crash = ending.gave_up
        || !ending.hung && is_early_crash(&facts, &evidence, &report, at_loader_page);
    let blame = if ending.hung {
        Blame::Preparation
    } else if evidence.lacks_window {
        // The graphics driver came too late or not at all, whatever the game was started with.
        Blame::Nothing
    } else if is_early_crash
        || at_loader_page
        || !ending.stop_requested
            && (!startup_observed || returns(&entry.outcome(&process), Duration::from_millis(ran)))
    {
        Blame::Everything
    } else if is_prepared && evidence.gave_up && !evidence.has_loaded {
        // Other threads kept its process until somebody ended it.
        Blame::Preparation
    } else {
        Blame::Nothing
    };
    End {
        process,
        blame,
        is_early_crash,
    }
}

/// What the game or its Java wrote about a crash.
async fn crash_report(entry: &SessionEntry) -> String {
    let (Some(instance), Some(started)) = (entry.instance(), entry.current().started_at_ms) else {
        return String::new();
    };
    let since = UNIX_EPOCH + Duration::from_millis(started);
    let report = blocking(move || super::bench::report_in(instance.game_directory(), since));
    report.await.unwrap_or_default()
}

async fn settle_natives(entry: &SessionEntry, natives: Natives) {
    let mut retry = SETTLE_RETRY_FIRST;
    while !super::prepare::try_settle_natives(natives.clone()).await {
        entry.publish(|snapshot| {
            snapshot.phase = SessionPhase::Unresolved;
            snapshot.tree_settled = true;
            snapshot.process_alive = false;
            snapshot.output_drained = true;
        });
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(SETTLE_RETRY_LONGEST);
    }
}

pub(super) async fn finish_without_process(
    entry: &Arc<SessionEntry>,
    stopped: bool,
    natives: Natives,
) {
    entry.output(LogStream::Stdout, None);
    entry.output(LogStream::Stderr, None);
    settle_natives(entry, natives).await;
    entry.finish(SettledProcess::NoChild { stopped }).await;
}

#[cfg(unix)]
fn exit_signal(status: ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(&status)
}

#[cfg(not(unix))]
fn exit_signal(_status: ExitStatus) -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_crash_before_the_title_leads_to_a_second_start() {
        const REPORT: &str = "---- Minecraft Crash Report ----\nDescription: Rendering overlay\n";
        const RELOAD: &str = "-- Last reload --\n\tReload reason: initial\n\tFinished: No\n";
        const NATIVE: &str = "# A fatal error has been detected by the Java Runtime Environment:";
        const MAIN: &str = "Exception in thread \"main\" java.lang.VerifyError: Bad type on stack";
        const WINDOW: &str = "Failed to initialize graphics window with current settings.";
        const DISPLAY: &str = "Failed to initialize the mod loading system and display.";
        const LOADED: &str = "[Render thread/INFO]: Sound engine started";
        const FORGE: &str = "Description: Mod loading error has occurred\n\njava.lang.Exception: Mod Loading has failed";
        const NEOFORGE: &str = "ModLoadingCrashException: Mod loading has failed";
        let ended = |exit_code, signal, line: &str, report: &str| {
            let mut evidence = LaunchEvidence::default();
            line.lines().for_each(|line| evidence.observe_line(line));
            let facts = SessionExitFacts {
                exit_code,
                signal,
                ..Default::default()
            };
            is_early_crash(&facts, &evidence, report, is_loader_page(report))
        };
        assert!(ended(Some(1), None, MAIN, ""));
        // The loader gave up on its window, and the player answered its message.
        assert!(ended(Some(1), None, WINDOW, ""));
        assert!(ended(Some(1), None, DISPLAY, ""));
        assert!(ended(Some(-1), None, "", REPORT));
        assert!(ended(None, Some(6), "", NATIVE));
        assert!(ended(Some(-1), None, LOADED, RELOAD));
        // The player closed the page that a loader shows instead of the title.
        assert!(ended(Some(0), None, LOADED, FORGE));
        assert!(ended(Some(0), None, LOADED, NEOFORGE));
        for line in [
            "[Render thread/FATAL]: Crash report saved to /game/crash-reports/crash-1-fml.txt",
            "<![CDATA[Crash report saved to C:\\game\\crash-1-fml.txt]]></log4j:Message>\r",
        ] {
            let mut evidence = LaunchEvidence::default();
            evidence.observe_line(line);
            assert!(evidence.names_loader_report, "{line}");
        }
        // Native code broke, and Java left no word.
        let (code, signal) = if cfg!(windows) {
            (Some(0xC000_0005_u32 as i32), None)
        } else {
            (None, Some(11))
        };
        assert!(ended(code, signal, "", ""));
        assert!(!ended(code, signal, LOADED, ""));
        // The title was there, or somebody ended the game.
        assert!(!ended(Some(-1), None, LOADED, REPORT));
        assert!(!ended(Some(1), None, "", ""));
        assert!(!ended(Some(0), None, MAIN, REPORT));
        for code in [130, 137, 143, -1_073_741_510] {
            assert!(!ended(Some(code), None, MAIN, REPORT), "exit {code}");
        }
        for signal in [2, 9, 15] {
            assert!(!ended(None, Some(signal), MAIN, REPORT), "signal {signal}");
            assert!(!ended(None, Some(signal), LOADED, FORGE), "signal {signal}");
        }
        let stopped = SessionExitFacts {
            exit_code: Some(1),
            stop_requested: true,
            ..Default::default()
        };
        for report in [REPORT, FORGE] {
            let evidence = LaunchEvidence::default();
            let at_loader_page = is_loader_page(report);
            assert!(!is_early_crash(&stopped, &evidence, report, at_loader_page));
        }
    }
}
