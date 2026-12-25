//! The session process actor. It spawns the validated command or gets a game
//! that was taken back, follows its output, observes startup and stop, then
//! settles the contained tree, the prepared natives and the outcome.
//!
//! Settlement retries back off and never give up: an unresolved tree stays
//! owned and visible until it settles.

use super::{
    logs::LogStream,
    outcome::{FailureClass, SessionExitFacts, SessionExitReason, SessionOutcome},
    output::Output,
    prepare::PreparedSession,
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

pub(super) async fn run(
    prepared: Arc<PreparedSession>,
    entry: Arc<SessionEntry>,
    cancellation: CancellationToken,
) {
    let _sentinel = SettlementSentinel(Arc::clone(&entry));
    let started = match start(&prepared, &entry, &cancellation).await {
        Ok(started) => started,
        Err(NotStarted { stopped }) => {
            return finish_without_process(&entry, stopped, prepared.natives()).await;
        }
    };
    let runtime = match (started.delivered, started.linked) {
        (false, false) => "original",
        (true, false) => "composed",
        (false, true) => "original_prelinked",
        (true, true) => "composed_prelinked",
    };
    entry.process_started(&started.process, runtime).await;
    prepared.mark_running();
    let Started {
        process,
        output,
        delivered,
        linked,
    } = started;
    let blame = supervise(process, output, &entry, prepared.natives(), &cancellation).await;
    let refused = refuse(prepared, entry.storage(), delivered, linked, blame);
    if refused.await.is_err() {
        tracing::warn!("A failed launch could not be recorded");
    }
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
    supervise(process, output, &entry, None, &cancellation).await;
}

struct Started {
    process: OwnedProcess,
    output: Output,
    delivered: bool,
    linked: bool,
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
        admission = work.admit(prepared.validated_command().revalidation_request()) => admission,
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
        let mut process = OwnedProcess::start(command)?;
        process.outlive_owner();
        Ok(Started {
            process,
            output,
            delivered,
            linked,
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
    /// The player gave up on a start that hung. That is no reason to doubt any file.
    Preparation,
    Everything,
}

/// Whatever this launch had beside its original command must not fail the same way twice,
/// and the next one looks into its files again.
async fn refuse(
    prepared: Arc<PreparedSession>,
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

/// A start that has printed nothing for this long hangs. In more than 6,000 starts that came to
/// their title the longest silence was 17 s, in a large pack on Windows, and once 30 s.
const HANGS: Duration = Duration::from_secs(45);

/// How the live phase ended.
#[derive(Clone, Copy, Default)]
struct Ending {
    stop_requested: bool,
    startup_stalled: bool,
    /// The player ended a start that hung, here or from outside.
    hung: bool,
}

/// Follows a game to its end. Returns what is to blame if it failed in a way that
/// comes back. When Axial closes, the game goes on and the next Axial takes it
/// back.
pub(super) async fn supervise(
    mut process: OwnedProcess,
    mut output: Output,
    entry: &Arc<SessionEntry>,
    natives: Natives,
    cancellation: &CancellationToken,
) -> Blame {
    let mut stop = entry.stop.subscribe();
    let began = tokio::time::Instant::now();
    let startup_deadline = began + STARTUP_OBSERVATION_TIMEOUT;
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
            return Blame::Nothing;
        }
        output.read(entry).await;
        if !startup_observed {
            let deadline_passed = tokio::time::Instant::now() >= startup_deadline;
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
                None if deadline_passed => break Ending::default(),
                Some((false, false)) if deadline_passed => {
                    break Ending {
                        startup_stalled: true,
                        ..Default::default()
                    };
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
    settle(process, output, entry, natives, startup_observed, ending).await
}

fn hangs(entry: &SessionEntry, output: &Output) -> bool {
    !entry.start_is_over() && output.silence() >= HANGS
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

/// Terminates and reaps the whole tree, reads the rest of the output, settles
/// natives and keeps the outcome.
async fn settle(
    mut process: OwnedProcess,
    mut output: Output,
    entry: &Arc<SessionEntry>,
    natives: Natives,
    mut startup_observed: bool,
    ending: Ending,
) -> Blame {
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
    if !startup_observed && !ending.stop_requested && !ending.startup_stalled {
        // The boot marker may have come with the last output.
        let (boot, has_output) = entry.startup_evidence().unwrap_or_default();
        startup_observed = boot
            && entry
                .telemetry
                .observe_startup(boot, has_output, settling_since.elapsed());
    }
    entry
        .telemetry
        .failure((!ending.stop_requested).then_some(TelemetryErrorKind::LaunchStartupFailed));
    settle_natives(entry, natives).await;
    let status = process.status();
    let outcome = entry
        .finish(SettledProcess::ChildExited {
            facts: SessionExitFacts {
                exit_code: status.and_then(|status| status.code()),
                signal: status.and_then(exit_signal),
                stop_requested: ending.stop_requested,
                was_running: startup_observed,
                left_crash_report: status.is_none() && left_crash_report(entry).await,
            },
            startup_stalled: ending.startup_stalled || ending.hung,
        })
        .await;
    if ending.hung {
        Blame::Preparation
    } else if !ending.stop_requested
        && (!startup_observed || returns(&outcome, Duration::from_millis(ran)))
    {
        Blame::Everything
    } else {
        Blame::Nothing
    }
}

/// The only sign of a crash when the system does not tell how a game ended.
async fn left_crash_report(entry: &SessionEntry) -> bool {
    let (Some(instance), Some(started)) = (entry.instance(), entry.current().started_at_ms) else {
        return false;
    };
    let since = UNIX_EPOCH + Duration::from_millis(started);
    blocking(move || super::bench::left_in(instance.game_directory(), since))
        .await
        .is_ok_and(|(_, report)| !report.is_empty())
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
    entry.telemetry.failure(None);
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
