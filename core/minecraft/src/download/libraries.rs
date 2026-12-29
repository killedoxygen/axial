//! The libraries that a version needs on this computer.

use super::DownloadError;
use crate::files::Wanted;
use crate::launch::{Library, LibraryArtifact, maven_to_path};
use crate::portable_path::PortableRelativePath;
use crate::rules::{Environment, evaluate_rules, is_native_library, native_name_matches_env};
use std::collections::BTreeMap;

/// Below `libraries`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LibraryFile {
    pub path: PortableRelativePath,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    pub is_native: bool,
}

impl LibraryFile {
    pub fn wanted(self) -> Wanted {
        Wanted {
            path: format!("libraries/{}", self.path.as_str()),
            url: self.url,
            sha1: self.sha1,
            size: self.size,
            ..Wanted::default()
        }
    }
}

pub(crate) fn library_files(
    libraries: &[Library],
    env: &Environment,
) -> Result<Vec<LibraryFile>, DownloadError> {
    let mut files = BTreeMap::<PortableRelativePath, LibraryFile>::new();
    for library in libraries {
        let is_other =
            is_native_library(&library.name) && !native_name_matches_env(&library.name, env);
        if is_other || !evaluate_rules(&library.rules, env) {
            continue;
        }
        let jar = library.downloads.as_ref();
        let jar = jar.and_then(|downloads| downloads.artifact.as_ref());
        let jar = (library.natives.is_empty() || jar.is_some())
            .then(|| library_file(library, &library.name, jar, false));
        let native = library
            .native_classifier(env)
            .map(|(name, jar)| library_file(library, &name, jar, true));
        for file in jar.into_iter().chain(native) {
            let file = file?;
            let Some(present) = files.get(&file.path) else {
                files.insert(file.path.clone(), file);
                continue;
            };
            // Two libraries can name one file, and only one of them its hash.
            if present.sha1.is_none() {
                files.insert(file.path.clone(), file);
            } else if file.sha1.is_some() && file.sha1 != present.sha1 {
                return Err(DownloadError::metadata("a library has two checksums"));
            }
        }
    }
    Ok(files.into_values().collect())
}

fn library_file(
    library: &Library,
    name: &str,
    jar: Option<&LibraryArtifact>,
    is_native: bool,
) -> Result<LibraryFile, DownloadError> {
    let path = match jar {
        Some(jar) => PortableRelativePath::new_exact(&jar.path),
        None => PortableRelativePath::from_path(&maven_to_path(name)),
    };
    let path = path.map_err(|_| DownloadError::metadata("a library has an invalid path"))?;
    let url = match jar {
        Some(jar) => jar.url.trim().to_owned(),
        None => {
            let server = Some(library.url.as_str()).filter(|url| !url.is_empty());
            let server = server.unwrap_or("https://libraries.minecraft.net");
            format!("{}/{}", server.trim_end_matches('/'), path.as_str())
        }
    };
    // What stands beside the name belongs to the jar for every system.
    let (mut hashes, mut size) = match jar {
        Some(jar) => (vec![jar.sha1.trim()], jar.size),
        None => (Vec::new(), 0),
    };
    if !is_native {
        hashes.push(library.sha1.trim());
        hashes.extend(library.checksums.first().map(|sha1| sha1.trim()));
        size = if size > 0 { size } else { library.size };
    }
    let sha1 = hashes.into_iter().find(|sha1| !sha1.is_empty());
    Ok(LibraryFile {
        path,
        url,
        sha1: sha1.map(str::to_ascii_lowercase),
        size: u64::try_from(size).ok().filter(|size| *size > 0),
        is_native,
    })
}
