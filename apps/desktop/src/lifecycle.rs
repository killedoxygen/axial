//! Closing Axial: the page saves its edits, no more work begins, and the
//! process ends. The next start goes on with what that cut off, as after a
//! power cut.
use crate::bootstrap::DesktopBootstrap;
use axial_api::{DesktopServices, ServerHandle};
use axial_app::skins::ProfileMedia;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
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
}

#[derive(Clone)]
pub struct DesktopLifecycle(Arc<Inner>);

struct Inner {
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
            server: services.server.clone(),
            skins: services.skins.clone(),
            edits_saved: Notify::new(),
            turn: Arc::default(),
            may_exit: AtomicBool::new(false),
            restarts: AtomicBool::new(false),
        }))
    }

    pub fn may_exit(&self) -> bool {
        self.0.may_exit.load(Ordering::Acquire)
    }

    /// Returns once Axial is not about to end.
    pub async fn stays_open(&self) {
        drop(self.0.turn.lock().await);
    }

    pub fn allow_exit(&self) {
        self.0.may_exit.store(true, Ordering::Release);
    }

    pub fn restarts(&self) -> bool {
        self.0.restarts.load(Ordering::Acquire)
    }

    /// A skin change is new work, so it is sent before the rest ends.
    async fn send_skin(&self) {
        match tokio::time::timeout(SKIN_PATIENCE, self.0.skins.flush_pending()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "Going on without a pending skin change"),
            Err(_) => tracing::warn!("Going on without a pending skin change"),
        }
    }

    /// Everything is over once this returns, and the process may end.
    async fn finish(&self, ending: Ending) {
        self.send_skin().await;
        self.stop_server().await;
        self.0
            .restarts
            .store(ending == Ending::Restart, Ordering::Release);
        self.allow_exit();
    }

    pub async fn stop_server(&self) {
        if self.0.server.shutdown().await.is_err() {
            tracing::warn!("Going on before all work has ended");
        }
    }

    /// Ends the process, whatever runs.
    pub async fn end(&self, app: AppHandle, ending: Ending) {
        let lifecycle = self.clone();
        // It goes on when nobody waits for the answer any more.
        let ending = tokio::spawn(async move {
            let turn = lifecycle.0.turn.lock().await;
            lifecycle.save_edits(&app).await;
            // The player is done with Axial, even if work needs a moment to end.
            if let Some(window) = app.get_webview_window(crate::window::MAIN_WINDOW) {
                let _ = window.hide();
            }
            lifecycle.finish(ending).await;
            app.exit(0);
            // Until the process is gone, nobody else begins.
            std::mem::forget(turn);
        });
        let _ = ending.await;
    }

    /// Ends all work for an update. The page still gets answers, and Axial stays
    /// open until the guard is dropped.
    pub async fn prepare_update(&self) -> OwnedMutexGuard<()> {
        let turn = self.0.turn.clone().lock_owned().await;
        self.send_skin().await;
        if self.0.server.end_work().await.is_err() {
            tracing::warn!("Going on before all work has ended");
        }
        turn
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
    lifecycle.end(app, Ending::Close).await;
    Ok(())
}

#[tauri::command]
pub async fn app_restart(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
) -> Result<(), String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    lifecycle.end(app, Ending::Restart).await;
    Ok(())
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
    async fn axial_ends_whatever_runs() {
        let (_directory, services, lifecycle) = fixture().await;
        let work = services
            .tasks
            .try_spawn((), |cancel| async move { cancel.cancelled().await })
            .unwrap();
        lifecycle.finish(Ending::Restart).await;
        work.join().await.unwrap();
        assert!(lifecycle.may_exit() && lifecycle.restarts());
        assert!(services.tasks.is_closing() && !answers(&services).await);
    }

    #[tokio::test]
    async fn an_update_is_not_cut_off_and_axial_can_close_after_it() {
        let (_directory, services, lifecycle) = fixture().await;
        let replacing = lifecycle.prepare_update().await;
        assert!(services.tasks.is_closing() && answers(&services).await);
        assert!(lifecycle.0.turn.try_lock().is_err());
        drop(replacing);
        assert!(lifecycle.0.turn.try_lock().is_ok());
        lifecycle.finish(Ending::Close).await;
        assert!(lifecycle.may_exit() && !lifecycle.restarts());
    }
}
