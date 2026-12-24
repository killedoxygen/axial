//! One disposable folder for tools that write their own files. Only what its
//! owner publishes outlives it, and an interrupted run leaves it for the next.

use super::*;

const PARENT: &str = "compiled";
const NAME: &str = "workspace";
const UNUSED: &str = "unused";
/// Everything that this folder publishes. Other files in it are not ours.
const EXTENSIONS: [&str; 4] = ["jar", "json", "jsa", "tab"];
/// Java maps no larger file at once.
const MAX_OUTPUT_BYTES: u64 = i32::MAX as u64;

pub struct ManagedWorkspace {
    operation: ManagedLibraryOperation,
    parent: ManagedDir,
    directory: Option<ManagedDir>,
}

impl ManagedLibraryOperation {
    /// Where `workspace` puts its folder, inside the library.
    pub const WORKSPACE: &str = "compiled/workspace";

    /// An empty folder. The caller runs one tool at a time.
    pub fn workspace(&self) -> io::Result<ManagedWorkspace> {
        let parent = self
            .managed_directory()
            .and_then(|root| root.open_or_create_child(PARENT))
            .map_err(loader_io)?;
        if let Some(stale) = parent.open_child_if_exists(NAME).map_err(loader_io)? {
            parent.remove_child_tree(NAME, stale).map_err(loader_io)?;
        }
        let directory = parent.create_child_new(NAME).map_err(loader_io)?;
        Ok(ManagedWorkspace {
            operation: self.clone(),
            parent,
            directory: Some(directory),
        })
    }

    /// Keeps published files from `sweep_published` while a command names them.
    /// Refuses without waiting when one of them is leaving. Open the files only
    /// after this.
    pub fn use_published(
        &self,
        names: impl IntoIterator<Item = String>,
    ) -> io::Result<PublishedUse> {
        let mut hold = PublishedUse {
            published: self.authority.published.clone(),
            names: Vec::new(),
        };
        let mut state = self.authority.published.state();
        for name in names {
            if state.leaving.contains(&name) {
                drop(state);
                return Err(io::ErrorKind::NotFound.into());
            }
            *state.used.entry(name.clone()).or_default() += 1;
            hold.names.push(name);
        }
        drop(state);
        Ok(hold)
    }

    /// Removes published files that nothing refers to any more. The caller asks
    /// for this between its own publications, never during one. A file in use
    /// stays for a later pass. The others leave as one folder, because removing
    /// a single file reads all of it first.
    pub fn sweep_published(&self, keep: impl Fn(&str) -> bool) -> io::Result<()> {
        let root = self.managed_directory().map_err(loader_io)?;
        let Some(parent) = root.open_child_if_exists(PARENT).map_err(loader_io)? else {
            return Ok(());
        };
        let mut unused = parent.open_child_if_exists(UNUSED).map_err(loader_io)?;
        let mut leaving = Leaving {
            published: &self.authority.published,
            names: Vec::new(),
        };
        // An interrupted move only brings its file back for the next pass.
        let mut syncs = ManagedDeferredDirectorySyncs::default();
        for name in parent
            .entries_bounded(MAX_MANAGED_DIRECTORY_ENTRIES)
            .map_err(loader_io)?
        {
            let Some(name) = name.to_str().filter(|name| {
                let extension = name.rsplit_once('.').map(|(_, extension)| extension);
                extension.is_some_and(|extension| EXTENSIONS.contains(&extension))
                    && !keep(name)
                    && leaving.admit(name)
            }) else {
                continue;
            };
            let Some(mut guard) = parent.inspect_regular_file(name).map_err(loader_io)? else {
                continue;
            };
            let folder = match &unused {
                Some(folder) => folder,
                None => unused.insert(parent.create_child_new(UNUSED).map_err(loader_io)?),
            };
            let _ = parent.rename_guarded_file_no_replace_deferring_sync(
                name, &mut guard, folder, name, &mut syncs,
            );
        }
        unused.map_or(Ok(()), |unused| {
            parent.remove_child_tree(UNUSED, unused).map_err(loader_io)
        })
    }
}

/// Which published files a command names and which are leaving. No file is ever
/// both, and nobody holds the lock during file work.
#[derive(Default)]
pub(super) struct Published(Mutex<PublishedState>);

#[derive(Default)]
struct PublishedState {
    used: HashMap<String, usize>,
    leaving: BTreeSet<String>,
}

impl Published {
    fn state(&self) -> MutexGuard<'_, PublishedState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Published files that must stay, until this is dropped.
pub struct PublishedUse {
    published: Arc<Published>,
    names: Vec<String>,
}

impl Drop for PublishedUse {
    fn drop(&mut self) {
        let mut state = self.published.state();
        for name in &self.names {
            if let Some(count) = state.used.get_mut(name) {
                *count -= 1;
                if *count == 0 {
                    state.used.remove(name);
                }
            }
        }
    }
}

struct Leaving<'a> {
    published: &'a Published,
    names: Vec<String>,
}

impl Leaving<'_> {
    fn admit(&mut self, name: &str) -> bool {
        let mut state = self.published.state();
        let admitted = !state.used.contains_key(name) && state.leaving.insert(name.to_owned());
        drop(state);
        if admitted {
            self.names.push(name.to_owned());
        }
        admitted
    }
}

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        let mut state = self.published.state();
        for name in &self.names {
            state.leaving.remove(name);
        }
    }
}

impl ManagedWorkspace {
    fn directory(&self) -> &ManagedDir {
        self.directory.as_ref().expect("open workspace")
    }

    /// Moves a finished file beside the other compiled content, under its digest.
    pub fn publish(&self, name: &str, extension: &str) -> io::Result<(String, ManagedLibraryFile)> {
        let directory = self.directory();
        let mut guard = directory
            .inspect_regular_file(name)
            .map_err(loader_io)?
            .filter(|guard| guard.size() > 0)
            .ok_or_else(|| io::Error::other("the tool wrote no output"))?;
        let digest = hex::encode(
            directory
                .sha256_guarded_file_bytes(name, &guard, MAX_OUTPUT_BYTES)
                .map_err(loader_io)?,
        );
        let published = format!("{digest}.{extension}");
        let guard = match self
            .parent
            .inspect_regular_file(&published)
            .map_err(loader_io)?
        {
            Some(existing)
                if hex::encode(
                    self.parent
                        .sha256_guarded_file_bytes(&published, &existing, MAX_OUTPUT_BYTES)
                        .map_err(loader_io)?,
                ) == digest =>
            {
                existing
            }
            Some(_) => return Err(io::Error::other("compiled content changed")),
            None => {
                directory
                    .rename_guarded_file_no_replace(name, &mut guard, &self.parent, &published)
                    .map_err(|_| io::Error::other("compiled content could not be published"))?;
                guard
            }
        };
        Ok((
            digest,
            ManagedLibraryFile {
                operation: self.operation.clone(),
                directory: self.parent.clone(),
                name: published,
                guard,
            },
        ))
    }

    /// Moves a finished folder to an unused name elsewhere in the library.
    pub fn release(
        &self,
        source: &PortableRelativePath,
        destination: &PortableRelativePath,
    ) -> io::Result<()> {
        let open = |root: &ManagedDir, path: &PortableRelativePath| {
            let mut directory = root.clone();
            let mut names = path.as_str().split('/').peekable();
            while let Some(name) = names.next() {
                if names.peek().is_none() {
                    return Ok((directory, name.to_owned()));
                }
                directory = directory.open_child(name).map_err(loader_io)?;
            }
            Err(io::Error::from(io::ErrorKind::InvalidInput))
        };
        let (source, name) = open(self.directory(), source)?;
        let (destination, target) = open(
            &self.operation.managed_directory().map_err(loader_io)?,
            destination,
        )?;
        let child = source.open_child(&name).map_err(loader_io)?;
        source
            .move_child_guarded_no_replace(&name, child, &destination, &target)
            .map(drop)
            .map_err(|_| io::Error::other("the folder could not be moved"))
    }

    fn remove(&mut self) -> io::Result<()> {
        self.directory.take().map_or(Ok(()), |directory| {
            self.parent
                .remove_child_tree(NAME, directory)
                .map_err(loader_io)
        })
    }

    /// Blocking I/O. Dropping an open workspace does the same without a result.
    pub fn clear(mut self) -> io::Result<()> {
        self.remove()
    }
}

impl Drop for ManagedWorkspace {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative(path: &str) -> PortableRelativePath {
        PortableRelativePath::new_exact(path).unwrap()
    }

    #[test]
    fn only_published_content_outlives_a_workspace() {
        let temp = tempfile::tempdir_in(crate::test_temp_root()).unwrap();
        let root = ManagedLibraryRoot::open_for_test(temp.path()).unwrap();
        let op = root.try_acquire().unwrap();
        let folder = temp.path().join(ManagedLibraryOperation::WORKSPACE);
        let compiled = folder.parent().unwrap();

        std::fs::create_dir_all(folder.join("left/over")).unwrap();
        let workspace = op.workspace().unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);

        for (name, bytes) in [("table", "linked"), ("again", "linked"), ("empty", "")] {
            std::fs::write(folder.join(name), bytes).unwrap();
        }
        let (digest, file) = workspace.publish("table", "tab").unwrap();
        assert_eq!(digest, hex::encode(Sha256::digest("linked")));
        assert_eq!(file.read_bounded(6).unwrap(), b"linked");
        // Windows removes no folder whose files are open, so a pass needs them closed.
        drop(file);
        assert_eq!(workspace.publish("again", "tab").unwrap().0, digest);
        assert!(workspace.publish("empty", "tab").is_err());

        std::fs::create_dir_all(folder.join("game/.cache/jars")).unwrap();
        std::fs::create_dir_all(temp.path().join("instances/first")).unwrap();
        let destination = relative("instances/first/.cache");
        workspace
            .release(&relative("game/.cache"), &destination)
            .unwrap();
        assert!(temp.path().join("instances/first/.cache/jars").is_dir());
        std::fs::create_dir_all(folder.join("game/.cache/other")).unwrap();
        assert!(
            workspace
                .release(&relative("game/.cache"), &destination)
                .is_err()
        );
        assert!(!temp.path().join("instances/first/.cache/other").exists());

        workspace.clear().unwrap();
        assert!(!folder.exists());
        let left = || {
            let names = std::fs::read_dir(compiled).unwrap();
            let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
            names.collect::<BTreeSet<_>>()
        };
        let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let names = ["kept.jar", "old.jar", "old.json", "notes.md"];
        for name in names {
            std::fs::write(compiled.join(name), name).unwrap();
        }
        // The next pass finishes one that was interrupted.
        std::fs::create_dir(compiled.join(UNUSED)).unwrap();
        std::fs::write(compiled.join(UNUSED).join("old.tab"), "old").unwrap();
        let keep = |name: &str| name == "kept.jar";

        let first = op.use_published(["old.jar".to_owned()]).unwrap();
        let second = op.use_published(["old.jar".to_owned()]).unwrap();
        drop(first);
        op.sweep_published(keep).unwrap();
        assert_eq!(left(), set(&["kept.jar", "notes.md", "old.jar"]));
        drop(second);
        op.sweep_published(keep).unwrap();
        assert_eq!(left(), set(&["kept.jar", "notes.md"]));
    }

    #[test]
    fn a_leaving_file_is_refused_until_the_pass_ends() {
        let temp = tempfile::tempdir_in(crate::test_temp_root()).unwrap();
        let root = ManagedLibraryRoot::open_for_test(temp.path()).unwrap();
        let op = root.try_acquire().unwrap();
        let compiled = temp.path().join(PARENT);
        std::fs::create_dir(&compiled).unwrap();
        for name in ["a.jar", "b.jar"] {
            std::fs::write(compiled.join(name), name).unwrap();
        }
        let refused = std::cell::RefCell::new(Vec::new());
        let other = root.try_acquire().unwrap();
        // The second question comes while the first file is already leaving.
        op.sweep_published(|_| {
            let asked = ["a.jar", "b.jar"].map(|name| other.use_published([name.into()]).is_err());
            refused.borrow_mut().push(asked);
            false
        })
        .unwrap();
        let refused = refused.into_inner();
        assert_eq!(refused[0], [false, false]);
        assert_eq!(refused[1].iter().filter(|refused| **refused).count(), 1);
        assert_eq!(std::fs::read_dir(&compiled).unwrap().count(), 0);
        for name in ["a.jar", "b.jar"] {
            assert!(other.use_published([name.into()]).is_ok());
        }
    }
}
