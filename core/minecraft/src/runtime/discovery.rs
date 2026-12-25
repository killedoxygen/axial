use super::layout::{
    ManagedRuntimeCache, ManagedRuntimeComponent, managed_runtime_executable_ready,
    runtime_java_relative_path,
};
use super::manifest::{
    COMPONENT_MANIFEST_PROOF_FILE, ComponentManifest, MAX_RUNTIME_MANIFEST_BYTES,
    component_manifest_proof_bytes,
};
use super::model::{JavaRuntimeLookupError, JavaRuntimeResult, RuntimeId, RuntimeOverride};
use super::probe::JavaAnswers;
use crate::launch::{JAVA_RUNTIMES, JavaVersion, java_component_for_major};
use crate::portable_path::PortableRelativePath;
use sha2::Digest as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedRuntimeMarkerState {
    Ready,
    Missing,
    Corrupt,
}

pub fn parse_runtime_override(value: &str) -> RuntimeOverride {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        RuntimeOverride::None
    } else if is_known_runtime_component(trimmed) {
        RuntimeOverride::Component(RuntimeId(trimmed.to_string()))
    } else {
        RuntimeOverride::ExecutablePath(PathBuf::from(trimmed))
    }
}

pub fn list_java_runtimes(cache: &ManagedRuntimeCache) -> Vec<JavaRuntimeResult> {
    if cache.validate_projection().is_err() {
        return Vec::new();
    }
    let runtimes = JAVA_RUNTIMES
        .iter()
        .filter_map(|&(component, _)| {
            let program = ready_program(cache, component).ok().flatten()?;
            Some(JavaRuntimeResult {
                path: program.to_string_lossy().into_owned(),
                component: component.to_string(),
                source: "managed".to_string(),
            })
        })
        .collect();
    if cache.validate_projection().is_ok() {
        runtimes
    } else {
        Vec::new()
    }
}

pub fn preferred_runtime_component(java_version: &JavaVersion) -> String {
    if java_version.component.trim().is_empty() {
        java_component_for_major(java_version.major_version)
            .unwrap_or("java-runtime-delta")
            .to_string()
    } else {
        java_version.component.trim().to_string()
    }
}

pub fn is_known_runtime_component(value: &str) -> bool {
    JAVA_RUNTIMES.iter().any(|&(id, _)| id == value)
}

impl ManagedRuntimeCache {
    pub fn admit_component(
        &self,
        component: &str,
    ) -> std::io::Result<Option<ManagedRuntimeComponent>> {
        if !is_known_runtime_component(component) {
            return Ok(None);
        }
        self.validate_projection()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let root_path = self.root().join(component);
        let root = self
            .authority()
            .and_then(|root| root.open_child_if_exists(component))
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let Some(root) = root else {
            return Ok(None);
        };
        root.validate_absolute_projection(&root_path)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        self.validate_projection()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        Ok(Some(ManagedRuntimeComponent {
            cache: self.clone(),
            component: component.to_string(),
            root,
            root_path,
        }))
    }

    pub(crate) fn component_root(&self, component: &str) -> Option<PathBuf> {
        self.validate_projection().ok()?;
        let root = is_known_runtime_component(component).then(|| self.root().join(component))?;
        self.validate_projection().ok()?;
        Some(root)
    }

    /// Writes a ready component whose only file is `java` with these bytes,
    /// its exact manifest proof and its ready marker. Returns the executable.
    #[cfg(any(test, feature = "test-support"))]
    pub fn write_ready_component_for_test(
        &self,
        component: &str,
        java: &[u8],
    ) -> std::io::Result<PathBuf> {
        use sha1::Digest as _;
        let root = self
            .component_root(component)
            .ok_or_else(|| std::io::Error::other("unknown runtime component"))?;
        let executable = super::layout::java_executable(&root);
        std::fs::create_dir_all(executable.parent().expect("executable parent"))?;
        std::fs::write(&executable, java)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))?;
        }
        let relative = runtime_java_relative_path();
        let mut files = serde_json::Map::new();
        files.insert(
            relative.into(),
            serde_json::json!({"type": "file", "executable": cfg!(unix), "downloads": {"raw": {
                "url": "https://example.invalid/java",
                "sha1": hex::encode(sha1::Sha1::digest(java)),
                "size": java.len(),
            }}}),
        );
        if cfg!(windows) {
            let config = root.join("lib").join("jvm.cfg");
            std::fs::create_dir_all(config.parent().expect("config parent"))?;
            std::fs::write(&config, b"jvm")?;
            files.insert(
                "lib/jvm.cfg".into(),
                serde_json::json!({"type": "file", "downloads": {"raw": {
                    "url": "https://example.invalid/jvm.cfg",
                    "sha1": hex::encode(sha1::Sha1::digest(b"jvm")),
                    "size": 3,
                }}}),
            );
        }
        let manifest =
            serde_json::from_value::<ComponentManifest>(serde_json::json!({ "files": files }))
                .map_err(std::io::Error::other)?;
        std::fs::write(
            root.join(COMPONENT_MANIFEST_PROOF_FILE),
            component_manifest_proof_bytes(&manifest)
                .map_err(|_| std::io::Error::other("manifest"))?,
        )?;
        std::fs::write(root.join(".axial-ready"), b"ready")?;
        Ok(executable)
    }
}

pub(super) struct PreparedManifest {
    component: RuntimeId,
    digest: [u8; 32],
    tree: super::install::RuntimeTree,
}

impl ManagedRuntimeComponent {
    pub fn launch_receipt(&self) -> std::io::Result<super::layout::ManagedRuntimeLaunchReceipt> {
        self.root.observe_validated(
            || self.capture_executable(),
            |error| std::io::Error::other(error.to_string()),
        )
    }

    fn capture_executable(&self) -> std::io::Result<super::layout::ManagedRuntimeLaunchReceipt> {
        self.validate_projection()?;
        if !self.structurally_ready() {
            return Err(std::io::Error::other(
                "managed runtime is not structurally ready for launch",
            ));
        }
        let java_relative = PortableRelativePath::new_exact(runtime_java_relative_path())
            .map_err(|_| std::io::Error::other("managed Java path is not portable"))?;
        let java_guard = self
            .root
            .inspect_relative_executable(&java_relative)
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .ok_or_else(|| std::io::Error::other("managed Java executable is missing"))?;
        if !self.structurally_ready()
            || !matches!(self.root.executable_guard_matches(&java_guard), Ok(true))
        {
            return Err(std::io::Error::other(
                "managed Java executable changed during launch admission",
            ));
        }
        self.validate_projection()?;
        Ok(super::layout::ManagedRuntimeLaunchReceipt::new(
            self.clone(),
            java_guard,
        ))
    }

    pub fn marker_state(&self) -> ManagedRuntimeMarkerState {
        if self.validate_projection().is_err() {
            return ManagedRuntimeMarkerState::Corrupt;
        }
        let state = match self.root.exact_entry_kind(".axial-ready") {
            Ok(None) => ManagedRuntimeMarkerState::Missing,
            Ok(Some(axial_fs::EntryKind::File))
                if matches!(
                    self.root.read_authenticated(".axial-ready", Some(5), None),
                    Ok(bytes) if bytes == b"ready"
                ) =>
            {
                ManagedRuntimeMarkerState::Ready
            }
            _ => ManagedRuntimeMarkerState::Corrupt,
        };
        if self.validate_projection().is_ok() {
            state
        } else {
            ManagedRuntimeMarkerState::Corrupt
        }
    }

    pub fn executable_ready(&self) -> bool {
        self.validate_projection().is_ok()
            && managed_runtime_executable_ready(&self.root)
            && self.validate_projection().is_ok()
    }

    pub fn structurally_ready(&self) -> bool {
        self.executable_ready()
            && self.marker_state() == ManagedRuntimeMarkerState::Ready
            && matches!(
                self.root.exact_entry_kind(COMPONENT_MANIFEST_PROOF_FILE),
                Ok(Some(axial_fs::EntryKind::File))
            )
            && self.validate_projection().is_ok()
    }

    fn persisted_manifest(&self) -> Option<Arc<PreparedManifest>> {
        self.validate_projection().ok()?;
        let guard = self
            .root
            .inspect_regular_file(COMPONENT_MANIFEST_PROOF_FILE)
            .ok()??;
        if guard.size() > MAX_RUNTIME_MANIFEST_BYTES {
            return None;
        }
        let bytes = self
            .root
            .read_guarded_file_bounded(
                COMPONENT_MANIFEST_PROOF_FILE,
                &guard,
                MAX_RUNTIME_MANIFEST_BYTES,
            )
            .ok()?;
        let cache = self.cache.manifest_cache();
        let cached = cache.lock().ok()?.clone();
        if let Some(prepared) = cached
            && prepared.component.as_str() == self.component
            && prepared.tree.proof.as_ref() == bytes.as_slice()
        {
            self.validate_projection().ok()?;
            return Some(prepared);
        }
        let manifest = serde_json::from_slice::<ComponentManifest>(&bytes).ok()?;
        let component = RuntimeId::from(self.component.clone());
        if component_manifest_proof_bytes(&manifest).ok()? != bytes
            || !super::install::persisted_runtime_manifest_contract_is_valid(
                &component,
                &manifest,
                bytes.len() as u64,
            )
        {
            return None;
        }
        self.validate_projection().ok()?;
        // Retain one small canonical proof and its bounded directory tree.
        // Names and link targets are subsets of the proof, with at most 4096 nodes.
        let prepared = Arc::new(PreparedManifest {
            digest: sha2::Sha256::digest(&bytes).into(),
            tree: super::install::RuntimeTree::new(&component, &manifest, bytes)?,
            component,
        });
        if prepared.tree.proof.len() <= 1 << 20 {
            *cache.lock().ok()? = Some(prepared.clone());
        }
        Some(prepared)
    }

    /// Whether every file is there and right. They are read once, and again only when the
    /// disk says something new about one of the folders.
    pub fn contents_verified(&self) -> bool {
        self.verified_manifest().is_some()
    }

    /// Reserve before reading or cloning a manifest for a complete tree proof.
    /// The tree walk allowance includes input-sized buffers and nested paths.
    /// Decoding/contract checks additionally hold up to six folded-key copies
    /// per node (up to 3 KiB with growth), four path copies and map overhead.
    /// Source proofs already have validated input and reserve only their walk.
    pub const VERIFICATION_SCRATCH_BYTES: u64 = super::install::verification_scratch_bytes(
        MAX_RUNTIME_MANIFEST_BYTES,
        super::install::MAX_RUNTIME_TREE_ENTRIES,
    ) + super::install::MAX_RUNTIME_TREE_ENTRIES as u64
        * (24 << 10);

    /// A walk can reach every expected member before refusing one additional
    /// full directory listing. Include proof, marker and executable bindings.
    pub const VERIFICATION_CHECKS: u64 = 2 * super::install::MAX_RUNTIME_TREE_ENTRIES as u64 + 4;

    /// `contents_verified`, returning the SHA-256 of the verified manifest
    /// proof (the identity of the exact runtime build these contents are)
    /// and the number of tree entries the verification walked.
    pub fn verified_manifest(&self) -> Option<([u8; 32], u64)> {
        self.validate_projection().ok()?;
        if !self.executable_ready() {
            return None;
        }
        let known = self.known();
        if let Some(known) = &known
            && known.stamps.iter().all(|(path, stamp)| {
                axial_fs::Stamp::of(&self.root_path.join(path)).is_ok_and(|now| now == *stamp)
            })
        {
            return Some((known.manifest, known.entries));
        }
        // Before the check, so that no later change can hide behind it.
        let stamps = self.stamps();
        let prepared = self.persisted_manifest()?;
        let (_sender, cancellation) = crate::cancellation::channel();
        let entries = prepared.tree.verify(&self.root, &cancellation.thread())?;
        self.validate_projection().ok()?;
        let known = Known {
            manifest: prepared.digest,
            entries: entries as u64,
            stamps: stamps.ok()?,
            answers: known
                .filter(|known| known.manifest == prepared.digest)
                .and_then(|known| known.answers),
        };
        self.store(&known);
        Some((known.manifest, known.entries))
    }

    fn known(&self) -> Option<Known> {
        let json = std::fs::read(self.known_file()).ok()?;
        serde_json::from_slice(&json).ok()
    }

    /// Without it, the next check reads the files again and asks Java again.
    fn store(&self, known: &Known) {
        if let Err(error) = serde_json::to_vec(known)
            .map_err(std::io::Error::from)
            .and_then(|json| std::fs::write(self.known_file(), json))
        {
            tracing::debug!(kind = ?error.kind(), "What is known about Java could not be stored");
        }
    }

    /// What this build of Java answered when it was asked first.
    pub fn answers(&self, manifest: &[u8; 32]) -> Option<JavaAnswers> {
        let known = self.known().filter(|known| known.manifest == *manifest)?;
        known.answers
    }

    pub fn remember(&self, manifest: &[u8; 32], answers: JavaAnswers) {
        if let Some(mut known) = self.known().filter(|known| known.manifest == *manifest) {
            known.answers = Some(answers);
            self.store(&known);
        }
    }

    fn known_file(&self) -> PathBuf {
        let name = format!(".{}.stamps.json", self.component);
        self.cache.root().join(name)
    }

    /// Has the next check read every file, after a game with this Java did not come up.
    pub fn doubt(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.known_file()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Of the folders, and of the files beside the program and the list of files. On a disk
    /// that does not date its folders, of all files.
    fn stamps(&self) -> std::io::Result<Vec<(PathBuf, axial_fs::Stamp)>> {
        let dates_folders = axial_fs::dates_folders(&self.root_path);
        let programs = Path::new(super::layout::runtime_java_relative_path()).parent();
        let mut stamps = Vec::new();
        let mut folders = vec![PathBuf::new()];
        while let Some(folder) = folders.pop() {
            let path = self.root_path.join(&folder);
            stamps.push((folder.clone(), axial_fs::Stamp::of_folder(&path)?));
            let is_trusted = dates_folders
                && !folder.as_os_str().is_empty()
                && programs.is_none_or(|programs| folder != programs);
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                let name = folder.join(entry.file_name());
                if kind.is_dir() {
                    folders.push(name);
                } else if kind.is_file() && !is_trusted {
                    stamps.push((name, axial_fs::Stamp::of_file(&entry.path())?));
                }
            }
        }
        Ok(stamps)
    }
}

/// What the disk said about a runtime before all of its files turned out right, and what
/// that Java says about itself.
#[derive(serde::Serialize, serde::Deserialize)]
struct Known {
    manifest: [u8; 32],
    entries: u64,
    stamps: Vec<(PathBuf, axial_fs::Stamp)>,
    answers: Option<JavaAnswers>,
}

pub(super) fn require_ready(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    required_major: i32,
) -> Result<(), JavaRuntimeLookupError> {
    match ready_program(cache, component.as_str())? {
        Some(_) => Ok(()),
        None => Err(JavaRuntimeLookupError::NotFound {
            component: component.0.clone(),
            major: required_major,
        }),
    }
}

/// The program of an installed runtime. None where the runtime is missing or incomplete.
fn ready_program(
    cache: &ManagedRuntimeCache,
    component: &str,
) -> Result<Option<PathBuf>, JavaRuntimeLookupError> {
    let Some(runtime) = cache
        .admit_component(component)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?
    else {
        return Ok(None);
    };
    let ready = runtime.structurally_ready();
    runtime
        .validate_projection()
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    Ok(ready.then(|| runtime.java_executable_path()))
}
