//! Installs a runtime into its folder. Files that are right stay, so an installation that was
//! interrupted goes on where it stopped.

use super::folder::{ManagedRuntimeCache, ManagedRuntimeComponent};
use super::manifest::{CATALOG, RuntimeList};
use super::{preferred_runtime_component, zulu};
use crate::download::DownloadError;
use crate::fetch::{self, Hash, Want};
use crate::files::{GameFolder, in_parallel};
use crate::launch::{JAVA_RUNTIMES, JavaVersion};
use axial_resource::process_physical_work;
use std::io;
use std::path::PathBuf;

enum Source {
    List(RuntimeList),
    Archive(zulu::Archive),
}

impl ManagedRuntimeCache {
    /// Installs the runtime that these games need, or repairs it. `done` gets how much of how
    /// much is ready.
    pub async fn install(
        &self,
        java: &JavaVersion,
        catalog: Option<&str>,
        done: impl Fn(usize, usize) + Sync,
    ) -> Result<(), DownloadError> {
        let component = self.offered(java)?;
        let folder = component.folder().await;
        let source = source(&component, catalog).await?;
        let installed = component.list();
        let is_current = match &source {
            Source::List(list) => installed.as_ref() == Some(list),
            Source::Archive(archive) => installed.is_some_and(|it| it.is_from(&archive.url)),
        };
        // A newer build waits until no game uses this one.
        if (is_current || process_physical_work().has_running_activity())
            && is_right(&component).await?
        {
            return Ok(());
        }
        let list = match source {
            Source::List(list) => {
                let wanted = list.wanted();
                let total = wanted.len();
                // An older build stays usable until the whole new one is here.
                let is_update = component.is_installed();
                if is_update {
                    let report = |ready| done(ready, total);
                    folder.prepare(wanted.clone(), report).await?;
                }
                let kept = list.clone();
                let begun = component.clone();
                let begin = move |_: &GameFolder| begun.begin().and_then(|()| begun.sweep(&kept));
                folder.run(begin).await?;
                let report = |ready| {
                    if !is_update {
                        done(ready, total);
                    }
                };
                folder.bring(wanted, report).await?;
                list
            }
            Source::Archive(archive) => {
                let part = download_archive(&folder, &archive).await?;
                done(1, 2);
                let begun = component.clone();
                let unpack = move |folder: &GameFolder| {
                    begun.begin()?;
                    begun.sweep(&RuntimeList::default())?;
                    archive.unpack(&part, folder)
                };
                folder.run(unpack).await?
            }
        };
        list.check()?;
        let finish = move |folder: &GameFolder| {
            component.arrange(&list)?;
            folder.remove_parts()?;
            component.finish(&list)
        };
        folder.run(finish).await
    }

    /// Downloads a missing runtime, but leaves it to `install` to put it in its place.
    pub async fn prepare(
        &self,
        java: &JavaVersion,
        catalog: Option<&str>,
    ) -> Result<(), DownloadError> {
        let component = self.offered(java)?;
        if component.is_installed() {
            return Ok(());
        }
        let folder = component.folder().await;
        match source(&component, catalog).await? {
            Source::List(list) => folder.prepare(list.wanted(), |_| ()).await,
            Source::Archive(archive) => download_archive(&folder, &archive).await.map(|_| ()),
        }
    }

    /// Removes what unfinished downloads left.
    pub async fn clear_parts(&self) -> Result<(), DownloadError> {
        for (component, _) in JAVA_RUNTIMES {
            if let Some(component) = self.component(component) {
                component.folder().await.clear_parts().await?;
            }
        }
        Ok(())
    }

    fn offered(&self, java: &JavaVersion) -> Result<ManagedRuntimeComponent, DownloadError> {
        let name = preferred_runtime_component(java);
        self.component(&name).ok_or_else(|| unavailable(&name))
    }
}

fn unavailable(component: &str) -> DownloadError {
    DownloadError::JavaUnavailable {
        component: component.to_owned(),
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
    }
}

/// Mojang's Java 8 is too old for some games and does not exist for Apple Silicon.
async fn source(
    component: &ManagedRuntimeComponent,
    catalog: Option<&str>,
) -> Result<Source, DownloadError> {
    let name = component.component();
    if name == zulu::COMPONENT && catalog.is_none() {
        let archive = zulu::archive().ok_or_else(|| unavailable(name))?;
        return Ok(Source::Archive(archive));
    }
    let list = RuntimeList::fetch(name, catalog.unwrap_or(CATALOG)).await?;
    Ok(Source::List(list))
}

async fn is_right(component: &ManagedRuntimeComponent) -> Result<bool, DownloadError> {
    let component = component.clone();
    in_parallel(move |_| component.verified().is_some()).await
}

async fn download_archive(
    folder: &GameFolder,
    archive: &zulu::Archive,
) -> Result<PathBuf, DownloadError> {
    let part = folder.part("archive")?;
    let want = Want::new(&archive.url, archive.size)
        .size(Some(archive.size))
        .hash(Hash::from_hex(archive.sha256));
    fetch::download(&want, &part, |_| ()).await?;
    Ok(part)
}

impl ManagedRuntimeComponent {
    async fn folder(&self) -> GameFolder {
        GameFolder::open(self.root_path().to_owned(), [], false).await
    }

    /// Removes what does not belong to this list, except for downloads.
    fn sweep(&self, list: &RuntimeList) -> io::Result<()> {
        std::fs::create_dir_all(self.root_path())?;
        let mut folders = vec![String::new()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(self.root_path().join(&folder))? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if folder.is_empty() && name == "downloads" {
                    continue;
                }
                let path = format!("{folder}{name}");
                let is_folder = entry.file_type()?.is_dir();
                match list.has(&path, is_folder) {
                    true if is_folder => folders.push(path + "/"),
                    true => (),
                    false if is_folder => axial_fs::remove_tree(&entry.path())?,
                    false => std::fs::remove_file(entry.path())?,
                }
            }
        }
        Ok(())
    }

    /// Makes the empty folders and the links.
    fn arrange(&self, list: &RuntimeList) -> io::Result<()> {
        for folder in list.folders() {
            std::fs::create_dir_all(self.root_path().join(folder))?;
        }
        #[cfg(unix)]
        for (path, target) in list.links() {
            let path = self.root_path().join(path);
            match std::fs::read_link(&path) {
                Ok(present) if present == std::path::Path::new(target) => continue,
                Ok(_) => std::fs::remove_file(&path)?,
                Err(_) => (),
            }
            std::os::unix::fs::symlink(target, path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::folder::JAVA;
    use crate::test_server::{Server, serve_files};
    use std::sync::Mutex;

    /// A file that is listed, but can't be downloaded.
    const GONE: &str = "lib/gone";

    /// Mojang's catalog with one runtime of these files, the program first.
    fn offer(files: &[(&str, &[u8])]) -> Server {
        serve_files(|origin| {
            let mut list = RuntimeList::default();
            let mut served = Vec::new();
            for (index, (path, bytes)) in files.iter().enumerate() {
                let url = format!("/file{index}");
                list.add_file(path, bytes, index == 0, &format!("{origin}{url}"));
                if *path != GONE {
                    served.push((url, bytes.to_vec()));
                }
            }
            // Only the lists for other systems than Windows have links.
            if cfg!(unix) {
                list.add_link("legal/link", "text".into());
            }
            let list = list.bytes();
            let offer = serde_json::json!({"java-runtime-delta": [{"manifest": {
                "url": format!("{origin}/list"),
                "sha1": sha1(&list),
                "size": list.len(),
            }}]});
            let catalog = serde_json::json!({
                "windows-x64": offer, "mac-os-arm64": offer, "mac-os": offer, "linux": offer,
            });
            served.push(("/list".into(), list));
            served.push(("/all".into(), serde_json::to_vec(&catalog).unwrap()));
            served
        })
    }

    fn sha1(bytes: &[u8]) -> String {
        use sha1::Digest;
        hex::encode(sha1::Sha1::digest(bytes))
    }

    #[tokio::test]
    async fn a_runtime_is_repaired_and_updated_file_by_file() {
        let cache = ManagedRuntimeCache::isolated_for_test().unwrap();
        let files: [(&str, &[u8]); 3] =
            [(JAVA, b"java"), ("lib/a", b"one"), ("legal/text", b"text")];
        let server = offer(&files);
        let java = JavaVersion {
            component: "java-runtime-delta".into(),
            major_version: 21,
        };
        let catalog = server.url("/all");
        let progress = Mutex::new(Vec::new());
        let done = |ready, total| progress.lock().unwrap().push((ready, total));
        cache.install(&java, Some(&catalog), done).await.unwrap();
        let installed = cache.component_for(&java).unwrap();
        let build = installed.verified().expect("installed");
        let at = |path: &str| installed.root_path().join(path);
        #[cfg(unix)]
        assert_eq!(std::fs::read(at("legal/link")).unwrap(), b"text");
        assert_eq!(*progress.lock().unwrap(), [(0, 3), (1, 3), (2, 3), (3, 3)]);
        assert!(!at("downloads").exists());

        // Only what is wrong is downloaded again, and what does not belong there goes.
        std::fs::write(at("lib/a"), b"two").unwrap();
        std::fs::write(at("lib/extra"), b"").unwrap();
        assert!(installed.verified().is_none());
        let asked = server.paths().len();
        cache
            .install(&java, Some(&catalog), |_, _| ())
            .await
            .unwrap();
        assert_eq!(server.paths()[asked..], ["/all", "/list", "/file1"]);
        assert_eq!(installed.verified(), Some(build));
        assert!(!at("lib/extra").exists());

        // An update that breaks off leaves the installed build as it was.
        let broken = offer(&[(JAVA, b"java"), ("legal/text", b"half"), (GONE, b"")]);
        cache
            .install(&java, Some(&broken.url("/all")), |_, _| ())
            .await
            .unwrap_err();
        assert_eq!(installed.verified(), Some(build));

        let newer = offer(&[(JAVA, b"java"), ("legal/text", b"new")]);
        cache
            .install(&java, Some(&newer.url("/all")), |_, _| ())
            .await
            .unwrap();
        assert_eq!(newer.paths(), ["/all", "/list", "/file1"]);
        assert_ne!(installed.verified(), Some(build));
        assert!(!at("lib").exists());
    }

    #[tokio::test]
    #[ignore = "downloads the real Java 8 from Azul"]
    async fn the_real_java_8_runs() {
        let cache = ManagedRuntimeCache::isolated_for_test().unwrap();
        let java = JavaVersion {
            component: zulu::COMPONENT.into(),
            major_version: 8,
        };
        cache.install(&java, None, |_, _| ()).await.unwrap();
        let installed = cache.component_for(&java).unwrap();
        assert!(installed.verified().is_some());
        let java = installed.java_executable_path();
        let probe = crate::runtime::probe_java(&java, std::future::pending());
        assert_eq!(probe.await.unwrap().info().major, 8);
    }
}
