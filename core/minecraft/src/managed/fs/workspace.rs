//! One disposable folder for tools that write their own files. Only what its
//! owner publishes outlives it, and an interrupted run leaves it for the next.

use super::*;

const PARENT: &str = "compiled";
const NAME: &str = "workspace";
const UNUSED: &str = "unused";
const MAX_OUTPUT_BYTES: u64 = 1 << 30;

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

    /// Removes published outputs that nothing refers to any more. They leave as
    /// one folder, because removing a single file reads all of it first. A file
    /// that a running game still maps can stay for a later pass.
    pub fn sweep_compiled(&self, keep: impl Fn(&str) -> bool) -> io::Result<()> {
        let root = self.managed_directory().map_err(loader_io)?;
        let Some(parent) = root.open_child_if_exists(PARENT).map_err(loader_io)? else {
            return Ok(());
        };
        let mut unused = parent.open_child_if_exists(UNUSED).map_err(loader_io)?;
        for name in parent
            .entries_bounded(MAX_MANAGED_DIRECTORY_ENTRIES)
            .map_err(loader_io)?
        {
            let Some(name) = name
                .to_str()
                .filter(|name| ![NAME, UNUSED].contains(name) && !keep(name))
            else {
                continue;
            };
            let Some(mut guard) = parent.inspect_regular_file(name).map_err(loader_io)? else {
                continue;
            };
            let folder = match &unused {
                Some(folder) => folder,
                None => unused.insert(parent.create_child_new(UNUSED).map_err(loader_io)?),
            };
            let _ = parent.rename_guarded_file_no_replace(name, &mut guard, folder, name);
        }
        unused.map_or(Ok(()), |unused| {
            parent.remove_child_tree(UNUSED, unused).map_err(loader_io)
        })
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
        std::fs::write(compiled.join("other.jar"), "kept").unwrap();
        // The next pass finishes one that was interrupted.
        std::fs::create_dir(compiled.join(UNUSED)).unwrap();
        std::fs::write(compiled.join(UNUSED).join("old.tab"), "old").unwrap();
        let left = || {
            let names = std::fs::read_dir(compiled).unwrap();
            let names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
            names
        };
        assert_eq!(left().len(), 3);
        for _ in 0..2 {
            op.sweep_compiled(|name| !name.ends_with(".tab")).unwrap();
            assert_eq!(left(), ["other.jar"]);
        }
    }
}
