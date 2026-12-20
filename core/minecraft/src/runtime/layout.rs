use crate::loaders::types::LoaderError;
use crate::managed::fs::{ManagedDir, ManagedExecutableGuard};
use crate::portable_path::PortableRelativePath;
use axial_fs::{Directory, DirectoryRevision, EntryKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Admission(Arc<AtomicUsize>);
    impl Drop for Admission {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn escaped_runtime_directory_retains_application_admission() {
        let temporary =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let session = match axial_fs::RootSession::acquire(temporary.path()) {
            axial_fs::RootSessionAcquireOutcome::Acquired(session) => session,
            outcome => panic!("could not acquire fixture: {outcome:?}"),
        };
        let released = Arc::new(AtomicUsize::new(0));
        let cache = ManagedRuntimeCache::from_directory_retaining(
            session.root().unwrap(),
            temporary.path().to_path_buf(),
            Arc::new(Admission(Arc::clone(&released))),
        )
        .unwrap();
        let escaped = cache.authority().unwrap();
        drop(cache);
        assert_eq!(released.load(Ordering::SeqCst), 0);
        escaped.revalidate().unwrap();
        drop(escaped);
        assert_eq!(released.load(Ordering::SeqCst), 1);
        assert!(matches!(
            session.revoke(),
            axial_fs::RootRevokeOutcome::Revoked
        ));
    }
}

#[derive(Clone)]
pub struct ManagedRuntimeCache {
    pub(crate) checkpoints: crate::download::checkpoints::Checkpoints,
    inner: Arc<ManagedRuntimeCacheInner>,
}

/// Read-only evidence of an empty component namespace, never creation authority.
pub struct RuntimeAbsence {
    cache: ManagedRuntimeCache,
    root: ManagedDir,
    component: String,
    revision: DirectoryRevision,
}

impl std::fmt::Debug for RuntimeAbsence {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeAbsence")
            .field("component", &self.component)
            .finish_non_exhaustive()
    }
}

impl RuntimeAbsence {
    /// Recheck the original namespace revision; never adopt a newer observation.
    pub fn revalidate(&self) -> std::io::Result<()> {
        if self.component_absent()? {
            Ok(())
        } else {
            Err(std::io::Error::other("observed runtime absence changed"))
        }
    }

    fn component_absent(&self) -> std::io::Result<bool> {
        self.cache.validate_projection().map_err(runtime_cache_io)?;
        self.root
            .validate_passive_revision(&self.revision)
            .map_err(runtime_cache_io)?;
        let absent = match self
            .root
            .exact_entry_kind(&self.component)
            .map_err(runtime_cache_io)?
        {
            None => true,
            Some(EntryKind::Directory) => false,
            Some(_) => {
                return Err(std::io::Error::other(
                    "runtime component is not a directory",
                ));
            }
        };
        if absent {
            for suffix in ["staging", "quarantine"] {
                let name = super::install::runtime_sidecar_name(&self.component, suffix);
                if self
                    .root
                    .exact_entry_kind(&name)
                    .map_err(runtime_cache_io)?
                    .is_some()
                {
                    return Err(std::io::Error::other("runtime sidecar requires settlement"));
                }
            }
        }
        self.root
            .validate_passive_revision(&self.revision)
            .map_err(runtime_cache_io)?;
        self.cache.validate_projection().map_err(runtime_cache_io)?;
        Ok(absent)
    }
}

#[derive(Clone)]
pub struct ManagedRuntimeComponent {
    pub(super) cache: ManagedRuntimeCache,
    pub(super) component: String,
    pub(super) root: ManagedDir,
    pub(super) root_path: PathBuf,
}

#[derive(Clone)]
pub struct ManagedRuntimeLaunchReceipt {
    inner: Arc<ManagedRuntimeLaunchReceiptInner>,
}

struct ManagedRuntimeLaunchReceiptInner {
    component: ManagedRuntimeComponent,
    java_guard: ManagedExecutableGuard,
    program_path: PathBuf,
}

impl std::fmt::Debug for ManagedRuntimeLaunchReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedRuntimeLaunchReceipt")
            .field("component", &self.inner.component.component)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ManagedRuntimeComponent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedRuntimeComponent")
            .field("component", &self.component)
            .finish_non_exhaustive()
    }
}

struct ManagedRuntimeCacheInner {
    root_path: PathBuf,
    root: ManagedDir,
    manifest: Mutex<Option<Arc<super::discovery::PreparedManifest>>>,
    install_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    #[cfg(any(test, feature = "test-support"))]
    _test_root: Option<tempfile::TempDir>,
}

impl std::fmt::Debug for ManagedRuntimeCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManagedRuntimeCache")
            .finish_non_exhaustive()
    }
}

impl ManagedRuntimeCache {
    /// Keep the admitting application root alive through all cache clones,
    /// components, installation work and launch receipts.
    pub fn from_directory_retaining(
        directory: Directory,
        root_path: PathBuf,
        retained: Arc<dyn Send + Sync>,
    ) -> std::io::Result<Self> {
        let mut cache = Self::from_directory(directory, root_path)?;
        Arc::get_mut(&mut cache.inner)
            .expect("new cache is exclusive")
            .root
            .retain_lifetime(retained);
        Ok(cache)
    }

    pub fn from_directory(directory: Directory, root_path: PathBuf) -> std::io::Result<Self> {
        if !root_path.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "managed runtime projection path must be absolute",
            ));
        }
        directory.validate_absolute_projection(&root_path)?;
        let effects = directory.create_effect_owner()?;
        let root = ManagedDir::from_directory_at_path(directory, effects, root_path.clone())
            .map_err(runtime_cache_io)?;
        root.revalidate().map_err(runtime_cache_io)?;
        Ok(Self {
            checkpoints: Default::default(),
            inner: Arc::new(ManagedRuntimeCacheInner {
                root_path,
                root,
                manifest: Mutex::new(None),
                install_locks: Mutex::new(HashMap::new()),
                #[cfg(any(test, feature = "test-support"))]
                _test_root: None,
            }),
        })
    }

    pub fn with_checkpoints(
        mut self,
        checkpoints: crate::download::checkpoints::Checkpoints,
    ) -> Self {
        self.checkpoints = checkpoints;
        self
    }

    pub(super) fn manifest_cache(&self) -> &Mutex<Option<Arc<super::discovery::PreparedManifest>>> {
        &self.inner.manifest
    }

    pub fn available_bytes(&self) -> Option<u64> {
        self.inner.root.available_bytes()
    }

    pub fn root(&self) -> &Path {
        &self.inner.root_path
    }

    /// An existing canonical directory returns `None` for normal selection.
    /// Absence additionally requires both publication sidecars to be absent.
    pub fn observe_missing_component(
        &self,
        component: &str,
    ) -> std::io::Result<Option<RuntimeAbsence>> {
        if !super::discovery::is_known_runtime_component(component) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "runtime component is outside the managed cache vocabulary",
            ));
        }
        let root = self.authority().map_err(runtime_cache_io)?;
        let revision = root.passive_revision().map_err(runtime_cache_io)?;
        let observation = RuntimeAbsence {
            cache: self.clone(),
            root,
            component: component.to_owned(),
            revision,
        };
        Ok(observation.component_absent()?.then_some(observation))
    }

    /// Call after runtime producers have joined. Retain this cache on failure;
    /// its root still owns the precise unsettled native effects.
    pub fn settle(&self) -> std::io::Result<()> {
        self.checkpoints.close();
        self.inner.root.settle().map_err(runtime_cache_io)
    }

    pub fn shares_identity_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn isolated_for_test() -> std::io::Result<Self> {
        let test_root = tempfile::Builder::new()
            .prefix("axial-managed-runtime-")
            .tempdir_in(std::fs::canonicalize(std::env::temp_dir())?)?;
        let root_path = test_root.path().to_path_buf();
        let root = ManagedDir::open_root(&root_path).map_err(runtime_cache_io)?;
        Ok(Self {
            checkpoints: Default::default(),
            inner: Arc::new(ManagedRuntimeCacheInner {
                root_path,
                root,
                manifest: Mutex::new(None),
                install_locks: Mutex::new(HashMap::new()),
                _test_root: Some(test_root),
            }),
        })
    }

    pub(super) fn authority(&self) -> Result<ManagedDir, LoaderError> {
        self.validate_projection()?;
        let root = self.inner.root.clone();
        self.validate_projection()?;
        Ok(root)
    }

    pub(crate) fn validate_projection(&self) -> Result<(), LoaderError> {
        self.inner
            .root
            .validate_absolute_projection(&self.inner.root_path)
    }

    pub(super) fn install_lock(&self, component: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = match self.inner.install_locks.lock() {
            Ok(locks) => locks,
            Err(poisoned) => poisoned.into_inner(),
        };
        locks
            .entry(component.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }
}

impl ManagedRuntimeComponent {
    pub fn component(&self) -> &str {
        &self.component
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    pub fn java_executable_path(&self) -> PathBuf {
        java_executable(&self.root_path)
    }

    pub fn belongs_to(&self, cache: &ManagedRuntimeCache) -> bool {
        self.cache.shares_identity_with(cache)
    }

    pub fn validate_projection(&self) -> std::io::Result<()> {
        self.root
            .validate_absolute_projection(&self.root_path)
            .map_err(runtime_cache_io)
    }
}

impl ManagedRuntimeLaunchReceipt {
    pub fn checkpoints(&self) -> &crate::download::checkpoints::Checkpoints {
        &self.inner.component.cache.checkpoints
    }

    pub(super) fn new(
        component: ManagedRuntimeComponent,
        java_guard: ManagedExecutableGuard,
    ) -> Self {
        let program_path = component.java_executable_path();
        Self {
            inner: Arc::new(ManagedRuntimeLaunchReceiptInner {
                component,
                java_guard,
                program_path,
            }),
        }
    }

    pub fn component(&self) -> &ManagedRuntimeComponent {
        &self.inner.component
    }

    /// Optional javaagents must never be requested from a stripped runtime.
    pub fn instrumentation_available(&self) -> bool {
        let paths: &[&str] = if cfg!(windows) {
            &["bin/instrument.dll"]
        } else if cfg!(target_os = "macos") {
            &["jre.bundle/Contents/Home/lib/libinstrument.dylib"]
        } else if self.component().component() == crate::launch::JAVA_RUNTIME_LEGACY {
            // Linux Java 8 keeps native VM libraries under an architecture directory.
            &[
                "lib/amd64/libinstrument.so",
                "lib/i386/libinstrument.so",
                "lib/aarch64/libinstrument.so",
            ]
        } else {
            &["lib/libinstrument.so"]
        };
        paths.iter().any(|path| {
            let Ok(relative) = PortableRelativePath::new_exact(*path) else {
                return false;
            };
            matches!(
                self.component().root.inspect_relative_regular_file(&relative),
                Ok(Some(file)) if file.size() > 0
            )
        })
    }

    pub fn validate_program(&self, program: &Path) -> std::io::Result<()> {
        if program != self.inner.program_path {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "managed runtime launch program does not match its retained receipt",
            ));
        }
        self.inner.component.root.observe_validated(
            || self.validate_binding(),
            runtime_cache_io,
        )
    }

    fn validate_binding(&self) -> std::io::Result<()> {
        self.inner.component.validate_projection()?;
        if !self.inner.component.structurally_ready()
            || !matches!(
                self.inner
                    .component
                    .root
                    .executable_guard_matches(&self.inner.java_guard),
                Ok(true)
            )
        {
            return Err(std::io::Error::other(
                "managed runtime launch receipt no longer matches the retained tree",
            ));
        }
        self.inner.component.validate_projection()
    }
}

fn runtime_cache_io(error: LoaderError) -> std::io::Error {
    std::io::Error::other(error.to_string())
}
pub(super) fn runtime_os_arch() -> String {
    runtime_os_arch_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub(super) fn runtime_os_arch_for(target_os: &str, target_arch: &str) -> String {
    match target_os {
        "windows" => format!("windows-{}", runtime_arch_name(target_arch)),
        "macos" => match target_arch {
            "aarch64" => "mac-os-arm64".to_string(),
            _ => "mac-os".to_string(),
        },
        _ => match target_arch {
            "x86" => "linux-i386".to_string(),
            _ => "linux".to_string(),
        },
    }
}

pub(super) fn runtime_platform_fallbacks(primary_platform: &str) -> &'static [&'static str] {
    match primary_platform {
        "mac-os-arm64" => &["mac-os"],
        "windows-arm64" => &["windows-x64"],
        _ => &[],
    }
}

fn runtime_arch_name(target_arch: &str) -> &str {
    match target_arch {
        "x86_64" => "x64",
        "x86" => "x86",
        "aarch64" => "arm64",
        other => other,
    }
}

pub(super) fn java_executable(runtime_root: &Path) -> PathBuf {
    java_executable_for_os(runtime_root, std::env::consts::OS)
}

pub(crate) fn runtime_java_relative_path() -> &'static str {
    if cfg!(target_os = "windows") {
        "bin/javaw.exe"
    } else if cfg!(target_os = "macos") {
        "jre.bundle/Contents/Home/bin/java"
    } else {
        "bin/java"
    }
}

pub(super) fn managed_runtime_executable_ready(root: &ManagedDir) -> bool {
    let Ok(relative) = PortableRelativePath::new_exact(runtime_java_relative_path()) else {
        return false;
    };
    let Ok(Some(guard)) = root.inspect_relative_executable(&relative) else {
        return false;
    };
    if !matches!(root.executable_guard_matches(&guard), Ok(true)) {
        return false;
    }
    #[cfg(unix)]
    {
        matches!(root.executable_guard_is_executable(&guard), Ok(true))
    }
    #[cfg(windows)]
    {
        [
            "lib/jvm.cfg",
            "lib/amd64/jvm.cfg",
            "jre/lib/jvm.cfg",
            "jre/lib/amd64/jvm.cfg",
        ]
        .into_iter()
        .filter_map(|relative| PortableRelativePath::new_exact(relative).ok())
        .any(|relative| {
            let Ok(Some(guard)) = root.inspect_relative_regular_file(&relative) else {
                return false;
            };
            matches!(
                root.relative_file_guard_matches(&relative, &guard),
                Ok(true)
            )
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

pub(super) fn java_executable_for_os(runtime_root: &Path, target_os: &str) -> PathBuf {
    match target_os {
        "windows" => runtime_root.join("bin").join("javaw.exe"),
        "macos" => runtime_root
            .join("jre.bundle")
            .join("Contents")
            .join("Home")
            .join("bin")
            .join("java"),
        _ => runtime_root.join("bin").join("java"),
    }
}
