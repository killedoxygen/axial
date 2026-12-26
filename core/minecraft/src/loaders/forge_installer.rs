//! Reads an installer of Forge or NeoForge: the version it adds to the game, the libraries,
//! and the tools that make the loader's own files.

use super::LoaderError;
use super::compose::LoaderProfileFragment;
use crate::launch::{Library, maven_to_path, replace_libraries};
use crate::portable_path::PortableRelativePath;
use crate::rules::default_environment;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};
use zip::{ZipArchive, ZipWriter, result::ZipError};

const MAX_ENTRIES: usize = 65_536;
const MAX_ENTRY: u64 = 128 << 20;
const MAX_CONTENT: u64 = 512 << 20;

pub(super) struct ForgeInstaller {
    pub version: LoaderProfileFragment,
    /// What the version needs, and then what only the tools need.
    pub libraries: Vec<Library>,
    /// Files that the installer brings itself, by their path below `libraries`.
    pub embedded: BTreeMap<String, Vec<u8>>,
    /// The loader changes signed classes of the game, so the signatures have to go.
    pub strips_client: bool,
    pub tools: Vec<Tool>,
    pub data: BTreeMap<String, Value>,
}

/// A program that runs on this computer. The names of libraries are paths below `libraries`.
pub(super) struct Tool {
    pub jar: String,
    pub classpath: Vec<String>,
    pub args: Vec<String>,
}

/// What a name in the arguments of a tool stands for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Library(String),
    File { name: String, bytes: Vec<u8> },
    Text(String),
}

#[derive(Deserialize)]
struct InstallProfile {
    #[serde(default)]
    libraries: Vec<Library>,
    #[serde(default)]
    processors: Vec<Processor>,
    #[serde(default)]
    data: BTreeMap<String, Sides>,
    /// Installers from before Minecraft 1.13 have these two instead.
    install: Option<OldInstall>,
    #[serde(rename = "versionInfo")]
    version_info: Option<LoaderProfileFragment>,
}

#[derive(Deserialize)]
struct Processor {
    jar: String,
    #[serde(default)]
    classpath: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    sides: Vec<String>,
}

#[derive(Deserialize)]
struct Sides {
    #[serde(default)]
    client: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldInstall {
    path: String,
    file_path: String,
    #[serde(default)]
    strip_meta: bool,
}

impl ForgeInstaller {
    pub fn read(bytes: &[u8]) -> Result<Self, LoaderError> {
        let mut jar = Jar::open(bytes)?;
        let profile = jar.read("install_profile.json")?;
        let profile =
            profile.ok_or_else(|| invalid("the installer has no install_profile.json"))?;
        let mut profile = serde_json::from_slice::<InstallProfile>(&profile)?;
        let version = jar.read("version.json")?;
        let version = version
            .map(|version| serde_json::from_slice(&version))
            .transpose()?;
        let version = version.or(profile.version_info.take());
        let mut version: LoaderProfileFragment =
            version.ok_or_else(|| invalid("the installer has no version.json"))?;
        replace_libraries(
            &mut version.libraries,
            version.arguments.as_mut(),
            &mut version.minecraft_arguments,
            &default_environment(),
        );
        let mut embedded = BTreeMap::new();
        for name in jar.names()? {
            if let Some(path) = name.strip_prefix("maven/")
                && !path.is_empty()
                && !path.ends_with('/')
            {
                embedded.insert(checked(path)?, jar.need(&name)?);
            }
        }
        let install = profile.install.as_ref();
        if let Some(install) = install {
            let mut own = jar.need(&install.file_path)?;
            if install.strip_meta {
                own = layered(&[&own])?;
            }
            embedded.insert(library_path(&install.path)?, own);
        }
        let mut data = BTreeMap::new();
        for (name, sides) in &profile.data {
            data.insert(name.clone(), jar.value(name, &sides.client)?);
        }
        let is_for_client =
            |sides: &[String]| sides.is_empty() || sides.iter().any(|it| it == "client");
        let tools = profile
            .processors
            .iter()
            .filter(|it| is_for_client(&it.sides));
        let tools = tools.map(|tool| {
            Ok(Tool {
                jar: library_path(&tool.jar)?,
                classpath: tool
                    .classpath
                    .iter()
                    .map(|it| library_path(it))
                    .collect::<Result<_, _>>()?,
                args: tool.args.clone(),
            })
        });
        let tools = tools.collect::<Result<_, LoaderError>>()?;
        Ok(Self {
            libraries: [version.libraries.clone(), profile.libraries].concat(),
            strips_client: install.is_some_and(|install| install.strip_meta),
            version,
            embedded,
            tools,
            data,
        })
    }
}

/// Reads no more than an installer has.
pub(super) struct Jar<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    left: u64,
}

impl<'a> Jar<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, LoaderError> {
        let archive = ZipArchive::new(Cursor::new(bytes)).map_err(invalid)?;
        if archive.len() > MAX_ENTRIES {
            return Err(invalid("an archive has too many files"));
        }
        let left = MAX_CONTENT;
        Ok(Self { archive, left })
    }

    fn names(&self) -> Result<Vec<String>, LoaderError> {
        let names = self.archive.file_names();
        names
            .map(|name| Ok(name.map_err(invalid)?.into_owned()))
            .collect()
    }

    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, LoaderError> {
        let mut entry = match self.archive.by_name(name) {
            Err(ZipError::FileNotFound) => return Ok(None),
            entry => entry.map_err(invalid)?,
        };
        let limit = self.left.min(MAX_ENTRY);
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(invalid)?;
        let size = bytes.len() as u64;
        if size > limit {
            return Err(invalid("an archive unpacks to too much"));
        }
        self.left -= size;
        Ok(Some(bytes))
    }

    fn need(&mut self, name: &str) -> Result<Vec<u8>, LoaderError> {
        let bytes = self.read(name)?;
        bytes.ok_or_else(|| invalid(format!("the installer has no {name}")))
    }

    fn value(&mut self, name: &str, value: &str) -> Result<Value, LoaderError> {
        if let Some(coordinate) = between(value, '[', ']') {
            return library_path(coordinate).map(Value::Library);
        }
        if let Some(text) = between(value, '\'', '\'') {
            return Ok(Value::Text(text.to_owned()));
        }
        if value.is_empty() {
            return Ok(Value::Text(String::new()));
        }
        let bytes = self.need(value.trim_start_matches('/'))?;
        // The tools look at the end of a name, but two folders can have the same name in it.
        let end = value.rsplit('/').next().unwrap_or_default();
        let name = checked(&format!("{name}-{end}"))?;
        Ok(Value::File { name, bytes })
    }
}

pub(super) fn between(value: &str, open: char, close: char) -> Option<&str> {
    value.strip_prefix(open)?.strip_suffix(close)
}

/// The path of a library below `libraries`.
pub(super) fn library_path(coordinate: &str) -> Result<String, LoaderError> {
    let path = PortableRelativePath::from_path(&maven_to_path(coordinate));
    let path = path.map_err(|_| invalid("a library has an invalid name"))?;
    Ok(path.as_str().to_owned())
}

fn checked(path: &str) -> Result<String, LoaderError> {
    let checked = PortableRelativePath::new_exact(path);
    checked.map_err(|_| invalid("an archive has a file with an invalid name"))?;
    Ok(path.to_owned())
}

pub(super) fn invalid(error: impl std::fmt::Display) -> LoaderError {
    LoaderError::InvalidProfile(error.to_string())
}

/// One archive from several. A later one replaces the files of the ones before it, and the
/// signatures go, because they no longer fit.
pub(super) fn layered(jars: &[&[u8]]) -> Result<Vec<u8>, LoaderError> {
    let mut jars = jars
        .iter()
        .map(|jar| Jar::open(jar))
        .collect::<Result<Vec<_>, _>>()?;
    let mut from = HashMap::new();
    for (index, jar) in jars.iter().enumerate() {
        from.extend(jar.names()?.into_iter().map(|name| (name, index)));
    }
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (index, jar) in jars.iter_mut().enumerate() {
        for entry in 0..jar.archive.len() {
            let entry = jar.archive.by_index_raw(entry).map_err(invalid)?;
            let name = entry.name().map_err(invalid)?.into_owned();
            if from.get(&name) == Some(&index) && !is_signature(&name) {
                from.remove(&name);
                writer.raw_copy_file(entry).map_err(invalid)?;
            }
        }
    }
    Ok(writer.finish().map_err(invalid)?.into_inner())
}

fn is_signature(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let ends = [".SF", ".RSA", ".DSA"];
    name == "META-INF/MANIFEST.MF" || ends.iter().any(|end| name.ends_with(end))
}
