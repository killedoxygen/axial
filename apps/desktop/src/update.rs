//! Package effects are owned here; callers can request work but cannot provide
//! a feed, signing key, package path, or installation bytes.

use crate::{lifecycle::DesktopLifecycle, starts::Starts};
use axial_app::{
    launch::session::SessionManager,
    tasks::TaskOwner,
    update::{
        NativeUpdateAdapter, UpdateAttempt, UpdateError, UpdateFuture, UpdateInfo, UpdateService,
    },
};
use base64::{Engine, engine::general_purpose::STANDARD};
use semver::Version;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager, Runtime};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_updater::{RemoteRelease, Update, Updater, UpdaterExt};

const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a repair keeps Axial from being tried again.
const REPAIR_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// A connection that says nothing for this long is gone.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(30);
/// Old computers take a while to unpack the program.
#[cfg(windows)]
const INSTALL_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
const CONFIG_REQUIRED: &str =
    "In-app updates require a supported desktop package and a configured trusted release feed.";
const CHECK_FAILED: &str = "Could not check the trusted update feed. Try again later.";
const DOWNLOAD_FAILED: &str = "The download didn't arrive complete. Check your connection.";
const INSTALL_FAILED: &str = "Axial couldn't be replaced.";
const INTERRUPTED: &str = "The update was interrupted.";

/// Called during native setup, before the main window accepts update commands.
/// Missing release inputs are an explicit unsupported state, never no-update success.
pub fn configure(
    app: &AppHandle,
    service: UpdateService,
    tasks: TaskOwner,
    lifecycle: DesktopLifecycle,
    sessions: SessionManager,
    starts: Starts,
) {
    let result = (|| {
        let adapter = NativeUpdates {
            program: Program::installed(app)?,
            starts,
            tasks,
            lifecycle,
            sessions,
            state: Arc::new(Mutex::new(Packages::default())),
        };
        service
            .attach_adapter(Arc::new(adapter))
            .map_err(|_| CONFIG_REQUIRED)
    })();
    if let Err(reason) = result {
        service.configure(Some(reason));
    }
}

/// Axial didn't open the last times, so its page can't bring the version that may cure
/// it. Installs that one if it is out, and opens Axial again either way.
pub fn repair(context: tauri::Context<tauri::Wry>) -> ! {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let app = app.handle().clone();
            tokio::spawn(async move {
                if let Err(error) = install_newer(&app).await {
                    tracing::warn!(%error, "Axial could not be repaired");
                }
                tauri::process::restart(&app.env());
            });
            Ok(())
        })
        .build(context);
    if let Ok(app) = app {
        std::process::exit(app.run_return(|_, _| {}));
    }
    tauri::process::restart(&tauri::Env::default())
}

async fn install_newer(app: &AppHandle) -> Result<(), UpdateError> {
    let program = Program::installed(app).map_err(|error| UpdateError::Failed(error.into()))?;
    let newer = tokio::time::timeout(REPAIR_CHECK_TIMEOUT, program.newer()).await;
    let Some(update) = newer.map_err(|_| UpdateError::Failed(CHECK_FAILED.into()))?? else {
        return Ok(());
    };
    tell_about_repair(app);
    // Nobody watches the progress of this one.
    let service = UpdateService::new("", "", "");
    service.configure(None);
    let attempt = service.begin_check()?;
    let package = download_verified(update, &service, attempt).await?;
    program.install(package).await
}

/// Its window goes with this process, so it never stands in front of the repaired Axial.
fn tell_about_repair(app: &AppHandle) {
    const TITLE: &str = "Updating Axial";
    const MESSAGE: &str = "Axial didn't open the last times. It's getting a newer version now and opens by itself when that's done.";
    #[cfg(not(target_os = "macos"))]
    app.dialog().message(MESSAGE).title(TITLE).show(|_| {});
    // The system would keep the plugin's window there.
    #[cfg(target_os = "macos")]
    let _ = app.run_on_main_thread(|| {
        let Some(main_thread) = objc2::MainThreadMarker::new() else {
            return;
        };
        let alert = objc2_app_kit::NSAlert::new(main_thread);
        alert.setMessageText(&objc2_foundation::NSString::from_str(TITLE));
        alert.setInformativeText(&objc2_foundation::NSString::from_str(MESSAGE));
        alert.runModal();
    });
}

fn validate_config(config: &tauri_plugin_updater::Config) -> Result<(), &'static str> {
    if config.pubkey.trim().is_empty()
        || config.endpoints.is_empty()
        || config.endpoints.iter().any(|url| {
            url.scheme() != "https" || !url.username().is_empty() || url.password().is_some()
        })
        || config.dangerous_insecure_transport_protocol
        || config.dangerous_accept_invalid_certs
        || config.dangerous_accept_invalid_hostnames
        || config.allow_downgrades
        || !config.require_signed_version
    {
        return Err(CONFIG_REQUIRED);
    }
    // Tauri decodes the public key and validates signatures during download.
    Ok(())
}

pub fn supported_package() -> bool {
    use tauri::utils::{config::BundleType, platform::bundle_type};
    matches!(
        bundle_type(),
        Some(BundleType::App | BundleType::AppImage | BundleType::Nsis | BundleType::Msi)
    )
}

fn updater_target() -> Option<String> {
    tauri_plugin_updater::target().map(|target| format!("axial-{target}"))
}

fn build_updater<R: Runtime>(
    app: &AppHandle<R>,
    target: &str,
) -> tauri_plugin_updater::Result<Updater> {
    app.updater_builder()
        .target(target)
        .timeout(CHECK_TIMEOUT)
        .version_comparator(release_is_newer)
        .configure_client(|client| client.https_only(true).read_timeout(SILENCE_TIMEOUT))
        .build()
}

fn release_is_newer(current: Version, release: RemoteRelease) -> bool {
    let next = release.version;
    let channel_rank = |version: &Version| match version.pre.as_str().split('.').next() {
        Some("alpha") => 1,
        Some("beta") => 2,
        Some("rc") => 3,
        _ => 0,
    };
    (next.major, next.minor, next.patch)
        .cmp(&(current.major, current.minor, current.patch))
        .then_with(|| next.pre.is_empty().cmp(&current.pre.is_empty()))
        .then_with(|| channel_rank(&next).cmp(&channel_rank(&current)))
        .then_with(|| next.pre.cmp(&current.pre))
        .is_gt()
}

#[derive(Default)]
struct Packages {
    release: Option<Update>,
    staged: Option<VerifiedPackage>,
}

/// Only `download_verified` constructs this; its bytes never leave the native owner.
struct VerifiedPackage {
    bytes: Vec<u8>,
}

/// The installed Axial, and what replaces it.
#[derive(Clone)]
struct Program {
    #[cfg(unix)]
    image: Arc<axial_fs::InstalledImage>,
    updater: Arc<Updater>,
    target: String,
}

impl Program {
    fn installed(app: &AppHandle) -> Result<Self, &'static str> {
        if !supported_package() {
            return Err(CONFIG_REQUIRED);
        }
        let value = app
            .config()
            .plugins
            .0
            .get("updater")
            .ok_or(CONFIG_REQUIRED)?;
        let config: tauri_plugin_updater::Config =
            serde_json::from_value(value.clone()).map_err(|_| CONFIG_REQUIRED)?;
        validate_config(&config)?;
        app.plugin(tauri_plugin_updater::Builder::new().build())
            .map_err(|_| CONFIG_REQUIRED)?;
        let target = updater_target().ok_or(CONFIG_REQUIRED)?;
        let updater = build_updater(app, &target).map_err(|_| CONFIG_REQUIRED)?;
        #[cfg(target_os = "linux")]
        let path = std::path::PathBuf::from(app.env().appimage.ok_or(CONFIG_REQUIRED)?);
        #[cfg(target_os = "macos")]
        let path = tauri::process::current_binary(&app.env()).map_err(|_| CONFIG_REQUIRED)?;
        // Tauri reports App for standalone Mac executables as well.
        #[cfg(target_os = "macos")]
        if !path.ends_with("Contents/MacOS/axial-desktop") {
            return Err(CONFIG_REQUIRED);
        }
        #[cfg(unix)]
        let image = axial_fs::InstalledImage::capture(&path).map_err(|_| CONFIG_REQUIRED)?;
        Ok(Self {
            #[cfg(unix)]
            image: Arc::new(image),
            updater: Arc::new(updater),
            target,
        })
    }

    async fn newer(&self) -> Result<Option<Update>, UpdateError> {
        let release = self
            .updater
            .check()
            .await
            .map_err(|_| UpdateError::Failed(CHECK_FAILED.into()))?;
        if let Some(update) = &release {
            validate_release(update, &self.target)?;
        }
        Ok(release)
    }

    /// Puts the package in the place of the program, which goes on running.
    async fn install(self, package: VerifiedPackage) -> Result<(), UpdateError> {
        #[cfg(windows)]
        let result = tokio::spawn(run_installer(package.bytes)).await;
        #[cfg(unix)]
        let result = tokio::task::spawn_blocking(move || {
            #[cfg(target_os = "linux")]
            {
                if !package.bytes.starts_with(b"\x7fELF")
                    || package.bytes.get(8..11) != Some(b"AI\x02")
                {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                self.image.replace_executable(&package.bytes)
            }
            #[cfg(target_os = "macos")]
            self.image.replace_bundle(&package.bytes, valid_bundle)
        })
        .await;
        match result {
            Ok(result) => result.map_err(|_| UpdateError::Failed(INSTALL_FAILED.into())),
            Err(_) => Err(UpdateError::Failed(INTERRUPTED.into())),
        }
    }
}

#[derive(Clone)]
struct NativeUpdates {
    program: Program,
    starts: Starts,
    tasks: TaskOwner,
    lifecycle: DesktopLifecycle,
    sessions: SessionManager,
    state: Arc<Mutex<Packages>>,
}

impl NativeUpdates {
    /// From Play until the game has ended. It has the connection and the disk for itself.
    fn has_game(&self) -> bool {
        let games = self.sessions.snapshots();
        games.iter().any(|game| !game.view_model.terminal)
    }

    async fn game_starts(&self) {
        let mut changes = self.sessions.subscribe_changes();
        while !self.has_game() {
            if changes.changed().await.is_err() {
                std::future::pending().await
            }
        }
    }
}

impl NativeUpdateAdapter for NativeUpdates {
    fn check(&self, service: UpdateService) -> UpdateFuture<UpdateInfo> {
        let native = self.clone();
        Box::pin(async move {
            let attempt = service.begin_check()?;
            let work_service = service.clone();
            let tasks = native.tasks.clone();
            let work = tasks.try_spawn((), move |cancel| async move {
                let guard = AttemptGuard::new(work_service.clone(), attempt);
                let _ = tokio::task::spawn_blocking(move || {
                    native.starts.opened();
                    #[cfg(windows)]
                    remove_replaced_program();
                }).await;
                let result = tokio::select! {
                    result = native.program.newer() => result,
                    _ = cancel.cancelled() => Err(UpdateError::Failed("Update check cancelled during shutdown.".into())),
                };
                let result = result.and_then(|release| {
                    let mut state = native.state.lock().expect("native update state poisoned");
                    let selected = release.as_ref().map(|update| (update.version.as_str(), notes_url(update)));
                    if !work_service.checked(attempt, selected) {
                        return Err(UpdateError::StaleRelease);
                    }
                    state.release = release;
                    work_service.snapshot().info.ok_or(UpdateError::StaleRelease)
                });
                guard.finish(&result);
                result
            });
            match work {
                Ok(work) => work
                    .join()
                    .await
                    .map_err(|_| UpdateError::Failed(INTERRUPTED.into()))?,
                Err(_) => {
                    service.failed(attempt, "Axial is closing, so it can't look for updates.");
                    Err(UpdateError::Busy)
                }
            }
        })
    }

    fn download(&self, service: UpdateService, version: String) -> UpdateFuture<()> {
        let native = self.clone();
        Box::pin(async move {
            if native.has_game() {
                return Err(UpdateError::Busy);
            }
            let (attempt, update) = {
                let state = native.state.lock().expect("native update state poisoned");
                let update = state.release.clone().ok_or(UpdateError::StaleRelease)?;
                if update.version != version {
                    return Err(UpdateError::StaleRelease);
                }
                (service.begin_download(&version)?, update)
            };
            let work_service = service.clone();
            let tasks = native.tasks.clone();
            let work = tasks.try_spawn((), move |cancel| async move {
                let guard = AttemptGuard::new(work_service.clone(), attempt);
                let result = tokio::select! {
                    result = download_verified(update, &work_service, attempt) => result
                        .and_then(|package| retain_stage(&native.state, &work_service, attempt, package)),
                    _ = native.game_starts() => {
                        work_service.postponed(attempt);
                        Ok(())
                    }
                    _ = cancel.cancelled() => Err(UpdateError::Failed("Update download cancelled during shutdown.".into())),
                };
                guard.finish(&result);
            });
            if work.is_err() {
                service.failed(
                    attempt,
                    "Axial is closing, so it can't download the update.",
                );
                return Err(UpdateError::Busy);
            }
            // Dropping this waiter does not cancel TaskOwner's accepted download.
            Ok(())
        })
    }

    fn apply(&self, service: UpdateService) -> UpdateFuture<()> {
        let native = self.clone();
        Box::pin(async move {
            if native.has_game() {
                return Err(UpdateError::Busy);
            }
            let attempt = service.begin_apply()?;
            let guard = AttemptGuard::new(service.clone(), attempt);
            // It goes on when nobody waits for the answer any more.
            let worker = tokio::spawn(async move {
                let installing = native.lifecycle.stay_open().await;
                let package = native
                    .state
                    .lock()
                    .expect("native update state poisoned")
                    .staged
                    .take()
                    .ok_or(UpdateError::NotReady)?;
                let result = native.program.install(package).await;
                drop(installing);
                if result.is_ok() {
                    service.installed(attempt);
                }
                guard.finish(&result);
                result
            });
            worker
                .await
                .map_err(|_| UpdateError::Failed(INTERRUPTED.into()))?
        })
    }
}

/// The installer moves this program aside and puts the new one in its place, so
/// Axial stays open until then. See `platform/installer.nsh`.
#[cfg(windows)]
async fn run_installer(bytes: Vec<u8>) -> std::io::Result<()> {
    let folder = tempfile::Builder::new().prefix("axial-update-").tempdir()?;
    let installer = folder.path().join("axial-setup.exe");
    tokio::fs::write(&installer, bytes).await?;
    let program = std::env::current_exe()?;
    // NSIS wants the folder last and without quotes.
    let mut target = std::ffi::OsString::from("/D=");
    target.push(program.parent().ok_or(std::io::ErrorKind::NotFound)?);
    let installed = tokio::process::Command::new(&installer)
        .args(["/S", "/UPDATE"])
        .raw_arg(target)
        .kill_on_drop(true)
        .status();
    match tokio::time::timeout(INSTALL_TIMEOUT, installed).await?? {
        status if status.success() => Ok(()),
        status => Err(std::io::Error::other(status.to_string())),
    }
}

/// The program an update moved aside ran until Axial opened again.
#[cfg(windows)]
fn remove_replaced_program() {
    if let Ok(program) = std::env::current_exe() {
        let _ = std::fs::remove_file(program.with_extension("old"));
    }
}

#[cfg(target_os = "macos")]
fn valid_bundle(path: &std::path::Path) -> bool {
    use core_foundation::url::CFURL;
    use security_framework::os::macos::code_signing::{Flags, SecStaticCode};
    let Some(url) = CFURL::from_path(path, true) else {
        return false;
    };
    let Ok(requirement) = r#"identifier "com.killedoxygen.axial""#.parse() else {
        return false;
    };
    SecStaticCode::from_path(&url, Flags::NONE)
        .and_then(|code| {
            code.check_validity(
                Flags::NO_NETWORK_ACCESS | Flags::CHECK_NESTED_CODE | Flags::STRICT_VALIDATE,
                &requirement,
            )
        })
        .is_ok()
}

fn validate_release(update: &Update, target: &str) -> Result<(), UpdateError> {
    // Dynamic responses cannot establish the artifact's platform slot.
    let selected = update
        .raw_json
        .get("platforms")
        .and_then(|value| value.get(target));
    if update.target != target
        || selected.and_then(|slot| slot["url"].as_str()) != Some(update.download_url.as_str())
        || selected.and_then(|slot| slot["signature"].as_str()) != Some(&update.signature)
        || update.download_url.scheme() != "https"
        || !update.download_url.username().is_empty()
        || update.download_url.password().is_some()
        || update.signature.trim().is_empty()
        || update.signature.len() > 8192
        || update.raw_json.get("notes_url").is_some_and(|value| {
            value.as_str().is_none_or(|url| {
                !tauri::Url::parse(url).is_ok_and(|url| {
                    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
                })
            })
        })
    {
        return Err(UpdateError::Failed(
            "The release does not contain a signed update for this application and platform."
                .into(),
        ));
    }
    Ok(())
}

/// The trusted static feed supplies this optional extension to retain the
/// existing release-notes entrypoint. Standard Tauri `notes` is text, not a URL.
fn notes_url(update: &Update) -> &str {
    update
        .raw_json
        .get("notes_url")
        .and_then(|value| value.as_str())
        .unwrap_or("")
}

fn retain_stage(
    state: &Mutex<Packages>,
    service: &UpdateService,
    attempt: UpdateAttempt,
    package: VerifiedPackage,
) -> Result<(), UpdateError> {
    let mut state = state.lock().expect("native update state poisoned");
    if !service.staged(attempt) {
        return Err(UpdateError::StaleRelease);
    }
    state.staged = Some(package);
    Ok(())
}

async fn download_verified(
    mut update: Update,
    service: &UpdateService,
    attempt: UpdateAttempt,
) -> Result<VerifiedPackage, UpdateError> {
    update.timeout = Some(DOWNLOAD_TIMEOUT);
    let (limit, mut exceeded) = tokio::sync::mpsc::channel(1);
    let mut received = 0u64;
    let download = update.download(
        |chunk, total| {
            received = received.saturating_add(chunk as u64);
            if received > MAX_PACKAGE_BYTES || total.is_some_and(|total| total > MAX_PACKAGE_BYTES)
            {
                let _ = limit.try_send(());
                return;
            }
            service.progress(attempt, received, total);
        },
        || service.verifying(attempt),
    );
    let result = tokio::select! {
        biased;
        _ = exceeded.recv() => Err(UpdateError::Failed("The update package exceeds the supported size.".into())),
        result = download => result.map_err(|_| UpdateError::Failed(DOWNLOAD_FAILED.into())),
    };
    let bytes = result?;
    if exceeded.try_recv().is_ok() || bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(UpdateError::Failed(
            "The update package exceeds the supported size.".into(),
        ));
    }
    // Tauri authenticates this exact comment and checks its version. Bind the
    // verified bytes to the OS and CPU as well, even if a feed swaps its slots.
    let signature = STANDARD.decode(&update.signature).ok().and_then(|bytes| {
        minisign_verify::Signature::decode(std::str::from_utf8(&bytes).ok()?).ok()
    });
    let version = &update.version;
    let name = match update.target.as_str() {
        "axial-darwin-aarch64" => format!("axial-macos-arm64-{version}.app.tar.gz"),
        "axial-darwin-x86_64" => format!("axial-macos-amd64-{version}.app.tar.gz"),
        "axial-linux-x86_64" => format!("axial-linux-amd64-{version}.AppImage"),
        "axial-windows-x86_64" => format!("axial-windows-amd64-{version}-setup.exe"),
        _ => return Err(UpdateError::Failed(CONFIG_REQUIRED.into())),
    };
    if !signature.is_some_and(|sig| {
        sig.trusted_comment()
            .split_once('\t')
            .is_some_and(|(_, fields)| fields == format!("file:{name}\tversion:{version}"))
    }) {
        return Err(UpdateError::Failed(DOWNLOAD_FAILED.into()));
    }
    Ok(VerifiedPackage { bytes })
}

struct AttemptGuard {
    service: UpdateService,
    attempt: UpdateAttempt,
    finished: bool,
}
impl AttemptGuard {
    fn new(service: UpdateService, attempt: UpdateAttempt) -> Self {
        Self {
            service,
            attempt,
            finished: false,
        }
    }
    fn finish<T>(mut self, result: &Result<T, UpdateError>) {
        if let Err(error) = result {
            self.service.failed(self.attempt, &error.to_string());
        }
        self.finished = true;
    }
}
impl Drop for AttemptGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.service.failed(self.attempt, INTERRUPTED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axial_app::update::UpdatePhase;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Disposable Tauri test key. Only the public half is retained.
    // The bytes below are inert text, not an executable or installable package.
    const PAYLOAD: &[u8] = b"Axial updater fixture only; not an installable package.\n";
    const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDVDNEIyMkU5NkQ0ODQ0NkIKUldSclJFaHQ2U0pMWEdnVmppVGZ2TTNNWi9KV0JqLzJHQm5JNTdUU0pzZW0vTGdvRXBqeUMrcWcK";
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSclJFaHQ2U0pMWExsMjQ5VmpLbVVrYVBjWElRREhVSFkvanhLZG1HRU9WQ0QzTFo4OHlEL255d1VIVk5FZEVxa1RwZ0pZTG02Wm5zYkJJWHd4aDB2SHVUZWFoaE1vTHdZPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3NTMwOTM4CWZpbGU6YXhpYWwtbWFjb3MtYXJtNjQtOS45LjkuYXBwLnRhci5negl2ZXJzaW9uOjkuOS45CnhiRnNTRlFUYWdVVkRHZHFTMzdCZXQzSnJ0V05mT3djSVlSMVJtdGFvWURiUHBCVWQ1eHlrVWF2RGZFUjltSDRWbzVGV3VDSGRBUCtSZmNQRTlWU0NRPT0K";
    const TARGET: &str = "axial-darwin-aarch64";

    struct Fixture {
        _app: tauri::App<tauri::test::MockRuntime>,
        updater: Arc<Updater>,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    async fn fixture(target: &str, version: &str, payload: &[u8], signature: &str) -> Fixture {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let manifest = serde_json::to_vec(&json!({
            "version": version,
            "platforms": { target: { "url": format!("{origin}/artifact"), "signature": signature } }
        }))
        .unwrap();
        let payload = payload.to_vec();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let count = socket.read(&mut chunk).await.unwrap();
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..count]);
                    assert!(request.len() < 16 * 1024);
                }
                let interrupted = request.starts_with(b"GET /interrupted ");
                let body = if interrupted || request.starts_with(b"GET /artifact ") {
                    &payload
                } else {
                    &manifest
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                let sent = if interrupted {
                    body.len() / 2
                } else {
                    body.len()
                };
                socket.write_all(&body[..sent]).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.package_info_mut().version = env!("CARGO_PKG_VERSION").parse().unwrap();
        context.config_mut().plugins.0.insert(
            "updater".into(),
            json!({
                "pubkey": KEY,
                "endpoints": [format!("{origin}/feed")],
                "dangerousInsecureTransportProtocol": true,
                "requireSignedVersion": true
            }),
        );
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let updater = app
            .updater_builder()
            .target(TARGET)
            .timeout(Duration::from_secs(5))
            .version_comparator(release_is_newer)
            .no_proxy()
            .build()
            .unwrap();
        Fixture {
            _app: app,
            updater: Arc::new(updater),
            server,
        }
    }

    #[test]
    fn release_comparison_preserves_channel_precedence() {
        for (current, version, available) in [
            ("0.4.0-dev.5", "0.4.0-alpha.1", true),
            ("0.4.0-alpha.1", "0.4.0-dev.6", false),
            ("0.4.0-beta.1", "0.4.0-alpha.9", false),
            ("0.4.0-alpha.1", "0.4.0-beta.1", true),
            ("0.4.0-beta.1", "0.4.0-rc.1", true),
            ("0.4.0-dev.9", "0.4.0-dev.10", true),
            ("0.4.0-dev.10", "0.4.0-dev.9", false),
            ("0.4.0-rc.1", "0.4.0", true),
            ("0.4.0", "0.4.0-rc.10", false),
            ("0.4.0", "0.4.0", false),
            ("0.4.1-dev.1", "0.4.0", false),
            ("0.4.0", "0.4.1-dev.1", true),
            ("0.4.0-dev.5+build.1", "0.4.0-dev.5+build.2", false),
        ] {
            let release = serde_json::from_value(json!({
                "version": version, "url": "https://example.invalid/package", "signature": SIGNATURE,
            }))
            .unwrap();
            assert_eq!(
                release_is_newer(current.parse().unwrap(), release),
                available,
                "{current} -> {version}"
            );
        }
    }

    async fn lifecycle_fixture() -> (
        tempfile::TempDir,
        DesktopLifecycle,
        TaskOwner,
        SessionManager,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let services = axial_api::start_in_profile(directory.path().join("profile"), None)
            .await
            .unwrap();
        let lifecycle = DesktopLifecycle::new(&services);
        (directory, lifecycle, services.tasks, services.sessions)
    }

    fn download_service(version: &str) -> (UpdateService, UpdateAttempt) {
        let service = UpdateService::new("0.1.0", "fixture", "fixture");
        service.configure(None);
        let check = service.begin_check().unwrap();
        assert!(service.checked(check, Some((version, ""))));
        let attempt = service.begin_download(version).unwrap();
        (service, attempt)
    }

    #[tokio::test]
    async fn interrupted_download_can_retry_and_stage_only_the_complete_signed_bytes() {
        let fixture = fixture(TARGET, "9.9.9", PAYLOAD, SIGNATURE).await;
        let update = fixture.updater.check().await.unwrap().unwrap();
        let (service, first) = download_service("9.9.9");
        let mut interrupted = update.clone();
        interrupted.download_url.set_path("/interrupted");
        let failure = download_verified(interrupted, &service, first).await;
        assert!(failure.is_err());
        AttemptGuard::new(service.clone(), first).finish(&failure);
        assert!(service.snapshot().flow.can_download);
        assert_eq!(service.begin_apply(), Err(UpdateError::NotReady));
        let attempt = service.begin_download("9.9.9").unwrap();
        let package = download_verified(update, &service, attempt).await.unwrap();
        assert_eq!(package.bytes, PAYLOAD);
        let state = Mutex::new(Packages::default());
        retain_stage(&state, &service, attempt, package).unwrap();
        assert_eq!(service.snapshot().flow.phase, UpdatePhase::Ready);
        assert!(state.lock().unwrap().staged.is_some());
        assert!(service.snapshot().flow.can_apply);
        // No test invokes install or requests restart.
    }

    #[tokio::test]
    async fn bad_signature_tampered_bytes_or_relabelled_version_never_create_a_stage() {
        for (version, payload, signature, target) in [
            ("9.9.9", PAYLOAD, "invalid-signature", TARGET),
            ("9.9.9", b"tampered".as_slice(), SIGNATURE, TARGET),
            ("99.0.0", PAYLOAD, SIGNATURE, TARGET),
            ("9.9.9", PAYLOAD, SIGNATURE, "axial-darwin-x86_64"),
        ] {
            let fixture = fixture(TARGET, version, payload, signature).await;
            let mut update = fixture.updater.check().await.unwrap().unwrap();
            update.target = target.into();
            let (service, attempt) = download_service(version);
            let guard = AttemptGuard::new(service.clone(), attempt);
            let result = download_verified(update, &service, attempt).await;
            assert!(result.is_err(), "{version}");
            guard.finish(&result);
            assert_eq!(service.snapshot().flow.phase, UpdatePhase::Failed);
            assert_eq!(service.begin_apply(), Err(UpdateError::NotReady));
        }
    }

    #[tokio::test]
    async fn a_release_for_another_platform_is_not_an_available_update() {
        let fixture = fixture("axial-other-platform", "9.9.9", PAYLOAD, SIGNATURE).await;
        assert!(matches!(
            fixture.updater.check().await,
            Err(tauri_plugin_updater::Error::TargetNotFound(_))
        ));
    }

    #[tokio::test]
    async fn release_notes_preserve_only_a_valid_https_entrypoint() {
        let fixture = fixture(TARGET, "9.9.9", PAYLOAD, SIGNATURE).await;
        let mut update = fixture.updater.check().await.unwrap().unwrap();
        update.download_url = "https://example.invalid/release/package".parse().unwrap();
        assert!(validate_release(&update, TARGET).is_err());
        update.raw_json["platforms"][TARGET]["url"] = json!(update.download_url);
        update.raw_json["platforms"][TARGET]["signature"] = json!("swapped");
        assert!(validate_release(&update, TARGET).is_err());
        update.raw_json["platforms"][TARGET]["signature"] = json!(SIGNATURE);
        assert!(validate_release(&update, TARGET).is_ok());
        assert_eq!(notes_url(&update), "");
        for value in [
            json!("file:///tmp/release"),
            json!("https://user:password@example.invalid/notes"),
            json!(42),
        ] {
            update.raw_json["notes_url"] = value;
            assert!(validate_release(&update, TARGET).is_err());
        }
        update.raw_json["notes_url"] = json!("https://example.invalid/release/notes");
        assert!(validate_release(&update, TARGET).is_ok());
        assert_eq!(notes_url(&update), "https://example.invalid/release/notes");
    }

    #[tokio::test]
    async fn stale_verified_completion_cannot_replace_a_newer_download() {
        let fixture = fixture(TARGET, "9.9.9", PAYLOAD, SIGNATURE).await;
        let update = fixture.updater.check().await.unwrap().unwrap();
        let (service, first) = download_service("9.9.9");
        let package = download_verified(update, &service, first).await.unwrap();
        service.failed(first, "First download cancelled.");
        let second = service.begin_download("9.9.9").unwrap();
        service.progress(second, 1, Some(10));
        let before = service.snapshot();
        let state = Mutex::new(Packages::default());
        assert_eq!(
            retain_stage(&state, &service, first, package),
            Err(UpdateError::StaleRelease)
        );
        assert!(state.lock().unwrap().staged.is_none());
        assert_eq!(service.snapshot(), before);
    }

    #[tokio::test]
    async fn a_refused_installation_does_not_keep_axial_open() {
        let fixture = fixture(TARGET, "9.9.9", PAYLOAD, SIGNATURE).await;
        let update = fixture.updater.check().await.unwrap().unwrap();
        let (service, attempt) = download_service("9.9.9");
        let package = download_verified(update, &service, attempt).await.unwrap();
        // A cancelled domain attempt cannot authorize installation even when
        // the native owner still has successfully verified, inert fixture bytes.
        service.failed(attempt, "The download attempt was cancelled.");
        let (directory, lifecycle, tasks, sessions) = lifecycle_fixture().await;
        let native = NativeUpdates {
            program: Program {
                #[cfg(unix)]
                image: Arc::new(
                    axial_fs::InstalledImage::capture(&std::env::current_exe().unwrap()).unwrap(),
                ),
                updater: fixture.updater.clone(),
                target: TARGET.into(),
            },
            starts: Starts::count(directory.path()),
            tasks,
            lifecycle: lifecycle.clone(),
            sessions,
            state: Arc::new(Mutex::new(Packages {
                staged: Some(package),
                ..Default::default()
            })),
        };
        assert_eq!(native.apply(service).await, Err(UpdateError::NotReady));
        // Axial is not left waiting for it.
        lifecycle.stay_open().await;
    }

    #[test]
    fn release_configuration_never_relaxes_transport_or_version_trust() {
        let trusted = json!({ "pubkey": KEY, "endpoints": ["https://example.invalid/release/latest.json"], "requireSignedVersion": true });
        let config = serde_json::from_value(trusted.clone()).unwrap();
        assert!(validate_config(&config).is_ok());
        for (field, value) in [
            ("requireSignedVersion", json!(false)),
            ("allowDowngrades", json!(true)),
            ("dangerousInsecureTransportProtocol", json!(true)),
            ("dangerousAcceptInvalidCerts", json!(true)),
            ("dangerousAcceptInvalidHostnames", json!(true)),
            ("pubkey", json!("")),
            ("endpoints", json!([])),
        ] {
            let mut invalid = trusted.clone();
            invalid[field] = value;
            let config = serde_json::from_value(invalid).unwrap();
            assert!(validate_config(&config).is_err(), "{field}");
        }
    }
}
