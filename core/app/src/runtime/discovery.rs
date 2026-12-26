//! Runtime selection retains verified executable and managed-component evidence.
//!
//! A managed runtime's complete tree proof and its Java probe are established
//! once per exact build: one owned, single-flight task per component verifies
//! the tree and asks Java only when its build is new. Both are remembered across
//! restarts.

use super::model::{JavaDiscoveryError, JavaRequirement, JavaRuntimesResponse};
use crate::tasks::{CancellationToken, TaskOwner};
use axial_minecraft::fetch::FetchError;
use axial_minecraft::runtime::{JavaAnswers, RuntimeSourceFailureKind};
use axial_minecraft::{
    DownloadError, JavaProbeReceipt, JavaVersion, ManagedRuntimeCache, ManagedRuntimeComponent,
    ManagedRuntimeLaunchReceipt, probe_java,
};
use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone)]
pub struct RuntimeDiscovery {
    cache: ManagedRuntimeCache,
    tasks: TaskOwner,
    probe_options: Vec<String>,
    /// One slot per known managed component; bounded by that vocabulary.
    proven: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<ProvenProbe>>>>>>,
    #[cfg(any(test, feature = "test-support"))]
    test_endpoints: Option<axial_minecraft::download::InstallTestEndpoints>,
    #[cfg(test)]
    pub(crate) probes: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    probe_timeout: Option<std::time::Duration>,
}

/// A successful probe of one exact verified managed build.
#[derive(Clone)]
struct ProvenProbe {
    build: [u8; 32],
    probe: JavaProbeReceipt,
    /// For how many sets of options the answers are stored.
    stored: Option<usize>,
}

#[derive(Clone)]
pub(crate) struct SelectedRuntime {
    pub probe: JavaProbeReceipt,
    pub managed: Option<ManagedRuntimeLaunchReceipt>,
}

impl SelectedRuntime {
    fn check(&self, requirement: &JavaRequirement) -> Result<(), JavaDiscoveryError> {
        requirement
            .validate(self.probe.info(), self.probe.architecture())
            .map_err(JavaDiscoveryError::from)
    }
}

impl RuntimeDiscovery {
    pub fn new(cache: ManagedRuntimeCache, tasks: TaskOwner) -> Self {
        Self {
            cache,
            tasks,
            proven: Arc::default(),
            probe_options: Vec::new(),
            #[cfg(any(test, feature = "test-support"))]
            test_endpoints: None,
            #[cfg(test)]
            probes: Arc::default(),
            #[cfg(test)]
            probe_timeout: None,
        }
    }

    /// The hint belongs to this request. Only the exact VM's answers are shared.
    pub(crate) fn with_probe_options(&self, probe_options: Vec<String>) -> Self {
        Self {
            probe_options,
            ..self.clone()
        }
    }

    #[cfg(test)]
    pub(crate) fn cache(&self) -> &ManagedRuntimeCache {
        &self.cache
    }

    /// Fixture probes are scripts gated on test files; their deadline must not
    /// depend on how loaded the machine running the suite is.
    #[cfg(test)]
    pub(crate) fn with_probe_timeout_for_test(mut self, timeout: std::time::Duration) -> Self {
        self.probe_timeout = Some(timeout);
        self
    }

    async fn run_probe(
        &self,
        path: &Path,
        id_hint: Option<&str>,
        cancellation: impl std::future::Future<Output = ()>,
    ) -> Result<JavaProbeReceipt, axial_minecraft::JavaProbeError> {
        #[cfg(test)]
        if let Some(timeout) = self.probe_timeout {
            return axial_minecraft::runtime::probe_java_within(
                path,
                id_hint,
                cancellation,
                timeout,
            )
            .await;
        }
        let options = self.probe_options.clone();
        axial_minecraft::runtime::probe_java_with_options(path, id_hint, options, cancellation)
            .await
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_endpoints(
        mut self,
        endpoints: axial_minecraft::download::InstallTestEndpoints,
    ) -> Self {
        self.test_endpoints = Some(endpoints);
        self
    }

    pub fn list(&self) -> JavaRuntimesResponse {
        JavaRuntimesResponse {
            runtimes: self.cache.list(),
        }
    }

    /// The task owner retains an accepted probe when its HTTP waiter disappears.
    pub async fn probe(&self, path: PathBuf) -> Result<JavaProbeReceipt, JavaDiscoveryError> {
        let task = self
            .tasks
            .try_spawn((), move |cancel| async move {
                Ok(probe_java(&path, None, cancel.cancelled()).await?)
            })
            .map_err(|_| JavaDiscoveryError::Failed)?;
        task.join().await.map_err(|_| JavaDiscoveryError::Failed)?
    }

    pub(crate) async fn prepare_for_launch(
        &self,
        java: &JavaVersion,
        override_value: &str,
        cancellation: &CancellationToken,
    ) -> Result<SelectedRuntime, JavaDiscoveryError> {
        if !override_value.trim().is_empty() {
            return self.select(java, override_value, cancellation).await;
        }
        let component = self.cache.component_for(java);
        if component.is_some_and(|component| component.is_installed()) {
            match self.select(java, "", cancellation).await {
                // The installation replaces a damaged or old one.
                Err(error) if error == JavaDiscoveryError::Replaced || outdated(&error) => (),
                result => return result,
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        let catalog = self.test_endpoints.as_ref();
        #[cfg(any(test, feature = "test-support"))]
        let catalog = catalog.map(|endpoints| endpoints.runtime_catalog());
        #[cfg(not(any(test, feature = "test-support")))]
        let catalog = None;
        cancellation
            .run(self.cache.install(java, catalog, |_, _| ()))
            .await
            .ok_or(JavaDiscoveryError::Cancelled)?
            .map_err(provision_error)?;
        self.select(java, "", cancellation).await
    }

    /// The installed managed runtime for a requirement that is only expected so far. Never
    /// provisions, rebuilds or probes a custom path, and yields while verification would wait.
    pub(crate) async fn find_installed(
        &self,
        java: &JavaVersion,
        cancellation: &CancellationToken,
    ) -> Option<SelectedRuntime> {
        // Keep the workers that a launch admits without waiting.
        if cancellation.is_cancelled()
            || process_physical_work()
                .snapshot(axial_resource::PhysicalWorkClass::Foreground)
                .available_workers
                < 3
        {
            return None;
        }
        self.select(java, "", cancellation).await.ok()
    }

    /// Optional tools may borrow an installed VM. Never provision one or probe a custom path.
    pub(crate) async fn compiler_host(
        &self,
        cancel: &CancellationToken,
    ) -> Option<ManagedRuntimeLaunchReceipt> {
        for &(component, major_version) in axial_minecraft::launch::JAVA_RUNTIMES {
            if cancel.is_cancelled() {
                break;
            }
            if major_version < 17 {
                continue;
            }
            let java = JavaVersion {
                component: component.into(),
                major_version,
            };
            if let Ok(host) = self.select(&java, "", cancel).await {
                return host.managed;
            }
        }
        None
    }

    pub(crate) async fn select(
        &self,
        java: &JavaVersion,
        override_value: &str,
        cancellation: &CancellationToken,
    ) -> Result<SelectedRuntime, JavaDiscoveryError> {
        let requirement = JavaRequirement::for_game(java)?;
        let requested = override_value.trim();
        let selected = if let Some(component) = managed_component(java, requested) {
            let admitted = self
                .cache
                .component(&component)
                .filter(ManagedRuntimeComponent::is_installed)
                .ok_or(JavaDiscoveryError::Missing)?;
            self.select_managed(admitted, cancellation).await?
        } else {
            let path = Path::new(requested);
            if !path.is_absolute() {
                return Err(JavaDiscoveryError::InvalidPath);
            }
            // A custom executable's libraries are outside any verified tree, so
            // it is probed each time.
            #[cfg(test)]
            self.probes
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            SelectedRuntime {
                probe: self.run_probe(path, None, cancellation.cancelled()).await?,
                managed: None,
            }
        };
        selected.check(&requirement).map(|()| selected)
    }

    /// Verifies the component's complete tree and reuses the probe of the same
    /// verified build. The work is owned by the task owner, so a waiter that
    /// stops waiting never abandons a shared verification or probe.
    async fn select_managed(
        &self,
        admitted: ManagedRuntimeComponent,
        cancellation: &CancellationToken,
    ) -> Result<SelectedRuntime, JavaDiscoveryError> {
        let component = admitted.component().to_owned();
        let slot = self
            .proven
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(component.clone())
            .or_default()
            .clone();
        #[cfg(test)]
        let probes = self.probes.clone();
        let discovery = self.clone();
        let task = self
            .tasks
            .try_observe(admitted.clone(), move |cancel| async move {
                let mut proven = slot.lock().await;
                let checked = admitted.clone();
                let started = tracing::enabled!(tracing::Level::DEBUG).then(Instant::now);
                let (build, receipt) = process_physical_work()
                    .admit(PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0))
                    .await
                    .map_err(|_| JavaDiscoveryError::Failed)?
                    .run(move |_| {
                        let build = checked.verified()?;
                        Some((build, checked.launch_receipt().ok()?))
                    })
                    .await
                    .map_err(|_| JavaDiscoveryError::Failed)?
                    .ok_or(JavaDiscoveryError::Replaced)?;
                if let Some(started) = started {
                    tracing::debug!(
                        stage = "runtime_observation",
                        elapsed_us = %started.elapsed().as_micros(),
                        "Managed runtime tree observation completed."
                    );
                }
                let path = admitted.java_executable_path();
                let reusable = proven.as_ref().filter(|proven| {
                    proven.build == build
                        && proven.probe.executable() == path
                        && proven.probe.revalidate().is_ok()
                });
                if reusable.is_none() {
                    *proven = None;
                    let answers = admitted.answers(&build);
                    let stored = answers.as_ref().map(JavaAnswers::option_sets);
                    let probe = match answers {
                        Some(answers) => JavaProbeReceipt::remembered(&path, answers)?,
                        None => {
                            #[cfg(test)]
                            probes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let cancelled = cancel.cancelled();
                            discovery
                                .run_probe(&path, Some(&component), cancelled)
                                .await?
                        }
                    };
                    *proven = Some(ProvenProbe {
                        build,
                        probe,
                        stored,
                    });
                }
                let proven = proven.as_mut().ok_or(JavaDiscoveryError::Failed)?;
                // A launch may have asked about more options since.
                let answers = proven.probe.answers();
                if proven.stored != Some(answers.option_sets()) {
                    proven.stored = Some(answers.option_sets());
                    admitted.remember(&build, answers);
                }
                let probe = proven.probe.clone();
                receipt
                    .validate_program(probe.executable())
                    .map_err(|_| JavaDiscoveryError::Replaced)?;
                Ok(SelectedRuntime {
                    probe,
                    managed: Some(receipt),
                })
            })
            .map_err(|_| JavaDiscoveryError::Failed)?;
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(JavaDiscoveryError::Cancelled),
            result = task.join() => result.map_err(|_| JavaDiscoveryError::Failed)?,
        }
    }
}

/// Whether the current source has a runtime that meets what this one does not.
fn outdated(error: &JavaDiscoveryError) -> bool {
    matches!(
        error,
        JavaDiscoveryError::OutdatedJava8 | JavaDiscoveryError::IncompatibleArchitecture { .. }
    )
}

fn managed_component(java: &JavaVersion, value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        Some(axial_minecraft::runtime::preferred_runtime_component(java))
    } else if axial_minecraft::runtime::is_known_runtime_component(value) {
        Some(value.to_owned())
    } else {
        None
    }
}

fn provision_error(error: DownloadError) -> JavaDiscoveryError {
    use RuntimeSourceFailureKind::*;
    let kind = match error {
        DownloadError::JavaUnavailable { .. } => {
            return JavaDiscoveryError::ManagedUnsupportedPlatform;
        }
        DownloadError::File(_) => return JavaDiscoveryError::ManagedNotReady,
        DownloadError::Fetch(FetchError::WrongHash | FetchError::WrongSize { .. }) => {
            IntegrityMismatch
        }
        DownloadError::Fetch(FetchError::Refused) => PolicyRejected,
        DownloadError::Fetch(FetchError::TooLarge { .. }) | DownloadError::Metadata(_) => {
            MetadataInvalid
        }
        DownloadError::Fetch(_) => Unavailable,
    };
    JavaDiscoveryError::ManagedSource(kind)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

    fn copy_runtime(source: &Path, destination: &Path) -> std::io::Result<()> {
        let mut directories = vec![(source.to_owned(), destination.to_owned())];
        let mut entries = 0_usize;
        let mut bytes = 0_u64;
        while let Some((source, destination)) = directories.pop() {
            fs::create_dir(&destination)?;
            for entry in fs::read_dir(source)? {
                entries += 1;
                if entries > 4096 {
                    return Err(std::io::Error::other("runtime fixture entry limit"));
                }
                let entry = entry?;
                let target = destination.join(entry.file_name());
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    directories.push((entry.path(), target));
                } else if kind.is_file() {
                    let size = entry.metadata()?.len();
                    bytes = bytes
                        .checked_add(size)
                        .filter(|total| *total <= 1 << 30)
                        .ok_or_else(|| std::io::Error::other("runtime fixture byte limit"))?;
                    if fs::copy(entry.path(), target)? != size {
                        return Err(std::io::Error::other("runtime fixture changed during copy"));
                    }
                } else {
                    return Err(std::io::Error::other(
                        "runtime fixture has an unsupported entry",
                    ));
                }
            }
        }
        Ok(())
    }

    async fn flip_header(path: &Path) -> std::io::Result<()> {
        use std::io::{Read, Seek, Write};

        // An external reader can briefly deny writes after the probe. Only retry opening the fixture.
        let mut retries = 20;
        let mut file = loop {
            match fs::OpenOptions::new().read(true).write(true).open(path) {
                Err(e) if e.raw_os_error() == Some(32) && retries > 0 => {
                    retries -= 1;
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                opened => break opened?,
            }
        };
        let mut first = [0];
        file.read_exact(&mut first)?;
        file.rewind()?;
        file.write_all(&[first[0] ^ 1])
    }

    #[tokio::test]
    #[ignore = "requires AXIAL_TEST_WINDOWS_RUNTIME_ROOT pointing to a frozen installed gamma runtime"]
    async fn windows_managed_readiness_retains_javaw_and_authenticates_console_probe() {
        let source = fs::canonicalize(
            std::env::var_os("AXIAL_TEST_WINDOWS_RUNTIME_ROOT")
                .expect("set the frozen installed java-runtime-gamma root"),
        )
        .unwrap();
        let cache = ManagedRuntimeCache::isolated_for_test().unwrap();
        let root = cache.root().join("java-runtime-gamma");
        copy_runtime(&source, &root).unwrap();
        let tasks = TaskOwner::new(2).unwrap();
        let discovery = RuntimeDiscovery::new(cache.clone(), tasks.clone());
        let task = tasks
            .try_spawn(cache.clone(), move |cancel| async move {
                let required = JavaVersion {
                    component: "java-runtime-gamma".into(),
                    major_version: 17,
                };
                let windowed = root.join("bin/javaw.exe");
                let console = root.join("bin/java.exe");
                let observe = async || discovery.select(&required, "", &cancel).await;
                let observed = observe()
                    .await
                    .map_err(|e| format!("initial selection: {e}"))?;
                let prepare = async || discovery.prepare_for_launch(&required, "", &cancel).await;
                let prepared = prepare().await.map_err(|e| format!("launch: {e}"))?;
                let paths_match = [&observed, &prepared].into_iter().all(|selected| {
                    selected.probe.executable() == windowed
                        && Path::new(&selected.probe.info().path) == windowed
                        && selected.probe.revalidate_cli_executable().as_deref()
                            == Ok(console.as_path())
                        && selected.managed.as_ref().is_some_and(|receipt| {
                            receipt.validate_program(&windowed).is_ok()
                                && receipt.validate_program(&console).is_err()
                        })
                });

                flip_header(&console).await?;
                let checked = [observed.probe.revalidate(), prepared.probe.revalidate()];
                let console_refusal = observe().await.err();
                drop((observed, prepared));
                flip_header(&console).await?;

                let selected = prepare().await.map_err(|e| format!("restored: {e}"))?;
                flip_header(&windowed).await?;
                let changed = selected.probe.revalidate();
                let refused = selected
                    .managed
                    .as_ref()
                    .is_some_and(|receipt| receipt.validate_program(&windowed).is_err());
                let refusals = [console_refusal, observe().await.err()];
                drop(selected);
                flip_header(&windowed).await?;
                prepare().await.map_err(|e| format!("final control: {e}"))?;
                let observations = (paths_match, checked, changed, refused, refusals);
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(observations)
            })
            .unwrap();
        let result = task.join().await;
        let shutdown = tasks.shutdown(Duration::from_secs(5)).await;
        let (retained, checked, changed, refused, refusals) = result.unwrap().unwrap();
        shutdown.unwrap();
        assert!(retained);
        assert!(refused);
        for change in checked.into_iter().chain([changed]) {
            assert_eq!(change, Err(axial_minecraft::JavaProbeError::Replaced));
        }
        for refusal in refusals {
            assert_eq!(refusal, Some(JavaDiscoveryError::Replaced));
        }
    }
}

#[cfg(all(test, unix))]
mod proof_tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    const COMPONENT: &str = "java-runtime-delta";

    fn java(root: &Path, update: u32, gate: bool) -> Vec<u8> {
        let wait = if gate {
            format!(
                "printf started > '{0}/probe-started'\nwhile [ ! -f '{0}/probe-release' ]; do sleep 0.01; done\n",
                root.display()
            )
        } else {
            String::new()
        };
        format!(
            "#!/bin/sh\n{wait}printf 'java.version = 17.0.{update}\\nos.arch = {}\\njava.vendor = Eclipse Adoptium\\n' >&2\n",
            std::env::consts::ARCH
        )
        .into_bytes()
    }

    fn required() -> JavaVersion {
        JavaVersion {
            component: COMPONENT.into(),
            major_version: 17,
        }
    }

    fn fixture() -> (
        tempfile::TempDir,
        ManagedRuntimeCache,
        TaskOwner,
        RuntimeDiscovery,
    ) {
        let scratch =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let cache = ManagedRuntimeCache::isolated_for_test().unwrap();
        let tasks = TaskOwner::new(8).unwrap();
        let discovery = RuntimeDiscovery::new(cache.clone(), tasks.clone());
        (scratch, cache, tasks, discovery)
    }

    async fn probe_started(root: &Path) -> Result<(), tokio::time::error::Elapsed> {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !root.join("probe-started").exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }

    #[tokio::test]
    async fn a_missing_runtime_is_installed_for_play() {
        use sha1::{Digest as _, Sha1};
        let (scratch, cache, tasks, discovery) = fixture();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let named = |name: &str, bytes: &[u8]| {
            serde_json::json!({
                "url": format!("{base}/{name}"),
                "sha1": hex::encode(Sha1::digest(bytes)),
                "size": bytes.len(),
            })
        };
        let program = java(scratch.path(), 3, false);
        let path = if cfg!(target_os = "macos") {
            "jre.bundle/Contents/Home/bin/java"
        } else {
            "bin/java"
        };
        let list = serde_json::to_vec(&serde_json::json!({"files": {(path): {
            "type": "file",
            "executable": true,
            "downloads": {"raw": named("java", &program)},
        }}}))
        .unwrap();
        let offer = serde_json::json!({(COMPONENT): [{"manifest": named("list", &list)}]});
        let platforms = ["mac-os-arm64", "mac-os", "linux", "linux-i386"];
        let catalog = platforms.map(|platform| (platform, offer.clone()));
        let catalog = serde_json::to_vec(&HashMap::from(catalog)).unwrap();
        let serve = |bytes: Vec<u8>| axum::routing::get(async move || bytes);
        let app = axum::Router::new()
            .route("/java-runtime/all.json", serve(catalog))
            .route("/list", serve(list))
            .route("/java", serve(program));
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let endpoints = axial_minecraft::download::InstallTestEndpoints::from_loopback_base_url;
        let discovery = discovery.with_test_endpoints(endpoints(&base).unwrap());
        let cancel = CancellationToken::new();
        let selected = discovery.prepare_for_launch(&required(), "", &cancel).await;
        tasks.shutdown(Duration::from_secs(5)).await.unwrap();
        server.abort();
        assert_eq!(selected.unwrap().probe.info().major, 17);
        assert!(cache.component(COMPONENT).unwrap().is_installed());
    }

    #[tokio::test]
    async fn optional_compiler_uses_only_an_existing_verified_host() {
        let (scratch, cache, tasks, discovery) = fixture();
        let cancel = CancellationToken::new();
        let absent = discovery.compiler_host(&cancel).await;
        cache
            .component(axial_minecraft::launch::JAVA_RUNTIME_GAMMA)
            .unwrap()
            .write_for_test(&java(scratch.path(), 3, false))
            .unwrap();
        let host = discovery.compiler_host(&cancel).await;
        cancel.cancel();
        let cancelled = discovery.compiler_host(&cancel).await;
        tasks.shutdown(Duration::from_secs(5)).await.unwrap();
        assert!(absent.is_none() && cancelled.is_none());
        let host = host.unwrap();
        host.validate_program(&host.component().java_executable_path())
            .unwrap();
        assert_eq!(discovery.probes.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn one_verified_build_is_probed_once_and_a_new_build_is_probed_again() {
        let (scratch, cache, tasks, discovery) = fixture();
        let mut executable = java(scratch.path(), 3, false);
        executable.extend_from_slice(
            br#"
case "$*" in
  *Tier4CompileThreshold=30000*PrintFlagsFinal*XshowSettings*)
    echo 'intx Tier4CompileThreshold = 30000 {product} {command line}';;
esac
"#,
        );
        cache
            .component(COMPONENT)
            .unwrap()
            .write_for_test(&executable)
            .unwrap();
        let cancel = CancellationToken::new();
        let options = vec!["-XX:Tier4CompileThreshold=30000".to_owned()];
        let first = discovery
            .with_probe_options(options.clone())
            .select(&required(), "", &cancel)
            .await
            .unwrap();
        let second = discovery.select(&required(), "", &cancel).await.unwrap();
        let applied = second
            .probe
            .applies_options(&options, cancel.cancelled())
            .await;
        let reused = discovery.probes.load(Ordering::Relaxed);
        let restarted = RuntimeDiscovery::new(cache.clone(), tasks.clone());
        let after_restart = restarted.select(&required(), "", &cancel).await.unwrap();

        // Bytes changed under the same manifest are refused, never reprobed.
        let executable = first.probe.executable().to_owned();
        let original = std::fs::read(&executable).unwrap();
        std::fs::write(&executable, java(scratch.path(), 9, false)).unwrap();
        let tampered = discovery.select(&required(), "", &cancel).await.err();
        std::fs::write(&executable, &original).unwrap();

        // A republished build with its own manifest is a new proof.
        cache
            .component(COMPONENT)
            .unwrap()
            .write_for_test(&java(scratch.path(), 4, false))
            .unwrap();
        let rebuilt = discovery.select(&required(), "", &cancel).await.unwrap();
        tasks.shutdown(Duration::from_secs(5)).await.unwrap();

        assert_eq!(reused, 1);
        assert_eq!(applied, Ok(true));
        assert_eq!(restarted.probes.load(Ordering::Relaxed), 0);
        assert_eq!(after_restart.probe.info(), first.probe.info());
        assert_eq!(after_restart.probe.answers().option_sets(), 1);
        assert_eq!(first.probe.info().update, 3);
        assert_eq!(second.probe.executable(), first.probe.executable());
        assert_eq!(tampered, Some(JavaDiscoveryError::Replaced));
        assert_eq!(rebuilt.probe.info().update, 4);
        assert_eq!(discovery.probes.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn a_dropped_waiter_leaves_the_shared_probe_owned_to_completion() {
        let (scratch, cache, tasks, discovery) = fixture();
        cache
            .component(COMPONENT)
            .unwrap()
            .write_for_test(&java(scratch.path(), 3, true))
            .unwrap();
        let selection = async |owner: RuntimeDiscovery| {
            owner
                .select(&required(), "", &CancellationToken::new())
                .await
        };
        let waiter = tokio::spawn(selection(discovery.clone()));
        let started = probe_started(scratch.path()).await;
        waiter.abort();
        let aborted = waiter.await.is_err_and(|error| error.is_cancelled());
        let owned = !tasks.status().is_idle();
        std::fs::write(scratch.path().join("probe-release"), b"release").unwrap();
        let later = selection(discovery.clone()).await;
        tasks.shutdown(Duration::from_secs(5)).await.unwrap();

        assert!(started.is_ok() && aborted && owned);
        assert_eq!(later.unwrap().probe.info().update, 3);
        assert_eq!(discovery.probes.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn an_app_managed_java_8_below_the_floor_is_replaced_not_admitted() {
        let (_scratch, cache, tasks, discovery) = fixture();
        let legacy = JavaVersion {
            component: "jre-legacy".into(),
            major_version: 8,
        };
        cache
            .component("jre-legacy")
            .unwrap()
            .write_for_test(format!(
                    "#!/bin/sh\nprintf 'java.version = 1.8.0_51\\nos.arch = {}\\njava.vendor = Oracle Corporation\\n' >&2\n",
                    std::env::consts::ARCH
                )
                .as_bytes(),
            )
            .unwrap();
        let cancel = CancellationToken::new();
        let selected = discovery.select(&legacy, "", &cancel).await.err();
        tasks.shutdown(Duration::from_secs(5)).await.unwrap();
        assert_eq!(selected, Some(JavaDiscoveryError::OutdatedJava8));
    }
}
