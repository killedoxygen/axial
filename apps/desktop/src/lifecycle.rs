//! Closing Axial: the page saves its edits, no more work begins, and the
//! process ends. The next start goes on with what that cut off, as after a
//! power cut.
use crate::bootstrap::DesktopBootstrap;
use axial_api::{DesktopServices, ServerHandle};
use axial_app::{skins::ProfileMedia, tasks::TaskOwner};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::{Mutex, Notify, OwnedMutexGuard};

/// Asks the page to save the edits that still wait in it.
const SAVE_EDITS_EVENT: &str = "axial:desktop:save-edits";
/// Saving is one write on this computer.
const PAGE_PATIENCE: Duration = Duration::from_secs(1);
/// A skin change that waits still goes to Minecraft first.
const SKIN_PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Close,
    Restart,
    Update,
}

impl Ending {
    fn refusal(self) -> &'static str {
        match self {
            Self::Close => {
                "Close is blocked while installs, launches or other application work are active."
            }
            Self::Restart => {
                "Restart is blocked while installs, launches or other application work are active."
            }
            Self::Update => "Update is blocked while application work is active.",
        }
    }
}

#[derive(Clone)]
pub struct DesktopLifecycle(Arc<Inner>);

struct Inner {
    tasks: TaskOwner,
    server: Arc<ServerHandle>,
    skins: Arc<ProfileMedia>,
    edits_saved: Notify,
    /// Held by whoever ends Axial or replaces its files. Others wait for it.
    turn: Arc<Mutex<()>>,
    may_exit: AtomicBool,
    restarts: AtomicBool,
}

impl DesktopLifecycle {
    pub fn new(services: &DesktopServices) -> Self {
        Self(Arc::new(Inner {
            tasks: services.tasks.clone(),
            server: services.server.clone(),
            skins: services.skins.clone(),
            edits_saved: Notify::new(),
            turn: Arc::default(),
            may_exit: AtomicBool::new(false),
            restarts: AtomicBool::new(false),
        }))
    }

    /// Returns once Axial is not about to end.
    pub async fn stays_open(&self) {
        drop(self.0.turn.lock().await);
    }

    pub fn may_exit(&self) -> bool {
        self.0.may_exit.load(Ordering::Acquire)
    }

    pub fn allow_exit(&self) {
        self.0.may_exit.store(true, Ordering::Release);
    }

    pub fn restarts(&self) -> bool {
        self.0.restarts.load(Ordering::Acquire)
    }

    /// Whether Axial may end while something runs that the player waits for: a
    /// game, an installation, a copy. Nothing else decides this. Without the
    /// refusal, games go on and everything else goes on after the next start.
    fn stop_accepting(&self, ending: Ending) -> Result<(), String> {
        self.0
            .tasks
            .try_close()
            .map_err(|_| ending.refusal().to_string())
    }

    async fn prepare(&self, ending: Ending) -> Result<(), String> {
        // It is new work, so it comes first.
        match tokio::time::timeout(SKIN_PATIENCE, self.0.skins.flush_pending()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "Going on without a pending skin change"),
            Err(_) => tracing::warn!("Going on without a pending skin change"),
        }
        self.stop_accepting(ending)
    }

    /// Everything is over once this returns `Ok`, and the process may end.
    async fn finish(&self, ending: Ending) -> Result<(), String> {
        self.prepare(ending).await?;
        self.stop_server().await;
        self.0
            .restarts
            .store(ending == Ending::Restart, Ordering::Release);
        self.allow_exit();
        Ok(())
    }

    pub async fn stop_server(&self) {
        if self.0.server.shutdown().await.is_err() {
            tracing::warn!("Going on before all work has ended");
        }
    }

    /// Ends the process, or says why it goes on.
    pub async fn end(&self, app: AppHandle, ending: Ending) -> Result<(), String> {
        let lifecycle = self.clone();
        // It goes on when nobody waits for the answer any more.
        let ending = tokio::spawn(async move {
            let turn = lifecycle.0.turn.lock().await;
            lifecycle.save_edits(&app).await;
            lifecycle.finish(ending).await?;
            app.exit(0);
            // Until the process is gone, nobody else begins.
            std::mem::forget(turn);
            Ok(())
        });
        ending
            .await
            .unwrap_or_else(|_| Err("Axial could not close. Try again.".into()))
    }

    /// Ends all work for an update. The page still gets answers, and Axial stays
    /// open until the guard is dropped.
    pub async fn prepare_update(&self) -> Result<OwnedMutexGuard<()>, String> {
        let turn = self.0.turn.clone().lock_owned().await;
        self.prepare(Ending::Update).await?;
        if self.0.server.end_work().await.is_err() {
            tracing::warn!("Going on before all work has ended");
        }
        Ok(turn)
    }

    /// A page that does not answer, such as one that is still loading, has nothing to save.
    async fn save_edits(&self, app: &AppHandle) {
        let saved = self.0.edits_saved.notified();
        tokio::pin!(saved);
        saved.as_mut().enable();
        if app
            .emit_to(crate::window::MAIN_WINDOW, SAVE_EDITS_EVENT, ())
            .is_ok()
        {
            let _ = tokio::time::timeout(PAGE_PATIENCE, saved).await;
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
    lifecycle.0.edits_saved.notify_waiters();
    Ok(())
}

/// Setup callbacks must not return an error: Tauri would panic.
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

#[tauri::command]
pub async fn window_close(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
) -> Result<(), String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    lifecycle.end(app, Ending::Close).await
}

#[tauri::command]
pub async fn app_restart(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
) -> Result<(), String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    lifecycle.end(app, Ending::Restart).await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture() -> (tempfile::TempDir, DesktopServices, DesktopLifecycle) {
        let directory = tempfile::tempdir().unwrap();
        let services = axial_api::start_in_profile(directory.path().join("profile"), None)
            .await
            .unwrap();
        let lifecycle = DesktopLifecycle::new(&services);
        (directory, services, lifecycle)
    }

    async fn answers(services: &DesktopServices) -> bool {
        let url = tauri::Url::parse(&services.server.bootstrap().base_url).unwrap();
        let address = (std::net::Ipv4Addr::LOCALHOST, url.port().unwrap());
        tokio::net::TcpStream::connect(address).await.is_ok()
    }

    #[tokio::test]
    async fn running_work_keeps_axial_open_until_it_has_ended() {
        let (_directory, services, lifecycle) = fixture().await;
        let (done, waiting) = tokio::sync::oneshot::channel::<()>();
        let work = services
            .tasks
            .try_spawn((), |_| async move { waiting.await.unwrap() })
            .unwrap();
        for ending in [Ending::Close, Ending::Restart] {
            let refused = lifecycle.finish(ending).await;
            assert_eq!(refused, Err(ending.refusal().into()));
        }
        assert!(lifecycle.prepare_update().await.is_err());
        assert!(!lifecycle.may_exit() && !lifecycle.restarts());
        assert!(!services.tasks.is_closing() && answers(&services).await);
        done.send(()).unwrap();
        work.join().await.unwrap();
        lifecycle.finish(Ending::Restart).await.unwrap();
        assert!(lifecycle.may_exit() && lifecycle.restarts());
        assert!(services.tasks.is_closing() && !answers(&services).await);
    }

    #[tokio::test]
    async fn an_update_is_not_cut_off_and_axial_can_close_after_it() {
        let (_directory, services, lifecycle) = fixture().await;
        let replacing = lifecycle.prepare_update().await.unwrap();
        assert!(services.tasks.is_closing() && answers(&services).await);
        assert!(lifecycle.0.turn.try_lock().is_err());
        drop(replacing);
        assert!(lifecycle.0.turn.try_lock().is_ok());
        lifecycle.finish(Ending::Close).await.unwrap();
        assert!(lifecycle.may_exit() && !lifecycle.restarts());
    }
}
