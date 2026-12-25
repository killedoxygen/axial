use crate::bootstrap::DesktopBootstrap;
use crate::presence::Presence;
use axial_api::{DesktopServices, ServerHandle};
use axial_app::{skins::ProfileMedia, tasks::TaskOwner};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::{Notify, watch};

/// How long closing waits for a pending skin change, and then again for work to end.
pub const PATIENCE: Duration = Duration::from_secs(5);
/// Asks the page to save the edits that still wait in it.
const SAVE_EDITS_EVENT: &str = "axial:desktop:save-edits";
/// Saving is one write on this computer.
const PAGE_PATIENCE: Duration = Duration::from_secs(1);
const TERMINAL_CONFLICT: &str = "Another desktop shutdown action is already in progress.";
const SHUTDOWN_INCOMPLETE: &str =
    "Application shutdown is incomplete. Settle active work and try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalIntent {
    Close,
    Restart,
    Reset,
    Update,
}

type TerminalResult = Result<(), String>;
type Attempt = Arc<watch::Sender<Option<TerminalResult>>>;

#[derive(Default)]
struct TerminalState {
    intent: Option<TerminalIntent>,
    active: Option<Attempt>,
    prepared: bool,
    admitted: bool,
    update_settled: bool,
    /// Some work did not end in time and ends with the process.
    abandoned: bool,
    event_loop_ended: bool,
    event_loop_settled: bool,
}

#[derive(Clone)]
pub struct DesktopLifecycle {
    tasks: TaskOwner,
    services: Arc<Mutex<Option<LifecycleServices>>>,
    terminal: Arc<Mutex<TerminalState>>,
    terminal_changed: Arc<Notify>,
    edits_saved: Arc<Notify>,
    patience: Duration,
    exit_allowed: Arc<AtomicBool>,
    presence: Presence,
}

#[derive(Clone)]
struct LifecycleServices {
    server: Arc<ServerHandle>,
    skins: Arc<ProfileMedia>,
}

impl DesktopLifecycle {
    pub fn new(services: &DesktopServices, presence: Presence) -> Self {
        Self {
            tasks: services.tasks.clone(),
            services: Arc::new(Mutex::new(Some(LifecycleServices {
                server: services.server.clone(),
                skins: services.skins.clone(),
            }))),
            terminal: Arc::new(Mutex::new(TerminalState::default())),
            terminal_changed: Arc::new(Notify::new()),
            edits_saved: Arc::new(Notify::new()),
            patience: PATIENCE,
            exit_allowed: Arc::new(AtomicBool::new(false)),
            presence,
        }
    }

    fn state(&self) -> MutexGuard<'_, TerminalState> {
        crate::lock(&self.terminal)
    }

    fn retained_services(&self) -> Result<LifecycleServices, String> {
        crate::lock(&self.services)
            .clone()
            .ok_or_else(|| SHUTDOWN_INCOMPLETE.to_string())
    }

    /// Tauri plugins and late IPC resolvers can retain managed facades after
    /// run_return. Release this shared payload only after actual shutdown joins;
    /// accepted effects keep their own strong captures until they return.
    pub fn release_services_after_exit(&self) -> TerminalResult {
        let state = self.state();
        if !state.event_loop_settled
            || state.active.is_some()
            || (state.admitted
                && state.intent == Some(TerminalIntent::Update)
                && !state.update_settled)
            || self.tasks.shutdown_receipt().is_none()
        {
            return Err(SHUTDOWN_INCOMPLETE.into());
        }
        let mut services = crate::lock(&self.services);
        if services
            .as_ref()
            .is_some_and(|services| !services.server.is_shutdown_settled())
        {
            return Err(SHUTDOWN_INCOMPLETE.into());
        }
        let retained = services.take();
        drop(services);
        drop(state);
        drop(retained);
        Ok(())
    }

    pub fn exit_allowed(&self) -> bool {
        self.exit_allowed.load(Ordering::Acquire)
    }

    /// Carries only an admitted, completed restart through ordinary event-loop
    /// exit. Main consumes this after cleanup and releases service owners before
    /// launching the successor process.
    pub fn restart_after_exit(&self) -> bool {
        let state = self.state();
        self.exit_allowed()
            && state.event_loop_ended
            && state.admitted
            && state.prepared
            && state.active.is_none()
            && state.intent == Some(TerminalIntent::Restart)
    }

    #[cfg(test)]
    pub fn for_test(services: &DesktopServices) -> Self {
        Self::new(services, Presence::disabled())
    }

    /// A page that does not answer, such as one that is still loading, has nothing to save.
    async fn save_edits(&self, app: &AppHandle) {
        let saved = self.edits_saved.notified();
        tokio::pin!(saved);
        saved.as_mut().enable();
        if app
            .emit_to(crate::window::MAIN_WINDOW, SAVE_EDITS_EVENT, ())
            .is_ok()
        {
            let _ = tokio::time::timeout(PAGE_PATIENCE, saved).await;
        }
    }

    /// Native terminal effects use this only after shutdown is prepared.
    pub fn allow_exit(&self) {
        self.exit_allowed.store(true, Ordering::Release);
    }

    pub async fn prepare_exit(&self, intent: TerminalIntent) -> TerminalResult {
        let mut receiver = {
            let mut state = self.state();
            if state.event_loop_ended && (!state.admitted || state.intent != Some(intent)) {
                return Err(SHUTDOWN_INCOMPLETE.into());
            }
            if state.intent == Some(TerminalIntent::Update)
                && matches!(intent, TerminalIntent::Close | TerminalIntent::Restart)
                && state.update_settled
                && state.active.is_none()
            {
                state.intent = Some(intent);
                state.prepared = false;
            }
            if intent == TerminalIntent::Close
                && matches!(
                    state.intent,
                    Some(TerminalIntent::Reset | TerminalIntent::Update)
                )
                && state.admitted
                && !state.prepared
                && state.active.is_none()
            {
                state.intent = Some(TerminalIntent::Close);
            }
            match state.intent {
                Some(active) if active != intent => return Err(TERMINAL_CONFLICT.into()),
                // Reserve before any renderer/skin await. Same-intent callers
                // join one owned attempt; competing intents cannot reuse its ACK.
                None => state.intent = Some(intent),
                Some(_) => {}
            }
            if state.prepared {
                return Ok(());
            }
            if let Some(active) = &state.active {
                active.subscribe()
            } else {
                let (sender, receiver) = watch::channel(None);
                let attempt = Arc::new(sender);
                state.active = Some(attempt.clone());
                let owner = AttemptOwner {
                    lifecycle: self.clone(),
                    attempt,
                    finished: false,
                };
                let lifecycle = self.clone();
                // Accepted shutdown owns its worker even if the IPC waiter disappears.
                tokio::spawn(async move {
                    let result = lifecycle.prepare_and_settle(intent).await;
                    owner.finish(result);
                });
                receiver
            }
        };
        loop {
            if let Some(result) = receiver.borrow_and_update().clone() {
                return result;
            }
            receiver
                .changed()
                .await
                .map_err(|_| SHUTDOWN_INCOMPLETE.to_string())?;
        }
    }

    async fn prepare_and_settle(&self, intent: TerminalIntent) -> TerminalResult {
        let services = self.retained_services()?;
        let admitted = self.state().admitted;
        let recovery = services.server.recovery();
        if !admitted {
            match intent {
                TerminalIntent::Close => {}
                TerminalIntent::Restart | TerminalIntent::Update => {
                    recovery.ensure_no_interrupted_launch()?;
                }
                TerminalIntent::Reset => {
                    recovery.ensure_no_interrupted_launch()?;
                    // Active work is cancelled first; its durable remainder
                    // is rechecked after quiescence.
                    if self.tasks.status().is_idle() {
                        recovery.ensure_reset_allowed()?;
                    }
                }
            }
            // It needs open admission. What is not done in time is given up,
            // because it may not keep the app open.
            match tokio::time::timeout(self.patience, services.skins.flush_pending()).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "Going on without a pending skin change");
                }
                Err(_) => tracing::warn!("Going on without a pending skin change"),
            }
            let mut state = self.state();
            if state.event_loop_ended || state.intent != Some(intent) {
                return Err(SHUTDOWN_INCOMPLETE.into());
            }
            if intent == TerminalIntent::Reset {
                // A confirmed reset cancels and joins already accepted work.
                self.tasks.close_admission();
            } else {
                self.tasks
                    .try_close_idle()
                    .map_err(|_| busy_message(intent).to_string())?;
            }
            state.admitted = true;
        }
        if intent == TerminalIntent::Reset {
            self.settle(&services, true).await?;
            // A refused reset leaves preserve-only Close available.
            recovery.ensure_reset_allowed()?;
        } else {
            self.settle_or_abandon(&services, intent != TerminalIntent::Update)
                .await;
        }
        Ok(())
    }

    /// Keeps HTTP status readable while the package-aware updater applies or fails.
    pub async fn prepare_update(&self) -> TerminalResult {
        self.prepare_exit(TerminalIntent::Update).await
    }

    /// Windows' package updater exits the process itself after spawning its
    /// installer. The adapter releases its HTTP response first, then calls this
    /// fence before native installation can make that process-exit decision.
    #[cfg(any(windows, test))]
    pub async fn prepare_update_process_exit(&self) -> TerminalResult {
        let services = self.retained_services()?;
        {
            let state = self.state();
            if state.intent != Some(TerminalIntent::Update)
                || !state.prepared
                || state.update_settled
            {
                return Err("The native update has not entered its installation phase.".into());
            }
        }
        self.settle_or_abandon(&services, true).await;
        Ok(())
    }

    pub fn finish_update_settled(&self) -> TerminalResult {
        let mut state = self.state();
        if state.intent != Some(TerminalIntent::Update) || !state.prepared {
            return Err("The native update has not entered its installation phase.".into());
        }
        state.update_settled = true;
        self.terminal_changed.notify_waiters();
        Ok(())
    }

    /// Cancels and joins what still runs once the event loop is over or never
    /// began. `false` means that some work did not end: its owners abort when
    /// they are dropped, so the process has to exit without dropping them.
    pub async fn shutdown_after_event_loop(&self) -> bool {
        let Ok(services) = self.retained_services() else {
            // Only a previously completed post-loop shutdown can release it.
            return true;
        };
        self.state().event_loop_ended = true;
        self.terminal_changed.notify_waiters();
        // A native installer owns effects outside TaskOwner, so exit waits for it.
        // Register the notification before inspecting state.
        loop {
            let changed = self.terminal_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let installing = {
                let state = self.state();
                state.admitted
                    && state.intent == Some(TerminalIntent::Update)
                    && !state.update_settled
                    && (state.prepared || state.active.is_some())
            };
            if !installing {
                break;
            }
            changed.await;
        }
        self.settle_or_abandon(&services, true).await;
        let mut state = self.state();
        state.event_loop_settled = true;
        !state.abandoned
    }

    /// What crashed or does not end in time must not keep the app open. The
    /// next start cleans up after it, as it does after a power cut.
    async fn settle_or_abandon(&self, services: &LifecycleServices, stop_api: bool) {
        if self.state().abandoned {
            return;
        }
        if let Err(error) = self.settle(services, stop_api).await {
            tracing::warn!(%error, "Going on before all work has ended");
            self.state().abandoned = true;
        }
    }

    /// The one desktop shutdown order: accepted work, presence,
    /// then the API owner, which stops domain services and HTTP.
    async fn settle(&self, services: &LifecycleServices, stop_api: bool) -> TerminalResult {
        let settled = async {
            self.tasks
                .shutdown(self.patience)
                .await
                .map_err(|_| SHUTDOWN_INCOMPLETE.to_string())?;
            self.presence.shutdown().await?;
            if stop_api && let Err(error) = services.server.shutdown().await {
                if !services.server.is_shutdown_settled() {
                    return Err(error);
                }
                tracing::warn!(%error, "Local API shutdown settled after a worker error");
            }
            Ok(())
        };
        tokio::time::timeout(self.patience, settled)
            .await
            .unwrap_or_else(|_| Err(SHUTDOWN_INCOMPLETE.into()))
    }

    fn finish_attempt(&self, attempt: &Attempt, result: TerminalResult) {
        let mut state = self.state();
        if state
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, attempt))
        {
            state.active = None;
            state.prepared = result.is_ok();
            if !state.admitted {
                state.intent = None;
                state.update_settled = false;
            }
            attempt.send_replace(Some(result));
            self.terminal_changed.notify_waiters();
        }
    }
}

/// The page has saved its edits.
#[tauri::command]
pub fn edits_saved(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
) -> Result<(), String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    lifecycle.edits_saved.notify_waiters();
    Ok(())
}

/// Setup callbacks must not return an error: Tauri would panic before retained
/// service cleanup, which follows once this dialog has ended the event loop.
pub fn report_window_startup_failure(app: AppHandle, lifecycle: DesktopLifecycle) {
    tracing::error!("Could not open the main window");
    let handle = app.clone();
    app.dialog()
        .message("The main Axial window could not open. Close Axial and try again.")
        .title("Axial could not start")
        .kind(MessageDialogKind::Error)
        .show(move |_| {
            lifecycle.allow_exit();
            handle.exit(1);
        });
}

struct AttemptOwner {
    lifecycle: DesktopLifecycle,
    attempt: Attempt,
    finished: bool,
}

impl AttemptOwner {
    fn finish(mut self, result: TerminalResult) {
        self.finished = true;
        self.lifecycle.finish_attempt(&self.attempt, result);
    }
}

impl Drop for AttemptOwner {
    fn drop(&mut self) {
        if !self.finished {
            self.lifecycle
                .finish_attempt(&self.attempt, Err(SHUTDOWN_INCOMPLETE.into()));
        }
    }
}

fn busy_message(intent: TerminalIntent) -> &'static str {
    match intent {
        TerminalIntent::Close => {
            "Close is blocked while installs, launches or other application work are active."
        }
        TerminalIntent::Restart => {
            "Restart is blocked while installs, launches or other application work are active."
        }
        TerminalIntent::Reset => "Reset is blocked while application work is active.",
        TerminalIntent::Update => "Update is blocked while application work is active.",
    }
}

pub async fn request_window_close(app: AppHandle, lifecycle: DesktopLifecycle) -> TerminalResult {
    // The native side effect also survives a dropped command response.
    tokio::spawn(async move {
        lifecycle.save_edits(&app).await;
        lifecycle.prepare_exit(TerminalIntent::Close).await?;
        if let Some(window) = app.get_webview_window(crate::window::MAIN_WINDOW) {
            let _ = window.destroy();
        }
        lifecycle.allow_exit();
        app.exit(0);
        Ok(())
    })
    .await
    .map_err(|_| SHUTDOWN_INCOMPLETE.to_string())?
}

#[tauri::command]
pub async fn window_close(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
) -> TerminalResult {
    crate::window::require_main_window(&window, &bootstrap)?;
    request_window_close(app, lifecycle.inner().clone()).await
}

#[tauri::command]
pub async fn app_restart(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
) -> TerminalResult {
    crate::window::require_main_window(&window, &bootstrap)?;
    let lifecycle = lifecycle.inner().clone();
    tokio::spawn(async move {
        lifecycle.prepare_exit(TerminalIntent::Restart).await?;
        lifecycle.allow_exit();
        // Tauri's request_restart bypasses run_return's caller by relaunching
        // inside the Exit callback. Main must release our service owners first.
        app.exit(0);
        Ok(())
    })
    .await
    .map_err(|_| SHUTDOWN_INCOMPLETE.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture() -> (tempfile::TempDir, DesktopLifecycle, std::net::SocketAddr) {
        let directory = tempfile::tempdir().unwrap();
        let services = axial_api::start_in_profile(directory.path().join("profile"), None)
            .await
            .unwrap();
        let url = tauri::Url::parse(&services.server.bootstrap().base_url).unwrap();
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], url.port().unwrap()));
        let lifecycle = DesktopLifecycle::for_test(&services);
        (directory, lifecycle, address)
    }

    #[tokio::test]
    async fn service_release_requires_joined_exit_and_preserves_existing_strong_captures() {
        let (_directory, lifecycle, _) = fixture().await;
        let facade = lifecycle.clone();
        let retained = lifecycle.retained_services().unwrap();
        let server = Arc::downgrade(&retained.server);
        let skins = Arc::downgrade(&retained.skins);
        let saved = Arc::downgrade(&retained.skins.library);
        assert!(lifecycle.release_services_after_exit().is_err());
        lifecycle.prepare_exit(TerminalIntent::Close).await.unwrap();
        assert!(retained.server.is_shutdown_settled());
        assert!(lifecycle.release_services_after_exit().is_err());
        lifecycle.shutdown_after_event_loop().await;
        lifecycle.release_services_after_exit().unwrap();
        assert!(facade.retained_services().is_err());
        assert!(server.upgrade().is_some());
        assert!(skins.upgrade().is_some());
        assert!(saved.upgrade().is_some());
        drop(retained);
        assert!(server.upgrade().is_none());
        assert!(skins.upgrade().is_none());
        assert!(saved.upgrade().is_none());
        facade.release_services_after_exit().unwrap();
    }

    #[tokio::test]
    async fn restart_handoff_waits_for_event_loop_cleanup() {
        let (_directory, lifecycle, address) = fixture().await;
        assert!(!lifecycle.restart_after_exit());
        lifecycle
            .prepare_exit(TerminalIntent::Restart)
            .await
            .unwrap();
        assert!(
            lifecycle
                .retained_services()
                .unwrap()
                .server
                .is_shutdown_settled()
        );
        assert!(!lifecycle.restart_after_exit());
        lifecycle.allow_exit();
        assert!(!lifecycle.restart_after_exit());
        lifecycle.shutdown_after_event_loop().await;
        assert!(lifecycle.restart_after_exit());
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }

    #[tokio::test]
    async fn busy_restart_cannot_turn_later_failure_cleanup_into_a_restart() {
        let (_directory, lifecycle, address) = fixture().await;
        let (finish, wait) = tokio::sync::oneshot::channel();
        let work = lifecycle
            .tasks
            .try_spawn((), |_| async move {
                let _ = wait.await;
            })
            .unwrap();
        assert_eq!(
            lifecycle.prepare_exit(TerminalIntent::Restart).await,
            Err(busy_message(TerminalIntent::Restart).into())
        );
        assert!(!lifecycle.restart_after_exit());
        assert!(!lifecycle.exit_allowed());
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        finish.send(()).unwrap();
        work.join().await.unwrap();
        lifecycle.shutdown_after_event_loop().await;
        lifecycle.allow_exit();
        assert!(!lifecycle.restart_after_exit());
    }

    #[tokio::test]
    async fn close_reset_and_settled_update_do_not_request_a_restart() {
        for intent in [
            TerminalIntent::Close,
            TerminalIntent::Reset,
            TerminalIntent::Update,
        ] {
            let (_directory, lifecycle, _) = fixture().await;
            lifecycle.prepare_exit(intent).await.unwrap();
            if intent == TerminalIntent::Update {
                lifecycle.finish_update_settled().unwrap();
            }
            lifecycle.allow_exit();
            lifecycle.shutdown_after_event_loop().await;
            assert!(!lifecycle.restart_after_exit(), "{intent:?}");
        }
    }

    #[tokio::test]
    async fn crashed_and_stuck_work_cannot_keep_the_app_open() {
        let (_directory, lifecycle, _) = fixture().await;
        let crashed = lifecycle
            .tasks
            .try_spawn((), |_| async { panic!("crashed on purpose") })
            .unwrap();
        assert!(crashed.join().await.is_err());
        lifecycle
            .prepare_exit(TerminalIntent::Restart)
            .await
            .unwrap();
        lifecycle.allow_exit();
        assert!(!lifecycle.shutdown_after_event_loop().await);
        assert!(lifecycle.restart_after_exit());

        let (_directory, mut lifecycle, _) = fixture().await;
        lifecycle.patience = Duration::from_millis(20);
        let _stuck = lifecycle
            .tasks
            .try_spawn((), |_| std::future::pending::<()>())
            .unwrap();
        assert_eq!(
            lifecycle.prepare_exit(TerminalIntent::Close).await,
            Err(busy_message(TerminalIntent::Close).into())
        );
        assert!(!lifecycle.shutdown_after_event_loop().await);
    }

    #[tokio::test]
    async fn update_waits_for_running_work_but_not_for_a_leftover_change() {
        let (_directory, lifecycle, _) = fixture().await;
        let recovery = lifecycle.retained_services().unwrap().server.recovery();
        recovery
            .instances
            .registry()
            .storage()
            .execute(
                "INSERT INTO instance_setups VALUES('left','left','{}','pending')",
                [],
            )
            .unwrap();
        let (finish, wait) = tokio::sync::oneshot::channel();
        let work = lifecycle
            .tasks
            .try_spawn((), |_| async move {
                let _ = wait.await;
            })
            .unwrap();
        assert_eq!(
            lifecycle.prepare_update().await,
            Err(busy_message(TerminalIntent::Update).into())
        );
        finish.send(()).unwrap();
        work.join().await.unwrap();
        lifecycle.prepare_update().await.unwrap();
        assert!(recovery.ensure_reset_allowed().is_err());
    }

    #[tokio::test]
    async fn busy_close_preserves_api_and_admission_then_retry_settles() {
        let (_directory, lifecycle, address) = fixture().await;
        let (release, wait) = tokio::sync::oneshot::channel();
        let work = lifecycle
            .tasks
            .try_spawn((), |_| async move {
                let _ = wait.await;
            })
            .unwrap();
        assert_eq!(
            lifecycle.prepare_exit(TerminalIntent::Close).await,
            Err(busy_message(TerminalIntent::Close).into())
        );
        assert!(!lifecycle.tasks.status().closing);
        assert!(!lifecycle.exit_allowed());
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        release.send(()).unwrap();
        work.join().await.unwrap();
        lifecycle.prepare_exit(TerminalIntent::Close).await.unwrap();
        assert!(lifecycle.tasks.status().closing);
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
        // Preparing shutdown alone cannot grant a native exit side effect.
        assert!(!lifecycle.exit_allowed());
    }

    #[tokio::test]
    async fn repeated_close_joins_one_terminal_intent_and_rejects_restart() {
        let (_directory, lifecycle, _) = fixture().await;
        let (first, second) = tokio::join!(
            lifecycle.prepare_exit(TerminalIntent::Close),
            lifecycle.prepare_exit(TerminalIntent::Close),
        );
        first.unwrap();
        second.unwrap();
        assert_eq!(
            lifecycle.prepare_exit(TerminalIntent::Restart).await,
            Err(TERMINAL_CONFLICT.into())
        );
        assert!(!lifecycle.exit_allowed());
    }

    #[tokio::test]
    async fn update_keeps_status_available_until_native_installation_has_settled() {
        let (_directory, lifecycle, address) = fixture().await;
        assert!(lifecycle.finish_update_settled().is_err());
        lifecycle.prepare_update().await.unwrap();
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        assert_eq!(
            lifecycle.prepare_exit(TerminalIntent::Restart).await,
            Err(TERMINAL_CONFLICT.into())
        );
        assert!(matches!(
            lifecycle.tasks.try_spawn((), |_| async {}),
            Err(axial_app::tasks::SpawnError::Closed)
        ));
        lifecycle.finish_update_settled().unwrap();
        lifecycle
            .prepare_exit(TerminalIntent::Restart)
            .await
            .unwrap();
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }

    async fn assert_settled_update_can_close(stop_api_before_settlement: bool) {
        let (_directory, lifecycle, address) = fixture().await;
        assert!(lifecycle.finish_update_settled().is_err());
        lifecycle.prepare_update().await.unwrap();
        if stop_api_before_settlement {
            lifecycle.prepare_update_process_exit().await.unwrap();
        }
        assert_eq!(
            tokio::net::TcpStream::connect(address).await.is_err(),
            stop_api_before_settlement
        );
        assert_eq!(
            lifecycle.prepare_exit(TerminalIntent::Close).await,
            Err(TERMINAL_CONFLICT.into())
        );
        // Exercise the native owner's explicit settlement boundary, not an installer.
        lifecycle.finish_update_settled().unwrap();
        let close = lifecycle.prepare_exit(TerminalIntent::Close).await;
        let server_settled = lifecycle
            .retained_services()
            .unwrap()
            .server
            .is_shutdown_settled();
        let http_stopped = tokio::net::TcpStream::connect(address).await.is_err();
        if close.is_err() {
            lifecycle
                .prepare_exit(TerminalIntent::Restart)
                .await
                .unwrap();
        }
        assert!(matches!(
            lifecycle.tasks.try_spawn((), |_| async {}),
            Err(axial_app::tasks::SpawnError::Closed)
        ));
        assert!(!lifecycle.exit_allowed());
        assert!(!lifecycle.restart_after_exit());
        lifecycle.shutdown_after_event_loop().await;
        lifecycle.release_services_after_exit().unwrap();
        assert!(lifecycle.retained_services().is_err());
        assert_eq!(close, Ok(()));
        assert!(server_settled);
        assert!(http_stopped);
    }

    #[tokio::test]
    async fn settled_update_can_close_with_live_http() {
        assert_settled_update_can_close(false).await;
    }

    #[tokio::test]
    async fn settled_update_can_close_with_already_joined_http() {
        assert_settled_update_can_close(true).await;
    }

    #[tokio::test]
    async fn interrupted_failure_cleanup_retains_running_work_for_the_next_waiter() {
        let (_directory, lifecycle, address) = fixture().await;
        let (release, wait) = tokio::sync::oneshot::channel();
        let work = lifecycle
            .tasks
            .try_spawn((), |_| async move {
                let _ = wait.await;
            })
            .unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(10),
                lifecycle.shutdown_after_event_loop()
            )
            .await
            .is_err()
        );
        assert!(!lifecycle.tasks.status().is_idle());
        assert!(lifecycle.release_services_after_exit().is_err());
        assert!(
            !lifecycle
                .retained_services()
                .unwrap()
                .server
                .is_shutdown_settled()
        );
        assert!(!lifecycle.exit_allowed());
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        release.send(()).unwrap();
        work.join().await.unwrap();
        lifecycle.shutdown_after_event_loop().await;
        assert!(
            lifecycle
                .retained_services()
                .unwrap()
                .server
                .is_shutdown_settled()
        );
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }

    #[tokio::test]
    async fn windows_update_process_exit_requires_preparation_and_joins_the_api() {
        let (_directory, lifecycle, address) = fixture().await;
        assert!(lifecycle.prepare_update_process_exit().await.is_err());
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        lifecycle.prepare_update().await.unwrap();
        lifecycle.prepare_update_process_exit().await.unwrap();
        assert!(
            lifecycle
                .retained_services()
                .unwrap()
                .server
                .is_shutdown_settled()
        );
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
        assert!(!lifecycle.exit_allowed());
        lifecycle.finish_update_settled().unwrap();
        assert!(lifecycle.prepare_update_process_exit().await.is_err());
    }

    #[tokio::test]
    async fn event_loop_failure_keeps_unsettled_native_installation_owned_until_notified() {
        let (_directory, lifecycle, address) = fixture().await;
        lifecycle.prepare_update().await.unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(10),
                lifecycle.shutdown_after_event_loop(),
            )
            .await
            .is_err()
        );
        assert!(
            !lifecycle
                .retained_services()
                .unwrap()
                .server
                .is_shutdown_settled()
        );
        assert!(!lifecycle.exit_allowed());
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());
        let cleanup_owner = lifecycle.clone();
        let cleanup = tokio::spawn(async move { cleanup_owner.shutdown_after_event_loop().await });
        tokio::task::yield_now().await;
        assert!(!cleanup.is_finished());
        assert!(lifecycle.release_services_after_exit().is_err());
        lifecycle.finish_update_settled().unwrap();
        tokio::time::timeout(Duration::from_secs(2), cleanup)
            .await
            .unwrap()
            .unwrap();
        assert!(
            lifecycle
                .retained_services()
                .unwrap()
                .server
                .is_shutdown_settled()
        );
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }

    #[tokio::test]
    async fn failed_event_loop_prevents_a_new_native_installation() {
        let (_directory, lifecycle, _) = fixture().await;
        lifecycle.shutdown_after_event_loop().await;
        assert_eq!(
            lifecycle.prepare_update().await,
            Err(SHUTDOWN_INCOMPLETE.into())
        );
        assert!(lifecycle.finish_update_settled().is_err());
    }
}
