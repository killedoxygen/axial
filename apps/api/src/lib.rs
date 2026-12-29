//! Composition for the application and its local HTTP API.

#[cfg(test)]
mod fixture;
#[cfg(feature = "embedded-frontend")]
mod frontend;
#[cfg(test)]
mod library_tests;
#[cfg(all(test, unix))]
mod offline_journey_tests;
mod player_programs;
pub mod routes;
pub mod second_start;
pub mod transport;

pub use player_programs::open_link;

use axial_app::{
    accounts::{
        credential_store::CredentialStore, directory::AccountDirectory, session::AuthService,
    },
    catalog::Catalog,
    content::{catalog::ContentService, install::ContentMutations},
    faults::finder::Finder,
    guard::Guard,
    import::ImportService,
    install::queue::InstallQueue,
    instances::{
        create::InstanceService,
        directory::{InstanceDirectories, Registry},
        setup::SetupService,
    },
    launch::{coordinator::LaunchCoordinator, reports::LaunchReportStore, session::SessionManager},
    library::{LibraryId, LibraryLifecycle, OpenError},
    live::Live,
    music::MusicService,
    profile::Profile,
    public::{APPLICATION_ID, ApplicationStatus},
    resources::ResourceService,
    runtime::discovery::RuntimeDiscovery,
    settings::SettingsStore,
    skins::{ProfileMedia, library::SavedSkinLibrary, store::SavedSkinStore},
    tasks::{Exclusions, StillBusy, TaskOwner},
    telemetry::{CollectorConfig, Telemetry, TelemetryEnvironment, TelemetryEvent},
    update::UpdateService,
};
use axum::Router;
use std::{
    io,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{Mutex, watch},
    task::JoinSet,
};
use transport::{ApiTransportBootstrap, LocalApiAuthority};

#[cfg(test)]
use {
    std::{fs, path::Path},
    tokio::task::JoinHandle,
};

/// How long closing waits for running work, and then for the last answers.
const PATIENCE: Duration = Duration::from_secs(3);
/// Another Axial may still be on its way out, or not have its window yet.
const OTHER: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });

#[derive(Debug, PartialEq, Eq)]
pub enum NotStarted {
    /// An open Axial has shown its window instead.
    Shown,
    Failed(String),
}

impl<T: Into<String>> From<T> for NotStarted {
    fn from(reason: T) -> Self {
        Self::Failed(reason.into())
    }
}

/// Explicit shell dependencies. Features receive their own narrow dependencies.
pub struct DesktopServices {
    pub server: Arc<ServerHandle>,
    pub tasks: TaskOwner,
    pub profile_root: PathBuf,
    pub library: LibraryLifecycle,
    pub settings: Arc<SettingsStore>,
    pub accounts: Arc<AccountDirectory>,
    pub auth: Arc<AuthService>,
    pub telemetry: Arc<Telemetry>,
    pub updates: UpdateService,
    pub instances: Arc<InstanceService>,
    pub installs: Arc<InstallQueue>,
    pub sessions: SessionManager,
    pub skins: Arc<ProfileMedia>,
    pub reports: LaunchReportStore,
    pub content_mutations: Arc<ContentMutations>,
    pub import: ImportService,
}

/// Serves the interface, and ends all work when Axial closes.
pub struct ServerHandle {
    authority: LocalApiAuthority,
    tasks: TaskOwner,
    installs: Arc<InstallQueue>,
    stop: watch::Sender<bool>,
    serving: watch::Receiver<()>,
    /// The local API and telemetry.
    workers: Mutex<JoinSet<()>>,
}

impl ServerHandle {
    pub fn bootstrap(&self) -> ApiTransportBootstrap {
        self.authority.bootstrap()
    }

    /// Returns once the local API has stopped.
    pub async fn wait(&self) {
        let mut serving = self.serving.clone();
        while serving.changed().await.is_ok() {}
    }

    /// Ends all work. What takes too long is cut off by the end of the process,
    /// and the next start goes on from there, as after a power cut.
    pub async fn end_work(&self) -> Result<(), StillBusy> {
        self.tasks.shutdown(PATIENCE).await
    }

    /// Ends all work, then the local API.
    pub async fn shutdown(&self) -> Result<(), StillBusy> {
        let ended = self.end_work().await;
        self.stop.send_replace(true);
        let installs = self.installs.clone();
        let _ = tokio::time::timeout(PATIENCE, async {
            // The next start removes what is left of them.
            let _ = tokio::task::spawn_blocking(move || installs.settle_retained_natives()).await;
            let mut workers = self.workers.lock().await;
            while workers.join_next().await.is_some() {}
        })
        .await;
        ended
    }
}

/// `discord` says whether the shell can show Discord activity.
pub async fn start_desktop(
    extra_origin: Option<&str>,
    discord: bool,
) -> Result<DesktopServices, NotStarted> {
    start_profile(
        configured_profile("desktop")?,
        extra_origin,
        true,
        discord,
        configured_telemetry(),
    )
    .await
}

pub async fn start_browser(extra_origin: Option<&str>) -> Result<DesktopServices, NotStarted> {
    start_profile(
        configured_profile("api")?,
        extra_origin,
        false,
        false,
        configured_telemetry(),
    )
    .await
}

fn configured_profile(entrypoint: &str) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("AXIAL_PROFILE") {
        return Ok(path.into());
    }
    let data = dirs::data_local_dir().ok_or("The application data directory is unavailable.")?;
    Ok(data.join(profile_name(entrypoint, cfg!(debug_assertions))))
}

fn profile_name(entrypoint: &str, development: bool) -> String {
    if development {
        format!("{APPLICATION_ID}.dev-{entrypoint}")
    } else {
        APPLICATION_ID.into()
    }
}

fn configured_telemetry() -> Option<CollectorConfig> {
    let key = option_env!("AXIAL_TELEMETRY_API_KEY")?;
    let environment = std::env::var("AXIAL_TELEMETRY_ENVIRONMENT")
        .ok()
        .and_then(|label| TelemetryEnvironment::from_label(&label))
        .unwrap_or(if cfg!(debug_assertions) {
            TelemetryEnvironment::Development
        } else {
            TelemetryEnvironment::Production
        });
    match std::env::var("AXIAL_TELEMETRY_HOST") {
        Ok(host) => CollectorConfig::new(key, &host, environment).ok(),
        Err(std::env::VarError::NotPresent) => CollectorConfig::posthog(key, environment).ok(),
        Err(std::env::VarError::NotUnicode(_)) => None,
    }
}

/// Explicit profile injection keeps browser, desktop, and acceptance tests on
/// the same composition without reading process-global configuration.
pub async fn start_in_profile(
    profile_root: PathBuf,
    extra_origin: Option<&str>,
) -> Result<DesktopServices, NotStarted> {
    start_profile(profile_root, extra_origin, false, false, None).await
}

async fn start_profile(
    profile_root: PathBuf,
    extra_origin: Option<&str>,
    native_login: bool,
    discord: bool,
    collector: Option<CollectorConfig>,
) -> Result<DesktopServices, NotStarted> {
    let telemetry = Arc::new(Telemetry::new(collector));
    let result = start_profile_inner(
        profile_root,
        extra_origin,
        native_login,
        discord,
        telemetry.clone(),
        #[cfg(test)]
        TestInputs::default(),
    )
    .await;
    if matches!(result, Err(NotStarted::Failed(_))) && telemetry.report_startup_failure() {
        telemetry.flush_once().await;
    }
    result
}

/// Test-only provider endpoints; credentials stay in memory under the app's task owner.
#[cfg(test)]
#[derive(Default)]
struct TestInputs {
    endpoints: Option<axial_minecraft::download::InstallTestEndpoints>,
    content: Option<String>,
}

#[cfg(test)]
async fn start_profile_for_test(
    profile_root: PathBuf,
    inputs: TestInputs,
) -> Result<DesktopServices, NotStarted> {
    start_profile_inner(
        profile_root,
        None,
        false,
        false,
        Arc::new(Telemetry::new(None)),
        inputs,
    )
    .await
}

#[cfg(test)]
async fn start_profile_with_test_endpoints(
    profile_root: PathBuf,
    endpoints: axial_minecraft::download::InstallTestEndpoints,
) -> Result<DesktopServices, NotStarted> {
    let endpoints = Some(endpoints);
    start_profile_for_test(
        profile_root,
        TestInputs {
            endpoints,
            ..TestInputs::default()
        },
    )
    .await
}

fn open_library(profile: &Profile) -> Result<LibraryLifecycle, NotStarted> {
    let id = LibraryId::parse(&profile.id().to_string())
        .map_err(|_| "The profile identity is invalid.")?;
    let since = Instant::now();
    loop {
        match LibraryLifecycle::open_with_id(profile.root(), id) {
            Err(OpenError::InUse) if since.elapsed() < OTHER => {
                if second_start::ask(profile.root()) {
                    return Err(NotStarted::Shown);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            opened => return opened.map_err(|error| error.to_string().into()),
        }
    }
}

async fn start_profile_inner(
    profile_root: PathBuf,
    extra_origin: Option<&str>,
    native_login: bool,
    discord: bool,
    telemetry: Arc<Telemetry>,
    #[cfg(test)] inputs: TestInputs,
) -> Result<DesktopServices, NotStarted> {
    #[cfg(test)]
    let TestInputs {
        endpoints: test_endpoints,
        content: content_base_url,
        ..
    } = inputs;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| "Could not bind the local API.".to_string())?;
    let authority = LocalApiAuthority::new(
        listener
            .local_addr()
            .map_err(|_| "Local API address is unavailable.")?,
        extra_origin,
    )?;
    let telemetry_for_init = telemetry.clone();
    let (
        profile,
        library,
        metadata,
        settings,
        accounts,
        warnings,
        consent,
        identity,
        inspector_override,
        checkpoints,
    ) = tokio::task::spawn_blocking(move || {
        let profile = Profile::admit(&profile_root)?;
        let library = open_library(&profile)?;
        #[cfg(debug_assertions)]
        profile.finish_reset().map_err(|error| error.to_string())?;
        profile.bind(&library)?;
        let axial_app::rescue::Records {
            metadata,
            settings,
            accounts,
            warnings,
        } = axial_app::rescue::open(&profile, &library, telemetry_for_init.export_configured())?;
        let consent = settings
            .current()
            .map_err(|error| error.to_string())?
            .telemetry_enabled;
        let identity = settings
            .telemetry_identity()
            .map_err(|error| error.to_string())?;
        let inspector_override = settings
            .list_flags()
            .map_err(|error| error.to_string())?
            .flags
            .iter()
            .any(|flag| {
                flag.key == axial_app::settings::STATE_INSPECTOR_FLAG
                    && flag.enabled != flag.default_enabled
            });
        let checkpoints = axial_app::install::checkpoints::open(&profile, library.clone());
        Ok::<_, NotStarted>((
            profile,
            library,
            metadata,
            settings,
            accounts,
            warnings,
            consent,
            identity,
            inspector_override,
            checkpoints,
        ))
    })
    .await
    .map_err(|_| "Profile initialization was interrupted.".to_string())??;
    // Recovery can commit real feature outcomes. It must observe the persisted
    // consent and identity loaded above, never the default startup state.
    telemetry
        .consent_change()
        .await
        .publish(consent, identity.as_deref());
    let tasks = TaskOwner::new(64);
    #[cfg(not(test))]
    let credentials = Arc::new(CredentialStore::with_task_owner(
        profile.id(),
        tasks.clone(),
    ));
    #[cfg(test)]
    let credentials = Arc::new(CredentialStore::isolated_with_task_owner(tasks.clone()));
    let auth = Arc::new(AuthService::new(
        accounts.clone(),
        credentials,
        tasks.clone(),
    ));
    let (
        instances,
        installs,
        runtimes,
        skins,
        reports,
        sessions,
        launch,
        finder,
        setup,
        import,
        content_mutations,
        content_routes,
        resources,
        music,
    ) = {
        let library = library.clone();
        let tasks = tasks.clone();
        let settings = settings.clone();
        let accounts = accounts.clone();
        let auth = auth.clone();
        let telemetry = telemetry.clone();
        let music_folder = profile.root().join("music");
        tokio::task::spawn_blocking(move || {
            let exclusions = Exclusions::default();
            let directories = InstanceDirectories::new(
                Registry::new(metadata.clone()),
                library.clone(),
                exclusions.clone(),
            );
            let reports =
                LaunchReportStore::new(metadata.clone()).map_err(|error| error.to_string())?;
            let sessions = SessionManager::new(tasks.clone(), metadata.clone())
                .map_err(|error| error.to_string())?;
            sessions
                .take_back(&directories)
                .map_err(|error| error.to_string())?;
            let runtime_cache = library
                .runtime_cache()
                .map_err(|error| error.to_string())?
                .with_checkpoints(checkpoints);
            let instances = Arc::new(
                InstanceService::new(directories.clone(), tasks.clone())
                    .with_telemetry(telemetry.clone()),
            );
            let runtimes = RuntimeDiscovery::new(runtime_cache.clone(), tasks.clone());
            #[cfg(test)]
            let runtimes = match test_endpoints.as_ref() {
                Some(endpoints) => runtimes.with_test_endpoints(endpoints.clone()),
                None => runtimes,
            };
            let installs = InstallQueue::new(
                metadata.clone(),
                library.clone(),
                exclusions,
                tasks.clone(),
                runtime_cache,
            )
            .map_err(|error| error.to_string())?
            .with_telemetry(telemetry.clone());
            #[cfg(test)]
            let installs = match test_endpoints {
                Some(endpoints) => installs.with_test_endpoints(endpoints),
                None => installs,
            };
            let catalog = Arc::new(Catalog::default());
            let content = ContentService::default();
            #[cfg(test)]
            let content = content_base_url.map_or(content, |url| ContentService::at(&url));
            let content = Arc::new(content);
            let content_mutations =
                Arc::new(ContentMutations::new(directories.clone(), tasks.clone()));
            let installs =
                Arc::new(installs.with_content(content.clone(), content_mutations.clone()));
            let resources = Arc::new(ResourceService::new(
                directories.clone(),
                content_mutations.as_ref().clone(),
                tasks.clone(),
            ));
            let music = Arc::new(MusicService::new(music_folder, tasks.clone()));
            let content_routes = Arc::new(routes::content::ContentRoutes {
                service: content.as_ref().clone(),
                mutations: content_mutations.as_ref().clone(),
                queue: installs.clone(),
            });
            let root_pin = library.admit().map_err(|error| error.to_string())?;
            let skin_library = Arc::new(SavedSkinLibrary::new(
                SavedSkinStore::new(metadata.clone()),
                root_pin.clone(),
            ));
            let skins = ProfileMedia::new(
                skin_library,
                accounts.clone(),
                auth.clone(),
                tasks.clone(),
                root_pin,
            )
            .map_err(|error| error.to_string())?;
            let guard = Guard::new(metadata.clone(), content.as_ref().clone());
            let launch = Arc::new(
                LaunchCoordinator::new(
                    directories.clone(),
                    accounts.clone(),
                    settings.clone(),
                    installs.as_ref().clone(),
                    runtimes.clone(),
                    auth.clone(),
                    skins.clone(),
                    sessions.clone(),
                    tasks.clone(),
                )
                .with_guard(guard.clone())
                .with_telemetry(telemetry.clone()),
            );
            let finder = Finder::new(
                directories,
                launch.as_ref().clone(),
                installs.as_ref().clone(),
                content.as_ref().clone(),
                content_mutations.as_ref().clone(),
                sessions.clone(),
                metadata,
                tasks,
            );
            let setup = Arc::new(
                SetupService::new(
                    instances.clone(),
                    catalog,
                    installs.clone(),
                    settings.clone(),
                )
                .with_content(content.clone(), content_mutations.clone()),
            );
            let import = ImportService::new(instances.clone(), setup.clone(), content, guard);
            Ok::<_, String>((
                instances,
                installs,
                runtimes,
                skins,
                reports,
                sessions,
                launch,
                finder,
                setup,
                import,
                content_mutations,
                content_routes,
                resources,
                music,
            ))
        })
        .await
        .map_err(|_| "Feature initialization was interrupted.")??
    };
    let settings_service = axial_app::settings::SettingsService::new(
        settings.clone(),
        accounts.clone(),
        telemetry.clone(),
        tasks.clone(),
    )
    .map_err(|error| error.to_string())?;
    let leaving = library.clone();
    if !matches!(
        tokio::task::spawn_blocking(move || leaving.finish_removals()).await,
        Ok(Ok(()))
    ) {
        tracing::warn!("some deleted folders are still in use; the next start removes them");
    }
    if instances.recover_pending().await.is_err() {
        tracing::warn!(
            "instance startup settlement remains unresolved; affected instances stay unavailable"
        );
    }
    if installs.recover_interrupted().await.is_err() {
        tracing::warn!(
            "installation startup settlement remains unresolved; affected versions stay unavailable"
        );
    }
    if content_mutations.recover_interrupted().await.is_err() {
        tracing::warn!(
            "interrupted content changes could not all be settled; affected instances stay unavailable"
        );
    }
    let recovering = installs.clone();
    if !matches!(
        tokio::task::spawn_blocking(move || recovering.recover_native_directories()).await,
        Ok(Ok(_))
    ) {
        tracing::warn!("leftover native libraries could not all be settled; they stay preserved");
    }
    let updates = UpdateService::new(
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    let (stop, receiver) = watch::channel(false);
    let live = Live {
        installs: installs.clone(),
        setup: setup.clone(),
        sessions: sessions.clone(),
        finder: finder.clone(),
        skins: skins.clone(),
        updates: updates.clone(),
        import: import.clone(),
        accounts: accounts.clone(),
    };
    let router = Router::new()
        .merge(routes::status_router(ApplicationStatus {
            version: env!("CARGO_PKG_VERSION"),
            dev_mode: cfg!(debug_assertions),
            discord,
            telemetry: telemetry.export_configured(),
            warnings,
        }))
        .merge(routes::events::router(live, receiver.clone()))
        .merge(routes::settings::router(settings_service))
        .merge(routes::accounts::router(auth.clone(), native_login))
        .merge(routes::telemetry::router(telemetry.clone()))
        .merge(routes::update::router(updates.clone()))
        .merge(routes::instances::router(
            instances.clone(),
            setup.clone(),
            sessions.clone(),
        ))
        .merge(routes::install::router(installs.clone(), setup.clone()))
        .merge(routes::import::router(import.clone()))
        .merge(routes::java::router(runtimes))
        .merge(routes::launch::router(
            launch.as_ref().clone(),
            sessions.clone(),
        ))
        .merge(routes::launch::reports_router(reports.clone()))
        .merge(routes::faults::router(finder.clone(), resources.clone()))
        .merge(routes::skin::router(skins.clone()))
        .merge(routes::content::router(content_routes))
        .merge(routes::resources::router(resources.clone()))
        .merge(routes::resources::folders_router(instances.clone()))
        .merge(routes::system::router())
        .merge(routes::music::router(music.clone()));
    let router = transport::protected_router(router, authority.clone());
    #[cfg(feature = "embedded-frontend")]
    let router = if native_login {
        router
    } else {
        frontend::router(router)
    };
    finder.follow_games();
    launch.prepare_ahead();
    axial_app::telemetry::install_panic_capture(&telemetry);
    telemetry.emit(TelemetryEvent::AppStarted {
        state_inspector: inspector_override,
    });
    let mut workers = JoinSet::new();
    let (serves, serving) = watch::channel(());
    workers.spawn(telemetry.clone().run(receiver.clone()));
    let serving_telemetry = telemetry.clone();
    workers.spawn(async move {
        if let Err(error) = serve(listener, router, receiver).await {
            tracing::error!(%error, "The local API stopped.");
            if serving_telemetry.report_startup_failure() {
                serving_telemetry.flush_once().await;
            }
        }
        drop(serves);
    });
    let server = Arc::new(ServerHandle {
        authority,
        tasks: tasks.clone(),
        installs: installs.clone(),
        stop,
        serving,
        workers: Mutex::new(workers),
    });
    installs.resume_queued();
    setup.resume_interrupted();
    Ok(DesktopServices {
        server,
        tasks,
        profile_root: profile.root().to_owned(),
        library,
        settings,
        accounts,
        auth,
        telemetry,
        updates,
        instances,
        installs,
        sessions,
        skins,
        reports,
        content_mutations,
        import,
    })
}

async fn serve(
    listener: TcpListener,
    router: Router,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    use hyper_util::{
        rt::{TokioExecutor, TokioIo},
        server::conn::auto::Builder,
        service::TowerToHyperService,
    };
    let mut connections = JoinSet::new();
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            biased;
            _ = shutdown.changed() => break,
            Some(result) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = result {
                    tracing::debug!(
                        stage = "http_connection_task",
                        panicked = error.is_panic(),
                        cancelled = error.is_cancelled(),
                        "Local API connection task stopped."
                    );
                }
            },
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                if !peer.ip().is_loopback() { continue; }
                if connections.len() >= 128 {
                    tracing::debug!(
                        stage = "http_connection_limit",
                        active_connections = connections.len(),
                        "Local API connection admission refused."
                    );
                    continue;
                }
                let service = TowerToHyperService::new(router.clone());
                let mut stopped = shutdown.clone();
                connections.spawn(async move {
                    let builder = Builder::new(TokioExecutor::new());
                    let connection = builder.serve_connection_with_upgrades(TokioIo::new(stream), service);
                    tokio::pin!(connection);
                    if !*stopped.borrow() {
                        tokio::select! {
                            result = &mut connection => {
                                if let Err(error) = result {
                                    let source: &(dyn std::error::Error + 'static) = error.as_ref();
                                    let io_error = std::iter::successors(Some(source), |error| error.source())
                                        .take(8)
                                        .find_map(|error| error.downcast_ref::<io::Error>());
                                    tracing::debug!(
                                        stage = "http_connection",
                                        io_error_kind = ?io_error.map(io::Error::kind),
                                        native_code = ?io_error.and_then(io::Error::raw_os_error),
                                        "Local API connection ended with an error."
                                    );
                                }
                                return;
                            },
                            _ = stopped.changed() => {},
                        }
                    }
                    connection.as_mut().graceful_shutdown();
                    // Domain effects are already settled. Only transport I/O
                    // may be dropped at this deadline, including idle SSE.
                    let _ = tokio::time::timeout(PATIENCE, &mut connection).await;
                });
            }
        }
    }
    drop(listener);
    while connections.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
fn new_profile(requested: &Path) -> PathBuf {
    let profile = Profile::admit(requested).unwrap();
    profile.bind(&open_library(&profile).unwrap()).unwrap();
    profile.root().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_profiles_are_independent_of_each_other_and_the_release() {
        for entrypoint in ["api", "desktop"] {
            assert_eq!(profile_name(entrypoint, false), APPLICATION_ID);
            assert_ne!(profile_name(entrypoint, true), APPLICATION_ID);
        }
        assert_ne!(profile_name("api", true), profile_name("desktop", true));
    }

    #[tokio::test]
    async fn loopback_server_authenticates_real_settings_and_reopens_profile() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("replacement");
        let services = start_in_profile(root.clone(), Some("http://localhost:1420"))
            .await
            .unwrap();
        let bootstrap = services.server.bootstrap();
        let client = reqwest::Client::new();
        let url = format!("{}/api/v1/config", bootstrap.base_url);
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            reqwest::StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .get(&url)
                .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
                .header("origin", "http://localhost:1421")
                .send()
                .await
                .unwrap()
                .status(),
            reqwest::StatusCode::FORBIDDEN
        );
        let settings: serde_json::Value = client
            .get(&url)
            .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(settings["revision"], 0);
        let updated: serde_json::Value = client
            .put(&url)
            .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
            .json(&serde_json::json!({"music_track": 1}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(updated["revision"], 1);
        assert_eq!(updated["music_track"], 1);
        let account: serde_json::Value = client
            .post(format!("{}/api/v1/accounts/offline", bootstrap.base_url))
            .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
            .json(&serde_json::json!({"username":"FixturePlayer", "expected_selection_revision":0}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(account["status"], "account_created");
        assert_eq!(account["selection_revision"], 1);
        services.server.shutdown().await.unwrap();
        assert!(client.get(&url).send().await.is_err());
        drop(services);
        let reopened = start_in_profile(root, None).await.unwrap();
        assert_ne!(bootstrap.capability, reopened.server.bootstrap().capability);
        assert_eq!(reopened.settings.current().unwrap().revision, 1);
        assert_eq!(reopened.settings.current().unwrap().music_track, 1);
        assert_eq!(
            reopened.accounts.capture_selected().unwrap().display_name(),
            "FixturePlayer"
        );
        reopened.server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn axial_waits_for_the_one_before_to_leave() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("profile");
        let before = start_in_profile(root.clone(), None).await.unwrap();
        let (next, ()) = tokio::join!(start_in_profile(root, None), async {
            before.server.shutdown().await.unwrap();
            drop(before);
        });
        next.unwrap();
    }

    #[tokio::test]
    async fn a_second_start_ends_quietly_only_if_the_open_axial_shows_its_window() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("profile");
        let open = start_in_profile(root.clone(), None).await.unwrap();
        for hangs in [false, true] {
            let profile = root.clone();
            let listening = tokio::spawn(async move {
                let show = || async move {
                    if hangs {
                        std::future::pending::<()>().await;
                    }
                    true
                };
                second_start::listen(&profile, show).await
            });
            match start_in_profile(root.clone(), None).await {
                Err(NotStarted::Shown) => assert!(!hangs),
                Err(NotStarted::Failed(reason)) => {
                    assert!(hangs && reason.contains("already open"))
                }
                Ok(_) => panic!("the profile was open twice"),
            }
            listening.abort();
        }
        open.server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn lingering_stream_cannot_block_http_shutdown_forever() {
        use axum::{
            response::{Sse, sse::Event},
            routing::get,
        };
        use std::convert::Infallible;
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().route(
            "/stream",
            get(|| async {
                Sse::new(futures_util::stream::pending::<Result<Event, Infallible>>())
            }),
        );
        let (shutdown, receiver) = watch::channel(false);
        let serving = tokio::spawn(serve(listener, router, receiver));
        let _stream = reqwest::Client::new()
            .get(format!("http://{address}/stream"))
            .send()
            .await
            .unwrap();
        shutdown.send_replace(true);
        tokio::time::timeout(PATIENCE + Duration::from_secs(2), serving)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    async fn telemetry_collector() -> (
        String,
        tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
        watch::Sender<bool>,
        JoinHandle<io::Result<()>>,
    ) {
        use axum::{Json, extract::State, http::StatusCode, routing::post};
        async fn collect(
            State(batches): State<tokio::sync::mpsc::UnboundedSender<serde_json::Value>>,
            Json(batch): Json<serde_json::Value>,
        ) -> StatusCode {
            batches.send(batch).unwrap();
            StatusCode::NO_CONTENT
        }
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let (batches, received) = tokio::sync::mpsc::unbounded_channel();
        let (stop, stopped) = watch::channel(false);
        let collecting = tokio::spawn(serve(
            listener,
            Router::new()
                .route("/batch/", post(collect))
                .with_state(batches),
            stopped,
        ));
        (host, received, stop, collecting)
    }

    #[tokio::test]
    async fn configured_telemetry_restores_consent_and_joins_final_flush() {
        let (host, mut received, stop, collecting) = telemetry_collector().await;
        let collector = || {
            Some(
                CollectorConfig::new("phc_fixture_key", &host, TelemetryEnvironment::Test).unwrap(),
            )
        };
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("replacement");
        let services = start_profile(root.clone(), None, false, false, collector())
            .await
            .unwrap();
        assert!(!services.telemetry.report_startup_failure());
        let bootstrap = services.server.bootstrap();
        reqwest::Client::new()
            .put(format!("{}/api/v1/config", bootstrap.base_url))
            .header(transport::CAPABILITY_HEADER, bootstrap.capability)
            .json(&serde_json::json!({"telemetry_enabled":true}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let identity = services.settings.telemetry_identity().unwrap().unwrap();
        assert!(services.telemetry.report_startup_failure());
        assert!(!services.telemetry.report_startup_failure());
        services.server.shutdown().await.unwrap();
        drop(services);
        let first_batches: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        // The initial launch occurred without consent. The reopened launch
        // must observe persisted consent before publishing its startup event.
        let reopened = start_profile(root, None, false, false, collector())
            .await
            .unwrap();
        assert_eq!(
            reopened.settings.telemetry_identity().unwrap().as_deref(),
            Some(identity.as_str())
        );
        assert!(reopened.telemetry.report_startup_failure());
        assert!(!reopened.telemetry.report_startup_failure());
        reopened.server.shutdown().await.unwrap();
        let reopened_batches: Vec<_> = std::iter::from_fn(|| received.try_recv().ok()).collect();
        stop.send_replace(true);
        collecting.await.unwrap().unwrap();
        for batches in [&first_batches, &reopened_batches] {
            let failures: Vec<_> = batches
                .iter()
                .flat_map(|batch| batch["batch"].as_array().unwrap())
                .filter(|event| event["properties"]["$exception_fingerprint"] == "startup_failed")
                .collect();
            assert_eq!(failures.len(), 1);
            assert_eq!(failures[0]["properties"]["distinct_id"], identity);
        }
        assert!(
            reopened_batches
                .iter()
                .flat_map(|batch| batch["batch"].as_array().unwrap())
                .any(|event| event["event"] == "app_started")
        );
    }

    #[tokio::test]
    async fn saved_skin_media_ticket_reads_real_png_and_cannot_read_config() {
        let temporary = tempfile::tempdir().unwrap();
        let services = start_in_profile(temporary.path().join("replacement"), None)
            .await
            .unwrap();
        let bootstrap = services.server.bootstrap();
        let client = reqwest::Client::new();
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 64, 64);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[24, 96, 160, 255].repeat(64 * 64))
                .unwrap();
        }
        let saved: serde_json::Value = client
            .post(format!("{}/api/v1/skins?name=Fixture", bootstrap.base_url))
            .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
            .header("content-type", "image/png")
            .body(png)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let key = saved["texture_key"].as_str().unwrap();
        let ticket: serde_json::Value = client
            .post(format!("{}/api/v1/transport/tickets", bootstrap.base_url))
            .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
            .json(&serde_json::json!({"audience":"media"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let grant = ticket["ticket"].as_str().unwrap();
        let file = client
            .get(format!(
                "{}/api/v1/skins/{key}/file?axial_ticket={grant}",
                bootstrap.base_url
            ))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(file.headers()["content-type"], "image/png");
        assert!(
            file.bytes()
                .await
                .unwrap()
                .starts_with(b"\x89PNG\r\n\x1a\n")
        );
        assert_eq!(
            client
                .get(format!(
                    "{}/api/v1/config?axial_ticket={grant}",
                    bootstrap.base_url
                ))
                .send()
                .await
                .unwrap()
                .status(),
            reqwest::StatusCode::UNAUTHORIZED
        );
        services.server.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn the_event_stream_uses_a_one_use_ticket_and_closes_on_shutdown() {
        let temporary = tempfile::tempdir().unwrap();
        let services = start_in_profile(
            temporary.path().join("replacement"),
            Some("http://localhost:1420"),
        )
        .await
        .unwrap();
        let bootstrap = services.server.bootstrap();
        let client = reqwest::Client::new();
        let browser_bootstrap: serde_json::Value = client
            .post(format!("{}/api/v1/transport/bootstrap", bootstrap.base_url))
            .header("origin", "http://localhost:1420")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(browser_bootstrap["capability"], bootstrap.capability);
        let ticket: serde_json::Value = client
            .post(format!("{}/api/v1/transport/tickets", bootstrap.base_url))
            .header(transport::CAPABILITY_HEADER, &bootstrap.capability)
            .json(&serde_json::json!({"audience":"stream","target":"/api/v1/events"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let url = format!(
            "{}/api/v1/events?axial_ticket={}",
            bootstrap.base_url,
            ticket["ticket"].as_str().unwrap()
        );
        let mut stream = client
            .get(&url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(stream.headers()["content-type"], "text/event-stream");
        let mut initial = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !initial.windows(2).any(|window| window == b"\n\n") {
                initial.extend_from_slice(&stream.chunk().await.unwrap().unwrap());
            }
        })
        .await
        .unwrap();
        let initial = String::from_utf8(initial).unwrap();
        assert!(initial.starts_with("data:"), "{initial}");
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            reqwest::StatusCode::UNAUTHORIZED
        );
        services.server.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while stream.chunk().await.unwrap().is_some() {}
        })
        .await
        .unwrap();
    }
}
