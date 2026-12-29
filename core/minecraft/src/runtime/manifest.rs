//! The list of files that a runtime consists of: Mojang's own, or one of the same kind that
//! Axial makes from an archive.

use super::folder::JAVA;
use crate::download::DownloadError;
use crate::fetch::{self, Hash, Want};
use crate::files::{GameFile, Packed, Wanted};
use crate::portable_path::PortableRelativePath;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) const CATALOG: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const MAX_LIST: u64 = 16 << 20;
const MAX_ENTRIES: usize = 4096;
const MAX_TOTAL: u64 = 512 << 20;
pub(super) const MAX_FILE: u64 = 128 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RuntimeList {
    files: BTreeMap<String, Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default)]
    executable: bool,
    #[serde(default)]
    downloads: Option<Downloads>,
    #[serde(default)]
    target: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Directory,
    File,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Downloads {
    raw: Download,
    #[serde(default)]
    lzma: Option<Download>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Download {
    url: String,
    sha1: String,
    size: u64,
}

type Catalog = HashMap<String, HashMap<String, Vec<Offer>>>;

#[derive(Deserialize)]
struct Offer {
    manifest: Download,
}

fn invalid(what: &'static str) -> DownloadError {
    DownloadError::metadata(what)
}

impl RuntimeList {
    /// Mojang's current list for this computer.
    pub(super) async fn fetch(component: &str, catalog: &str) -> Result<Self, DownloadError> {
        let catalog = fetch::fetch(&Want::new(catalog, MAX_LIST)).await?;
        let catalog: Catalog = serde_json::from_slice(&catalog)?;
        let platform = platform(std::env::consts::OS, std::env::consts::ARCH);
        let offer = offer(&catalog, component, &platform)?;
        let hash = Hash::from_hex(&offer.sha1).filter(|hash| matches!(hash, Hash::Sha1(_)));
        let want = Want::new(&offer.url, MAX_LIST)
            .size(Some(offer.size))
            .hash(Some(
                hash.ok_or(invalid("the list of Java has no checksum"))?,
            ));
        let list: Self = serde_json::from_slice(&fetch::fetch(&want).await?)?;
        list.check()?;
        Ok(list)
    }

    pub(super) fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("a list of names can be written")
    }

    /// Refuses a list that would write outside its folder or not fit into one.
    pub(super) fn check(&self) -> Result<(), DownloadError> {
        let mut names = HashSet::new();
        let mut total = 0_u64;
        for (path, entry) in &self.files {
            let name = PortableRelativePath::new_exact(path)
                .map_err(|_| invalid("a file of Java has an unsafe name"))?;
            let is_below_a_file = parents(path).any(|parent| {
                let parent = self.files.get(parent);
                parent.is_some_and(|parent| parent.kind != Kind::Directory)
            });
            if !names.insert(name.key()) || path.starts_with(".axial") || is_below_a_file {
                return Err(invalid("two files of Java have the same name"));
            }
            match entry.kind {
                Kind::Directory => (),
                Kind::File => {
                    let raw = entry.downloads.as_ref().map(|downloads| &downloads.raw);
                    let raw = raw.ok_or(invalid("a file of Java has no download"))?;
                    if raw.size > MAX_FILE || Hash::from_hex(&raw.sha1).is_none() {
                        return Err(invalid("a file of Java is not described well"));
                    }
                    total += raw.size;
                }
                Kind::Link => {
                    let target = entry.target.as_deref().and_then(|to| resolve(path, to));
                    let target = target.and_then(|target| self.files.get(&target));
                    if target.is_none_or(|target| target.kind == Kind::Link) {
                        return Err(invalid("a link of Java leads nowhere"));
                    }
                }
            }
        }
        if names.len() > MAX_ENTRIES || total > MAX_TOTAL {
            return Err(invalid("the list of Java is too large"));
        }
        if !self.files.contains_key(JAVA) {
            return Err(invalid("the list of Java has no program"));
        }
        Ok(())
    }

    pub(super) fn wanted(&self) -> Vec<Wanted> {
        let wanted = self.downloads().map(|(path, entry, downloads)| Wanted {
            path: path.clone(),
            url: downloads.raw.url.clone(),
            sha1: Some(downloads.raw.sha1.clone()),
            size: Some(downloads.raw.size),
            is_program: entry.executable,
            packed: downloads.lzma.as_ref().map(|packed| Packed {
                url: packed.url.clone(),
                sha1: packed.sha1.clone(),
                size: packed.size,
            }),
        });
        wanted.collect()
    }

    pub(super) fn files(&self) -> Vec<GameFile> {
        let files = self.downloads().map(|(path, _, downloads)| GameFile {
            path: path.clone(),
            sha1: downloads.raw.sha1.to_ascii_lowercase(),
            size: downloads.raw.size,
            stamp: None,
        });
        files.collect()
    }

    fn downloads(&self) -> impl Iterator<Item = (&String, &Entry, &Downloads)> {
        let files = self
            .files
            .iter()
            .filter(|(_, entry)| entry.kind == Kind::File);
        files.filter_map(|(path, entry)| Some((path, entry, entry.downloads.as_ref()?)))
    }

    pub(super) fn folders(&self) -> impl Iterator<Item = &String> {
        let entries = self.files.iter();
        entries.filter_map(|(path, entry)| (entry.kind == Kind::Directory).then_some(path))
    }

    pub(super) fn links(&self) -> impl Iterator<Item = (&String, &String)> {
        let links = self
            .files
            .iter()
            .filter(|(_, entry)| entry.kind == Kind::Link);
        links.filter_map(|(path, entry)| Some((path, entry.target.as_ref()?)))
    }

    /// Not every disk tells upper from lower case.
    pub(super) fn has(&self, path: &str, is_folder: bool) -> bool {
        let entry = self.files.get(path).or_else(|| {
            let mut entries = self.files.iter();
            entries.find_map(|(name, entry)| name.eq_ignore_ascii_case(path).then_some(entry))
        });
        entry.is_some_and(|entry| (entry.kind == Kind::Directory) == is_folder)
    }

    /// Whether its files came from this archive.
    pub(super) fn is_from(&self, url: &str) -> bool {
        self.downloads()
            .any(|(_, _, downloads)| downloads.raw.url == url)
    }

    pub(super) fn add_file(&mut self, path: &str, bytes: &[u8], executable: bool, url: &str) {
        use sha1::Digest as _;
        let raw = Download {
            url: url.to_owned(),
            sha1: hex::encode(sha1::Sha1::digest(bytes)),
            size: bytes.len() as u64,
        };
        let downloads = Some(Downloads { raw, lzma: None });
        self.add(path, Kind::File, executable, downloads, None);
    }

    pub(super) fn add_link(&mut self, path: &str, target: String) {
        self.add(path, Kind::Link, false, None, Some(target));
    }

    fn add(
        &mut self,
        path: &str,
        kind: Kind,
        executable: bool,
        downloads: Option<Downloads>,
        target: Option<String>,
    ) {
        for parent in parents(path) {
            let folder = || Entry {
                kind: Kind::Directory,
                executable: false,
                downloads: None,
                target: None,
            };
            self.files.entry(parent.to_owned()).or_insert_with(folder);
        }
        let entry = Entry {
            kind,
            executable,
            downloads,
            target,
        };
        self.files.insert(path.to_owned(), entry);
    }
}

fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

/// Where a link leads, below the folder of the runtime.
fn resolve(path: &str, target: &str) -> Option<String> {
    let mut names: Vec<&str> = path.split('/').collect();
    names.pop();
    for name in target.split('/') {
        match name {
            "" => return None,
            "." => (),
            ".." => drop(names.pop()?),
            name => names.push(name),
        }
    }
    Some(names.join("/"))
}

fn platform(os: &str, arch: &str) -> String {
    match (os, arch) {
        ("windows", "x86_64") => "windows-x64".into(),
        ("windows", "aarch64") => "windows-arm64".into(),
        ("windows", arch) => format!("windows-{arch}"),
        ("macos", "aarch64") => "mac-os-arm64".into(),
        ("macos", _) => "mac-os".into(),
        (_, "x86") => "linux-i386".into(),
        _ => "linux".into(),
    }
}

fn offer<'a>(
    catalog: &'a Catalog,
    component: &str,
    platform: &str,
) -> Result<&'a Download, DownloadError> {
    let find = |platform: &str| Some(&catalog.get(platform)?.get(component)?.first()?.manifest);
    // Windows on Arm translates programs for x64.
    let fallback = || find("windows-x64").filter(|_| platform == "windows-arm64");
    find(platform)
        .or_else(fallback)
        .ok_or_else(|| DownloadError::JavaUnavailable {
            component: component.to_owned(),
            platform: platform.to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_never_leads_out_of_its_folder() {
        let mut list = RuntimeList::default();
        list.add_file(JAVA, b"java", true, "https://example.invalid/java");
        list.add_file("legal/a", b"a", false, "https://example.invalid/a");
        list.add_link("legal/b", "a".into());
        list.add_link("legal/more/c", "../a".into());
        list.check().unwrap();
        fn add(list: &mut RuntimeList, path: &str) {
            list.add_file(path, b"b", false, "https://example.invalid/b");
        }
        let changes: [(&str, fn(&mut RuntimeList)); 7] = [
            ("up", |list| add(list, "../up")),
            ("name twice", |list| add(list, "LEGAL/a")),
            ("below a file", |list| add(list, "legal/a/below")),
            ("link out", |list| {
                list.add_link("legal/d", "../../d".into())
            }),
            ("link to root", |list| {
                list.add_link("legal/d", "/etc".into())
            }),
            ("link to a link", |list| {
                list.add_link("legal/d", "b".into())
            }),
            ("own name", |list| add(list, ".axial-mine")),
        ];
        for (case, change) in changes {
            let mut changed = list.clone();
            change(&mut changed);
            assert!(changed.check().is_err(), "{case}");
        }
    }

    #[test]
    fn each_computer_gets_its_own_java() {
        for (os, arch, name) in [
            ("windows", "x86_64", "windows-x64"),
            ("windows", "x86", "windows-x86"),
            ("windows", "aarch64", "windows-arm64"),
            ("macos", "aarch64", "mac-os-arm64"),
            ("macos", "x86_64", "mac-os"),
            ("linux", "x86_64", "linux"),
            ("linux", "x86", "linux-i386"),
        ] {
            assert_eq!(platform(os, arch), name);
        }
        let catalog: Catalog = serde_json::from_str(
            r#"{"windows-x64":{"java-runtime-gamma":[{"manifest":{"url":"u","sha1":"s","size":1}}]},
                "windows-arm64":{"java-runtime-gamma":[]}}"#,
        )
        .unwrap();
        assert!(offer(&catalog, "java-runtime-gamma", "windows-arm64").is_ok());
        assert!(matches!(
            offer(&catalog, "java-runtime-gamma", "linux"),
            Err(DownloadError::JavaUnavailable { .. })
        ));
    }
}
