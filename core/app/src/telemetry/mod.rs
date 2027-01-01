//! Anonymous stats, sent only with consent.
//!
//! Settings holds `consent_change()` while it stores a new choice and then
//! publishes it. That waits for a batch that is being sent, so nothing is sent
//! after consent was withdrawn.

mod event;
mod sink;

pub use event::{
    FrontendErrorKind, FrontendErrorReportRequest, TelemetryErrorKind, TelemetryEvent,
    TelemetryLaunchOutcome, TelemetryLoader,
};
pub use sink::{CollectorConfig, CollectorConfigurationError, TelemetryEnvironment};

use event::QueuedEvent;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, OwnedRwLockWriteGuard, RwLock, RwLockWriteGuard, watch};

pub const QUEUE_CAPACITY: usize = 64;
pub const BATCH_CAPACITY: usize = 20;
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(30);
const ERROR_CAPACITY: usize = 30;
const ERROR_KIND_CAPACITY: usize = 5;

pub struct Telemetry {
    collector: Option<CollectorConfig>,
    admission: Arc<RwLock<()>>,
    state: Mutex<State>,
    urgent: Notify,
}

#[derive(Default)]
struct State {
    identity: Option<String>,
    queue: VecDeque<QueuedEvent>,
    errors: usize,
    errors_by_kind: HashMap<TelemetryErrorKind, usize>,
}

impl Telemetry {
    /// Starts without consent.
    pub fn new(collector: Option<CollectorConfig>) -> Self {
        Self {
            collector,
            admission: Arc::new(RwLock::new(())),
            state: Mutex::new(State::default()),
            urgent: Notify::new(),
        }
    }

    pub fn export_configured(&self) -> bool {
        self.collector.is_some()
    }

    /// Accepts events in tests and sends nothing.
    #[cfg(test)]
    pub(crate) fn configured_for_test() -> Arc<Self> {
        Arc::new(Self::new(Some(
            CollectorConfig::new(
                "phc_domain_fixture",
                "http://127.0.0.1:9",
                TelemetryEnvironment::TEST,
            )
            .expect("fixed local collector configuration"),
        )))
    }

    #[cfg(test)]
    pub(crate) fn queued_events_for_test(&self) -> Vec<TelemetryEvent> {
        self.state
            .lock()
            .expect("test telemetry state is not poisoned")
            .queue
            .iter()
            .map(QueuedEvent::event_for_test)
            .collect()
    }

    pub async fn consent_change(&self) -> ConsentChange<'_> {
        ConsentChange {
            telemetry: self,
            _admission: self.admission.write().await,
        }
    }

    /// Move this into the write of the settings, so that a lost request can't
    /// release it before the choice is stored.
    pub async fn consent_change_owned(self: &Arc<Self>) -> OwnedConsentChange {
        OwnedConsentChange {
            telemetry: self.clone(),
            _admission: self.admission.clone().write_owned().await,
        }
    }

    /// Drops the event without consent.
    pub fn emit(&self, event: TelemetryEvent) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        self.enqueue(&mut state, event)
    }

    pub fn report_frontend_error(&self, request: FrontendErrorReportRequest) -> bool {
        request.is_bounded()
            && self.emit(TelemetryEvent::ErrorCaptured {
                kind: TelemetryErrorKind::FrontendError,
            })
    }

    pub fn report_startup_failure(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state
            .errors_by_kind
            .contains_key(&TelemetryErrorKind::StartupFailed)
        {
            return false;
        }
        self.enqueue(
            &mut state,
            TelemetryEvent::ErrorCaptured {
                kind: TelemetryErrorKind::StartupFailed,
            },
        )
    }

    fn enqueue(&self, state: &mut State, event: TelemetryEvent) -> bool {
        if self.collector.is_none() || state.identity.is_none() {
            return false;
        }
        if let Some(kind) = event.error_kind() {
            let count = state.errors_by_kind.entry(kind).or_default();
            if state.errors >= ERROR_CAPACITY || *count >= ERROR_KIND_CAPACITY {
                return false;
            }
            *count += 1;
            state.errors += 1;
        }
        if state.queue.len() == QUEUE_CAPACITY {
            state.queue.pop_front();
        }
        state.queue.push_back(QueuedEvent::new(event));
        true
    }

    /// Never blocks and doesn't read what the panic says.
    pub fn capture_panic(&self) {
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        if self.enqueue(
            &mut state,
            TelemetryEvent::ErrorCaptured {
                kind: TelemetryErrorKind::Panic,
            },
        ) {
            self.urgent.notify_one();
        }
    }

    pub async fn flush_once(&self) -> usize {
        let Some(collector) = &self.collector else {
            return 0;
        };
        // Held while sending, so a change of consent waits for this batch.
        let _admission = self.admission.read().await;
        let Some((identity, events)) = self.drain_batch() else {
            return 0;
        };
        let count = events.len();
        if collector.send(&identity, events).await {
            count
        } else {
            0
        }
    }

    fn drain_batch(&self) -> Option<(String, Vec<QueuedEvent>)> {
        let mut state = self.state.lock().ok()?;
        let identity = state.identity.clone()?;
        let count = state.queue.len().min(BATCH_CAPACITY);
        if count == 0 {
            return None;
        }
        Some((identity, state.queue.drain(..count).collect()))
    }

    /// Await this at shutdown, which still tries to send what is queued. A failed
    /// batch is dropped, and every request has a time limit.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut interval = tokio::time::interval(FLUSH_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if *shutdown.borrow_and_update() {
                self.flush_remaining().await;
                return;
            }
            tokio::select! {
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() { self.flush_remaining().await; return; }
                }
                _ = self.urgent.notified() => { self.flush_once().await; }
                _ = interval.tick() => { self.flush_once().await; }
            }
        }
    }

    async fn flush_remaining(&self) {
        for _ in 0..QUEUE_CAPACITY.div_ceil(BATCH_CAPACITY) {
            // A failed batch is gone as well. Shutdown doesn't wait for events
            // that still arrive.
            if self
                .state
                .lock()
                .map_or(true, |state| state.queue.is_empty())
            {
                return;
            }
            self.flush_once().await;
        }
    }

    fn state_for_update(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Whether the player has only now agreed.
    fn publish_consent(&self, enabled: bool, identity: Option<&str>) -> bool {
        let identity = identity.filter(|_| enabled).and_then(canonical_identity);
        let mut state = self.state_for_update();
        if state.identity != identity || !enabled {
            state.queue.clear();
        }
        let began = state.identity.is_none() && identity.is_some();
        state.identity = identity;
        began
    }
}

pub struct ConsentChange<'a> {
    telemetry: &'a Telemetry,
    _admission: RwLockWriteGuard<'a, ()>,
}

impl ConsentChange<'_> {
    /// Call this once the choice is stored. The ID comes from the profile.
    pub fn publish(&self, enabled: bool, identity: Option<&str>) -> bool {
        self.telemetry.publish_consent(enabled, identity)
    }
}

pub struct OwnedConsentChange {
    telemetry: Arc<Telemetry>,
    _admission: OwnedRwLockWriteGuard<()>,
}

impl OwnedConsentChange {
    pub fn publish(&self, enabled: bool, identity: Option<&str>) -> bool {
        self.telemetry.publish_consent(enabled, identity)
    }
}

fn canonical_identity(identity: &str) -> Option<String> {
    // Only a UUID in its usual form, so that no path, name or token can end up
    // as the ID.
    if identity.len() != 36 {
        return None;
    }
    let canonical = uuid::Uuid::parse_str(identity).ok()?.to_string();
    canonical
        .eq_ignore_ascii_case(identity)
        .then_some(canonical)
}

static PANIC_TARGET: OnceLock<Mutex<Weak<Telemetry>>> = OnceLock::new();
static PANIC_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Also calls the hook that was there before. Sends nothing of what the panic says.
pub fn install_panic_capture(telemetry: &Arc<Telemetry>) {
    let slot = PANIC_TARGET.get_or_init(|| Mutex::new(Weak::new()));
    if let Ok(mut target) = slot.lock() {
        *target = Arc::downgrade(telemetry);
    }
    if PANIC_INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(telemetry) = PANIC_TARGET
            .get()
            .and_then(|slot| slot.try_lock().ok().and_then(|target| target.upgrade()))
        {
            telemetry.capture_panic();
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests;
