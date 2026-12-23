use crate::loaders::types::LoaderError;
use crate::loaders::validate_version_id;
use crate::managed::fs::{ManagedDir, ManagedTreeLimits, ManagedTreeSnapshot};
use crate::portable_path::PortableRelativePath;
use std::io::{Read, Seek};
use std::path::Path;
use tempfile::TempDir;

pub(crate) struct ProcessorWorkspaceOwner {
    temporary: TempDir,
    temporary_root: ManagedDir,
    workspace: ProcessorWorkspace,
    target_version_id: String,
}

pub(crate) struct ProcessorWorkspace {
    owner_root: ManagedDir,
    stage: ManagedDir,
    root: ManagedDir,
    libraries: ManagedDir,
    version: ManagedDir,
    processor_data: ManagedDir,
    home: ManagedDir,
    temp: ManagedDir,
}

impl ProcessorWorkspaceOwner {
    pub(crate) fn target_version_id(&self) -> &str {
        &self.target_version_id
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        self.temporary.path()
    }

    pub(crate) fn workspace(&self) -> &ProcessorWorkspace {
        &self.workspace
    }

    pub(crate) async fn materialize_runtime(
        &self,
        java_version: &crate::launch::JavaVersion,
        source: crate::runtime::RuntimeSourceReceipt,
    ) -> Result<crate::runtime::ProcessorRuntime, crate::runtime::JavaRuntimeLookupError> {
        self.temporary_root.revalidate().map_err(|error| {
            trace_runtime_workspace_error("root_before", &error);
            crate::runtime::JavaRuntimeLookupError::Install(
                "processor temporary root identity changed".to_string(),
            )
        })?;
        self.temporary_root
            .validate_exact_child_directories(&["processor-stage"])
            .map_err(|error| {
                trace_runtime_workspace_error("children_before", &error);
                crate::runtime::JavaRuntimeLookupError::Install(
                    "processor temporary root identity changed".to_string(),
                )
            })?;
        let limits = ManagedTreeLimits::processor_stage();
        let usage = self
            .workspace
            .stage
            .validate_tree_usage_no_links(limits)
            .map_err(|error| {
                trace_runtime_workspace_error("stage_usage", &error);
                crate::runtime::JavaRuntimeLookupError::Install(
                    "processor temporary root exceeds its admitted bound".to_string(),
                )
            })?;
        let (remaining_entries, remaining_bytes) = limits.beside(&usage, 1).ok_or_else(|| {
            tracing::warn!(
                stage = "budget",
                "Processor runtime workspace validation failed"
            );
            crate::runtime::JavaRuntimeLookupError::Install(
                "processor temporary root leaves no room for its runtime".to_string(),
            )
        })?;
        let runtime_directory =
            self.temporary_root
                .create_child_new("runtime")
                .map_err(|error| {
                    trace_runtime_workspace_error("runtime_directory", &error);
                    crate::runtime::JavaRuntimeLookupError::Install(error.to_string())
                })?;
        let runtime = crate::runtime::materialize_ephemeral_processor_runtime(
            java_version,
            source,
            &runtime_directory,
            remaining_entries,
            remaining_bytes,
        )
        .await;
        if runtime.is_err() {
            self.temporary_root
                .remove_child_tree("runtime", runtime_directory)
                .map_err(|error| {
                    trace_runtime_workspace_error("failed_runtime_cleanup", &error);
                    crate::runtime::JavaRuntimeLookupError::Install(error.to_string())
                })?;
        }
        let runtime = runtime?;
        self.temporary_root.revalidate().map_err(|error| {
            trace_runtime_workspace_error("root_after", &error);
            crate::runtime::JavaRuntimeLookupError::Install(
                "processor temporary root identity changed".to_string(),
            )
        })?;
        self.workspace.validate_live_bounds().map_err(|error| {
            trace_runtime_workspace_error("live_bounds", &error);
            crate::runtime::JavaRuntimeLookupError::Install(
                "processor runtime destination identity changed".to_string(),
            )
        })?;
        Ok(runtime)
    }

    pub(crate) fn cleanup(self) -> Result<(), LoaderError> {
        let Self {
            temporary,
            temporary_root,
            workspace,
            target_version_id: _,
        } = self;
        let workspace_cleanup = workspace.cleanup();
        drop(temporary_root);
        let root_cleanup = temporary.close().map_err(LoaderError::Io);
        workspace_cleanup?;
        root_cleanup
    }

    pub(crate) fn quarantine(self) {
        let Self {
            temporary,
            temporary_root,
            workspace,
            target_version_id: _,
        } = self;
        drop(workspace);
        drop(temporary_root);
        let _ = temporary.keep();
    }
}

fn trace_runtime_workspace_error(stage: &'static str, error: &LoaderError) {
    let io_kind = match error {
        LoaderError::Io(error) => Some(error.kind()),
        _ => None,
    };
    tracing::warn!(
        stage,
        ?io_kind,
        "Processor runtime workspace validation failed"
    );
}

impl ProcessorWorkspace {
    fn validate_fresh_layout(&self, minecraft_version: &str) -> Result<(), LoaderError> {
        let snapshot = self.snapshot_stage()?;
        let expected = [
            "home".to_string(),
            "root".to_string(),
            "root/libraries".to_string(),
            "root/processor-data".to_string(),
            "root/versions".to_string(),
            format!("root/versions/{minecraft_version}"),
            "tmp".to_string(),
        ]
        .into_iter()
        .map(|path| {
            PortableRelativePath::new(&path).map_err(|_| {
                LoaderError::Verify("processor stage layout is not canonical".to_string())
            })
        })
        .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        let mutable_prefixes = [
            "home/",
            "root/libraries/",
            "root/processor-data/",
            "tmp/",
            &format!("root/versions/{minecraft_version}/"),
        ];
        if !snapshot.files().is_empty()
            || snapshot.directories().iter().any(|path| {
                !expected.contains(path)
                    && !mutable_prefixes
                        .iter()
                        .any(|prefix| path.as_str().starts_with(prefix))
            })
        {
            return Err(LoaderError::Verify(
                "processor stage contains an unexpected retained entry".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn root_path(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn libraries_path(&self) -> &Path {
        self.libraries.path()
    }

    pub(crate) fn version_path(&self) -> &Path {
        self.version.path()
    }

    pub(crate) fn processor_data_path(&self) -> &Path {
        self.processor_data.path()
    }

    pub(crate) fn home_path(&self) -> &Path {
        self.home.path()
    }

    pub(crate) fn temp_path(&self) -> &Path {
        self.temp.path()
    }

    pub(crate) fn installer_path(&self) -> std::path::PathBuf {
        self.root.path().join("installer.jar")
    }

    pub(crate) async fn write_library_exact(
        &self,
        relative: &PortableRelativePath,
        bytes: &[u8],
    ) -> Result<(), LoaderError> {
        self.libraries.write_relative_exact(relative, bytes).await
    }

    pub(crate) async fn import_library_authenticated<R>(
        &self,
        relative: &PortableRelativePath,
        source: R,
        expected_size: u64,
        expected_sha1: [u8; 20],
    ) -> Result<(), LoaderError>
    where
        R: Read + Seek + Send + 'static,
    {
        self.libraries
            .import_relative_authenticated(relative, source, expected_size, expected_sha1)
            .await
    }

    pub(crate) fn ensure_library_parent(
        &self,
        relative: &PortableRelativePath,
    ) -> Result<(), LoaderError> {
        let _ = self.libraries.open_or_create_relative_parent(relative)?;
        self.libraries.revalidate()
    }

    pub(crate) fn ensure_temp_parent(
        &self,
        relative: &PortableRelativePath,
    ) -> Result<(), LoaderError> {
        let _ = self.temp.open_or_create_relative_parent(relative)?;
        self.temp.revalidate()
    }

    pub(crate) fn read_temp_authenticated(
        &self,
        relative: &PortableRelativePath,
        expected_size: Option<u64>,
        expected_sha1: &[u8; 20],
    ) -> Result<Vec<u8>, LoaderError> {
        self.temp
            .read_relative_authenticated(relative, expected_size, expected_sha1)
    }

    pub(crate) async fn write_version_exact(
        &self,
        relative: &PortableRelativePath,
        bytes: &[u8],
    ) -> Result<(), LoaderError> {
        self.version.write_relative_exact(relative, bytes).await
    }

    pub(crate) async fn write_processor_data_exact(
        &self,
        relative: &PortableRelativePath,
        bytes: &[u8],
    ) -> Result<(), LoaderError> {
        self.processor_data
            .write_relative_exact(relative, bytes)
            .await
    }

    pub(crate) async fn write_installer_exact(&self, bytes: &[u8]) -> Result<(), LoaderError> {
        self.root.write_exact("installer.jar", bytes).await
    }

    pub(crate) fn read_library_authenticated(
        &self,
        relative: &PortableRelativePath,
        expected_size: Option<u64>,
        expected_sha1: &[u8; 20],
    ) -> Result<Vec<u8>, LoaderError> {
        self.libraries
            .read_relative_authenticated(relative, expected_size, expected_sha1)
    }

    pub(crate) fn read_version_authenticated(
        &self,
        relative: &PortableRelativePath,
        expected_size: Option<u64>,
        expected_sha1: &[u8; 20],
    ) -> Result<Vec<u8>, LoaderError> {
        self.version
            .read_relative_authenticated(relative, expected_size, expected_sha1)
    }

    pub(crate) fn read_processor_data_authenticated(
        &self,
        relative: &PortableRelativePath,
        expected_size: Option<u64>,
        expected_sha1: &[u8; 20],
    ) -> Result<Vec<u8>, LoaderError> {
        self.processor_data
            .read_relative_authenticated(relative, expected_size, expected_sha1)
    }

    pub(crate) fn read_installer_authenticated(
        &self,
        expected_size: Option<u64>,
        expected_sha1: &[u8; 20],
    ) -> Result<Vec<u8>, LoaderError> {
        self.root.read_relative_authenticated(
            &PortableRelativePath::new("installer.jar").map_err(|_| {
                LoaderError::Verify("processor installer path is invalid".to_string())
            })?,
            expected_size,
            expected_sha1,
        )
    }

    pub(crate) fn snapshot_root(&self) -> Result<ManagedTreeSnapshot, LoaderError> {
        self.root
            .snapshot_tree(ManagedTreeLimits::processor_stage())
    }

    pub(crate) fn snapshot_stage(&self) -> Result<ManagedTreeSnapshot, LoaderError> {
        self.stage
            .snapshot_tree(ManagedTreeLimits::processor_stage())
    }

    pub(crate) fn validate_live_bounds(&self) -> Result<(), LoaderError> {
        let report = |stage: &'static str, source: &LoaderError| {
            let (io_kind, native_code) = match source {
                LoaderError::Io(error) => (Some(error.kind()), error.raw_os_error()),
                _ => (None, None),
            };
            tracing::warn!(
                stage,
                ?io_kind,
                ?native_code,
                "Processor workspace sample refused"
            );
        };
        self.owner_root
            .validate_exact_child_directories(&["processor-stage", "runtime"])
            .inspect_err(|error| report("layout", error))?;
        let limits = ManagedTreeLimits::processor_stage();
        let stage = self
            .stage
            .validate_tree_usage_no_links(limits)
            .inspect_err(|error| report("stage_usage", error))?;
        let runtime = self
            .owner_root
            .open_child("runtime")
            .inspect_err(|error| report("runtime_open", error))?
            .validate_tree_usage_allow_links(limits)
            .inspect_err(|error| report("runtime_usage", error))?;
        let whole = limits.beside(&stage, 2).is_some_and(|(entries, bytes)| {
            runtime.entries() <= entries && runtime.bytes() <= bytes
        });
        if !whole {
            tracing::warn!(
                stage = "aggregate_bound",
                entries = stage
                    .entries()
                    .saturating_add(runtime.entries())
                    .saturating_add(2),
                bytes = stage.bytes().saturating_add(runtime.bytes()),
                "Processor workspace sample refused"
            );
            return Err(LoaderError::Verify(
                "processor temporary root exceeds its admitted bound".to_string(),
            ));
        }
        Ok(())
    }

    pub(crate) fn clear_scratch(&self) -> Result<(), LoaderError> {
        self.home.clone().clear_owned_contents()?;
        self.temp.clone().clear_owned_contents()?;
        self.home.revalidate()?;
        self.temp.revalidate()
    }

    pub(crate) fn revalidate(&self) -> Result<(), LoaderError> {
        self.stage.revalidate()?;
        self.root.revalidate()?;
        self.libraries.revalidate()?;
        self.version.revalidate()?;
        self.processor_data.revalidate()?;
        self.home.revalidate()?;
        self.temp.revalidate()
    }

    pub(crate) fn cleanup(self) -> Result<(), LoaderError> {
        self.stage.clear_owned_contents()
    }
}

pub(crate) fn prepare_ephemeral_processor_workspace(
    version_id: &str,
    minecraft_version: &str,
) -> Result<ProcessorWorkspaceOwner, LoaderError> {
    validate_version_id(version_id, "installer workspace version id")?;
    validate_version_id(minecraft_version, "processor stage Minecraft version")?;
    let temporary = create_processor_temporary_in(&std::env::temp_dir())?;
    let temporary_root = ManagedDir::open_root(temporary.path())?;
    let stage = temporary_root.open_or_create_child("processor-stage")?;
    let root = stage.open_or_create_child("root")?;
    let libraries = root.open_or_create_child("libraries")?;
    let versions = root.open_or_create_child("versions")?;
    let version = versions.open_or_create_child(minecraft_version)?;
    let processor_data = root.open_or_create_child("processor-data")?;
    let home = stage.open_or_create_child("home")?;
    let temp = stage.open_or_create_child("tmp")?;
    let workspace = ProcessorWorkspace {
        owner_root: temporary_root.clone(),
        stage,
        root,
        libraries,
        version,
        processor_data,
        home,
        temp,
    };
    workspace.revalidate()?;
    workspace.validate_fresh_layout(minecraft_version)?;
    Ok(ProcessorWorkspaceOwner {
        temporary,
        temporary_root,
        workspace,
        target_version_id: version_id.to_string(),
    })
}

fn create_processor_temporary_in(parent: &Path) -> Result<TempDir, LoaderError> {
    // Resolve the OS-selected parent before allocating our fresh directory;
    // strict admission still validates the new root and its physical ancestry.
    let parent = std::fs::canonicalize(parent).map_err(LoaderError::Io)?;
    tempfile::Builder::new()
        .prefix("axial-loader-processor-")
        .tempdir_in(parent)
        .map_err(LoaderError::Io)
}

#[cfg(test)]
mod tests {
    use super::{create_processor_temporary_in, prepare_ephemeral_processor_workspace};
    use crate::loaders::types::LoaderError;
    use crate::portable_path::PortableRelativePath;
    use sha1::{Digest as _, Sha1};
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn processor_temporary_resolves_parent_alias_before_strict_admission() {
        let fixture =
            tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let physical_parent = fixture.path().join("physical");
        fs::create_dir(&physical_parent).unwrap();
        let alias = fixture.path().join("alias");
        std::os::unix::fs::symlink(&physical_parent, &alias).unwrap();

        let temporary = create_processor_temporary_in(&alias).unwrap();
        let path = temporary.path().to_path_buf();
        assert_eq!(path.parent(), Some(physical_parent.as_path()));
        let managed = crate::managed::fs::ManagedDir::open_root(&path)
            .expect("fresh temporary root has strictly admissible physical ancestry");
        managed.revalidate().unwrap();
        drop(managed);
        temporary.close().unwrap();
        assert!(!path.exists());
        assert!(
            fs::symlink_metadata(alias)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(physical_parent.is_dir());
    }

    #[test]
    fn processor_temporary_reports_unavailable_parent_without_creating_it() {
        let fixture =
            tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let missing = fixture.path().join("missing");
        assert!(matches!(
            create_processor_temporary_in(&missing),
            Err(LoaderError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
        ));
        assert!(!missing.exists());
    }

    #[test]
    fn live_bounds_accepts_changing_contents_with_stable_identity_and_size() {
        use std::io::{Seek, Write};
        use std::sync::Barrier;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let owner = prepare_ephemeral_processor_workspace("forge-version", "1.21.5")
            .expect("processor workspace");
        drop(
            owner
                .temporary_root
                .create_child_new("runtime")
                .expect("empty runtime"),
        );
        let temporary = owner.path().to_path_buf();
        let output_path = owner.workspace().temp_path().join("output.bin");
        let mut output = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&output_path)
            .expect("stable scratch output");
        output.write_all(&[0_u8; 4096]).expect("initial output");
        owner
            .workspace()
            .validate_live_bounds()
            .expect("initial bounds");

        let stop = AtomicBool::new(false);
        let writes = AtomicUsize::new(0);
        let ready = Barrier::new(2);
        let deadline = Instant::now() + Duration::from_secs(3);
        let (writer, failure, overlapping_observations) = std::thread::scope(|scope| {
            let writer = scope.spawn(|| -> std::io::Result<()> {
                ready.wait();
                for generation in 0..65_536 {
                    if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
                        break;
                    }
                    output.rewind()?;
                    output.write_all(&[(generation & 1) as u8])?;
                    writes.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            });
            ready.wait();
            let mut failure = None;
            let mut overlapping_observations = 0;
            for _ in 0..128 {
                if Instant::now() >= deadline {
                    break;
                }
                let before = writes.load(Ordering::Relaxed);
                let observed = owner.workspace().validate_live_bounds();
                if writes.load(Ordering::Relaxed) > before {
                    overlapping_observations += 1;
                }
                if let Err(error) = observed {
                    failure = Some(error);
                    break;
                }
            }
            stop.store(true, Ordering::Relaxed);
            (writer.join(), failure, overlapping_observations)
        });
        drop(output);
        let final_size = fs::metadata(&output_path).map(|metadata| metadata.len());
        let cleanup = owner.cleanup();

        writer
            .expect("joined scratch writer")
            .expect("scratch writes");
        cleanup.expect("ephemeral cleanup after live observation");
        assert!(!temporary.exists());
        assert_eq!(final_size.expect("final output size"), 4096);
        assert!(
            overlapping_observations > 0,
            "observe active content writes"
        );
        assert!(
            failure.is_none(),
            "in-bounds content writes were rejected: {failure:?}"
        );
    }

    #[test]
    fn live_bounds_admits_files_and_folders_that_come_and_go() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let owner = prepare_ephemeral_processor_workspace("forge-version", "1.21.5")
            .expect("processor workspace");
        drop(
            owner
                .temporary_root
                .create_child_new("runtime")
                .expect("empty runtime"),
        );
        let temporary = owner.workspace().temp_path().to_path_buf();
        // Settled files that a sample reads after the changing ones.
        for index in 0..64 {
            fs::write(temporary.join(format!("settled-{index}")), b"settled").expect("settled");
        }
        let stop = AtomicBool::new(false);
        let rounds = AtomicUsize::new(0);
        let (writer, failure, overlapping) = std::thread::scope(|scope| {
            let writer = scope.spawn(|| -> std::io::Result<()> {
                let folder = temporary.join("changing");
                let (part, output) = (folder.join("output.part"), folder.join("output"));
                while !stop.load(Ordering::Relaxed) {
                    fs::create_dir(&folder)?;
                    fs::write(&output, b"first")?;
                    fs::write(&part, b"second")?;
                    fs::rename(&part, &output)?;
                    fs::remove_file(&output)?;
                    fs::remove_dir(&folder)?;
                    rounds.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            });
            let mut failure = None;
            let mut overlapping = 0;
            let deadline = Instant::now() + Duration::from_secs(10);
            while failure.is_none()
                && overlapping < 256
                && !writer.is_finished()
                && Instant::now() < deadline
            {
                let before = rounds.load(Ordering::Relaxed);
                failure = owner.workspace().validate_live_bounds().err();
                overlapping += usize::from(rounds.load(Ordering::Relaxed) > before);
            }
            stop.store(true, Ordering::Relaxed);
            (writer.join(), failure, overlapping)
        });
        owner.cleanup().expect("ephemeral cleanup");

        writer.expect("joined writer").expect("undisturbed writer");
        assert!(failure.is_none(), "a change was refused: {failure:?}");
        assert!(overlapping > 0, "observe changes");
    }

    #[test]
    fn live_bounds_preserves_file_and_total_byte_limits() {
        for (count, size) in [(1, (128_u64 << 20) + 1), (5, 128_u64 << 20)] {
            let owner = prepare_ephemeral_processor_workspace("forge-version", "1.21.5")
                .expect("processor workspace");
            drop(
                owner
                    .temporary_root
                    .create_child_new("runtime")
                    .expect("empty runtime"),
            );
            let mut paths = Vec::new();
            for index in 0..count {
                let path = owner
                    .workspace()
                    .temp_path()
                    .join(format!("large-{index}.bin"));
                fs::File::create(&path)
                    .expect("bounded fixture file")
                    .set_len(size)
                    .expect("sparse oversized fixture");
                paths.push(path);
            }
            let observed = owner.workspace().validate_live_bounds();
            for path in paths {
                fs::remove_file(path).expect("remove sparse fixture");
            }
            owner.cleanup().expect("ephemeral cleanup");
            assert!(observed.is_err(), "oversized live tree must be rejected");
        }
    }

    #[cfg(unix)]
    #[test]
    fn live_bounds_refuses_symbolic_and_hard_links() {
        for symbolic in [true, false] {
            let owner = prepare_ephemeral_processor_workspace("forge-version", "1.21.5")
                .expect("processor workspace");
            drop(
                owner
                    .temporary_root
                    .create_child_new("runtime")
                    .expect("empty runtime"),
            );
            let target = owner.workspace().home_path().join("target.bin");
            let alias = owner.workspace().temp_path().join("alias.bin");
            fs::write(&target, b"scratch").expect("link target");
            if symbolic {
                std::os::unix::fs::symlink(&target, &alias).expect("symbolic alias");
            } else {
                fs::hard_link(&target, &alias).expect("hard-linked alias");
            }
            let observed = owner.workspace().validate_live_bounds();
            fs::remove_file(alias).expect("remove alias before cleanup");
            owner.cleanup().expect("ephemeral cleanup");
            assert!(observed.is_err(), "linked live tree must be rejected");
        }
    }

    #[test]
    fn live_bounds_refuses_replaced_stage_directory() {
        let owner = prepare_ephemeral_processor_workspace("forge-version", "1.21.5")
            .expect("processor workspace");
        drop(
            owner
                .temporary_root
                .create_child_new("runtime")
                .expect("empty runtime"),
        );
        let displaced = tempfile::tempdir_in(crate::test_temp_root()).expect("displaced stage");
        let original = owner.path().join("processor-stage");
        let saved = displaced.path().join("stage");
        if fs::rename(&original, &saved).is_err() {
            assert!(!saved.exists());
            owner.workspace().validate_live_bounds().unwrap();
            drop((owner.workspace, owner.temporary_root));
            fs::rename(&original, &saved).unwrap();
            fs::rename(saved, original).unwrap();
            owner.temporary.close().unwrap();
            return;
        }
        fs::create_dir(&original).expect("replacement stage at original name");
        let observed = owner.workspace().validate_live_bounds();
        fs::remove_dir(&original).expect("remove empty replacement stage");
        fs::rename(saved, original).expect("restore bound stage for cleanup");
        owner.cleanup().expect("ephemeral cleanup");
        assert!(observed.is_err(), "replaced bound stage must be rejected");
    }

    #[tokio::test]
    async fn ephemeral_processor_workspace_has_canonical_authenticated_layout() {
        let owner = prepare_ephemeral_processor_workspace("forge-version", "1.21.5")
            .expect("processor workspace");
        let temporary = owner.path().to_path_buf();
        let stage = temporary.join("processor-stage");
        let processor = owner.workspace();

        assert_eq!(processor.root_path(), stage.join("root"));
        assert_eq!(processor.libraries_path(), stage.join("root/libraries"));
        assert_eq!(processor.version_path(), stage.join("root/versions/1.21.5"));
        assert_eq!(
            processor.processor_data_path(),
            stage.join("root/processor-data")
        );
        assert_eq!(processor.home_path(), stage.join("home"));
        assert_eq!(processor.temp_path(), stage.join("tmp"));
        assert_eq!(processor.installer_path(), stage.join("root/installer.jar"));

        let library = PortableRelativePath::new("example/library.jar").expect("library path");
        let version = PortableRelativePath::new("client.jar").expect("version path");
        let data = PortableRelativePath::new("patches/client.bin").expect("data path");
        processor
            .write_library_exact(&library, b"library")
            .await
            .expect("library write");
        processor
            .write_version_exact(&version, b"client")
            .await
            .expect("version write");
        processor
            .write_processor_data_exact(&data, b"patch")
            .await
            .expect("data write");
        processor
            .write_installer_exact(b"installer")
            .await
            .expect("installer write");
        fs::write(processor.home_path().join("home-state"), b"scratch").expect("home scratch");
        fs::write(processor.temp_path().join("temp-state"), b"scratch").expect("temp scratch");

        processor
            .ensure_temp_parent(&library)
            .expect("output parent");
        fs::write(processor.temp_path().join(library.as_str()), b"output")
            .expect("processor output");
        let output_sha1: [u8; 20] = Sha1::digest(b"output").into();
        assert_eq!(
            processor
                .read_temp_authenticated(&library, Some(6), &output_sha1)
                .unwrap(),
            b"output"
        );
        assert!(
            processor
                .read_temp_authenticated(&library, Some(5), &output_sha1)
                .is_err()
        );
        assert!(
            processor
                .read_temp_authenticated(&library, Some(6), &[0; 20])
                .is_err()
        );

        let library_sha1: [u8; 20] = Sha1::digest(b"library").into();
        assert_eq!(
            processor
                .read_library_authenticated(&library, Some(7), &library_sha1)
                .expect("authenticated library"),
            b"library"
        );
        let version_sha1: [u8; 20] = Sha1::digest(b"client").into();
        assert_eq!(
            processor
                .read_version_authenticated(&version, Some(6), &version_sha1)
                .expect("authenticated version"),
            b"client"
        );
        let root_snapshot = processor.snapshot_root().expect("root snapshot");
        assert!(
            root_snapshot
                .files()
                .contains_key(&PortableRelativePath::new("installer.jar").expect("installer path"))
        );
        let stage_snapshot = processor.snapshot_stage().expect("stage snapshot");
        assert!(
            stage_snapshot
                .files()
                .contains_key(&PortableRelativePath::new("home/home-state").expect("home path"))
        );
        assert!(
            stage_snapshot
                .files()
                .contains_key(&PortableRelativePath::new("tmp/temp-state").expect("temp path"))
        );

        processor.clear_scratch().expect("clear scratch");
        assert_eq!(
            fs::read_dir(processor.home_path())
                .expect("home directory")
                .count(),
            0
        );
        assert_eq!(
            fs::read_dir(processor.temp_path())
                .expect("temp directory")
                .count(),
            0
        );
        owner.workspace().revalidate().expect("revalidated owner");
        owner.cleanup().expect("ephemeral cleanup");
        assert!(!temporary.exists());
    }

    #[test]
    fn ephemeral_processor_workspace_starts_fresh_and_closes_completely() {
        let owner = prepare_ephemeral_processor_workspace("forge-version", "1.20.1")
            .expect("processor workspace");
        let temporary = owner.path().to_path_buf();
        let snapshot = owner.workspace().snapshot_stage().expect("fresh snapshot");
        let directories = snapshot
            .directories()
            .iter()
            .map(|path| path.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            directories,
            vec![
                "home",
                "root",
                "root/libraries",
                "root/processor-data",
                "root/versions",
                "root/versions/1.20.1",
                "tmp",
            ]
        );
        owner.cleanup().expect("ephemeral cleanup");
        assert!(!temporary.exists());
    }
}
