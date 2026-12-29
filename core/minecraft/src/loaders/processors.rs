//! Runs the tools of an installer. They write into a folder of their own, and what the loader
//! needs moves from there into the library.

use super::LoaderError;
use super::forge_installer::{ForgeInstaller, Tool, Value, between, invalid, library_path};
use crate::download::{DownloadError, Progress, client_jar};
use crate::fetch::{self, Hash, Want};
use crate::files::{GameFile, GameFolder, require_space};
use crate::launch::{VersionJson, java_path_argument};
use crate::process::{OwnedProcess, SpawnError, java};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;

/// On slow computers a tool needs some minutes.
const TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_NAMES: u64 = 64 << 20;

pub(super) struct Workshop<'a> {
    installer: &'a ForgeInstaller,
    game: &'a VersionJson,
    folder: &'a GameFolder,
    java: PathBuf,
    /// What the installer brought into the library. The tools must not change anything else there.
    brought: HashSet<String>,
    place: TempDir,
    /// The libraries that the tools make.
    made: BTreeSet<String>,
}

impl<'a> Workshop<'a> {
    pub async fn open(
        installer: &'a ForgeInstaller,
        archive: Vec<u8>,
        game: &'a VersionJson,
        folder: &'a GameFolder,
        java: PathBuf,
        brought: &[GameFile],
    ) -> Result<Self, LoaderError> {
        let mut files = vec![("installer.jar".to_owned(), archive)];
        for value in installer.data.values() {
            if let Value::File { name, bytes } = value {
                files.push((name.clone(), bytes.clone()));
            }
        }
        let parts = folder.part("").map_err(DownloadError::from)?;
        let place = folder.run(move |_| {
            let place = tempfile::Builder::new().prefix("tools").tempdir_in(parts)?;
            for (name, bytes) in files {
                fs::write(place.path().join(name), bytes)?;
            }
            Ok(place)
        });
        let brought = brought
            .iter()
            .filter_map(|file| file.path.strip_prefix("libraries/"));
        Ok(Self {
            installer,
            game,
            folder,
            java,
            brought: brought.map(str::to_owned).collect(),
            place: place.await?,
            made: BTreeSet::new(),
        })
    }

    /// Gives the files that the loader needs.
    pub async fn run(mut self, progress: &Progress) -> Result<Vec<GameFile>, LoaderError> {
        let results = self.results()?;
        let paths = results.clone();
        let present = self.folder.run(move |folder| {
            let files = paths.into_iter().map(|path| folder.known(path));
            files.collect::<Result<Option<Vec<_>>, _>>()
        });
        if let Some(files) = present.await? {
            return Ok(files);
        }
        let total = self.installer.tools.len();
        for (index, tool) in self.installer.tools.iter().enumerate() {
            progress.step("processors", index, total);
            self.use_tool(tool).await?;
        }
        let place = self.place;
        let keep = self.folder.run(move |folder| {
            let files = results.into_iter().map(|path| {
                let made = place.path().join(&path);
                folder.adopt(&made, path)
            });
            files.collect::<Result<Option<Vec<_>>, _>>()
        });
        let files = keep.await?;
        progress.step("processors", total, total);
        files.ok_or_else(|| failed("the tools did not make what they should"))
    }

    /// What stays. Loaders find these files by rules of their own, so every archive does, and of
    /// the others those that no further tool reads. Installers name hashes of some of them, but
    /// each Java compresses in its own way.
    fn results(&mut self) -> Result<Vec<String>, LoaderError> {
        let mut users = BTreeMap::<String, usize>::new();
        for tool in &self.installer.tools {
            for argument in &tool.args {
                self.argument(argument)?;
            }
            for path in std::mem::take(&mut self.made) {
                *users.entry(path).or_default() += 1;
            }
        }
        self.made = users.keys().cloned().collect();
        let is_archive = |path: &str| path.ends_with(".jar") || path.ends_with(".zip");
        let results = users
            .into_iter()
            .filter(|(path, users)| is_archive(path) || *users == 1);
        Ok(results
            .map(|(path, _)| format!("libraries/{path}"))
            .collect())
    }

    async fn use_tool(&mut self, tool: &Tool) -> Result<(), LoaderError> {
        let args = tool.args.iter().map(|argument| self.argument(argument));
        let args = args.collect::<Result<Vec<_>, _>>()?;
        for path in &self.made {
            let folder = self.library(path);
            let folder = folder.parent().unwrap_or(self.place.path());
            fs::create_dir_all(folder)?;
        }
        if args.iter().any(|argument| argument == "DOWNLOAD_MOJMAPS") {
            let output = args.iter().position(|argument| argument == "--output");
            let output = output.and_then(|at| args.get(at + 1));
            let output = output.ok_or_else(|| invalid("a tool has no output"))?;
            return self.download_names(Path::new(output)).await;
        }
        let jar = self.library(&tool.jar);
        let name = main_class(&jar)?;
        let jars = std::iter::once(&tool.jar).chain(&tool.classpath);
        let jars = jars.map(|jar| argument(&self.library(jar)));
        let jars = jars.collect::<Result<Vec<_>, _>>()?;
        let mut command = java(&self.java);
        command
            .current_dir(self.place.path())
            .arg("-cp")
            .arg(jars.join(if cfg!(windows) { ";" } else { ":" }))
            .arg(&name)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Dropping it ends the tool.
        let mut process = OwnedProcess::start(command).map_err(|error| match error {
            SpawnError::BeforeSpawn(error) | SpawnError::Unsettled(_, error) => {
                failed(format!("Java did not start: {error}"))
            }
        })?;
        let ended = tokio::time::timeout(TIMEOUT, process.wait()).await;
        let status = ended.map_err(|_| failed(format!("{name} did not end")))??;
        if !status.is_some_and(|status| status.success()) {
            // A tool only says that it could not write.
            require_space(self.place.path(), 0)?;
            return Err(failed(format!("{name} stopped with an error")));
        }
        Ok(())
    }

    /// Mojang's names for the parts of the game. The tool would download them on its own. It
    /// also sorts them, but the next tool does not need that.
    async fn download_names(&self, path: &Path) -> Result<(), LoaderError> {
        let names = self.game.downloads.client_mappings.as_ref();
        let names = names.ok_or_else(|| invalid("Mojang has no names for this version"))?;
        let hash = Hash::from_hex(&names.sha1);
        let hash = hash.ok_or_else(|| invalid("Mojang's names have no checksum"))?;
        let want = Want::new(&names.url, MAX_NAMES).hash(hash);
        let bytes = fetch::fetch(&want).await.map_err(DownloadError::from)?;
        Ok(fs::write(path, bytes)?)
    }

    /// Fills in the names of an argument.
    fn argument(&mut self, value: &str) -> Result<String, LoaderError> {
        if let Some(coordinate) = between(value, '[', ']') {
            return self.artifact(&library_path(coordinate)?);
        }
        let mut filled = String::new();
        let mut rest = value.chars();
        while let Some(next) = rest.next() {
            match next {
                '\\' => filled.extend(rest.next()),
                '\'' => filled.extend(rest.by_ref().take_while(|next| *next != '\'')),
                '{' => {
                    let name = rest.by_ref().take_while(|next| *next != '}');
                    filled.push_str(&self.value(&name.collect::<String>())?);
                }
                next => filled.push(next),
            }
        }
        Ok(filled)
    }

    fn value(&mut self, name: &str) -> Result<String, LoaderError> {
        let version = &self.game.id;
        let place = self.place.path();
        match name {
            "SIDE" => Ok("client".to_owned()),
            "MINECRAFT_VERSION" => Ok(version.clone()),
            "MINECRAFT_JAR" => argument(&self.folder.root().join(client_jar(version))),
            "ROOT" => argument(place),
            "LIBRARY_DIR" => argument(&self.folder.root().join("libraries")),
            "INSTALLER" => argument(&place.join("installer.jar")),
            _ => match self.installer.data.get(name) {
                Some(Value::Library(path)) => self.artifact(path),
                Some(Value::File { name, .. }) => argument(&place.join(name)),
                Some(Value::Text(text)) => Ok(text.clone()),
                None => Err(invalid(format!("a tool needs the unknown value {name}"))),
            },
        }
    }

    fn artifact(&mut self, path: &str) -> Result<String, LoaderError> {
        if !self.brought.contains(path) {
            self.made.insert(path.to_owned());
        }
        argument(&self.library(path))
    }

    fn library(&self, path: &str) -> PathBuf {
        let root = if self.brought.contains(path) {
            self.folder.root()
        } else {
            self.place.path()
        };
        root.join("libraries").join(path)
    }
}

fn argument(path: &Path) -> Result<String, LoaderError> {
    java_path_argument(path)
        .map_err(|_| failed("the folder of the library has a name that Java cannot read"))
}

fn failed(what: impl Into<String>) -> LoaderError {
    LoaderError::ProcessorFailed(what.into())
}

/// The class that `java -jar` would start.
fn main_class(jar: &Path) -> Result<String, LoaderError> {
    let mut archive = zip::ZipArchive::new(fs::File::open(jar)?).map_err(invalid)?;
    let mut manifest = String::new();
    let entry = archive.by_name("META-INF/MANIFEST.MF").map_err(invalid)?;
    entry.take(1 << 20).read_to_string(&mut manifest)?;
    // A long line goes on in the next one, after a space.
    let manifest = manifest.replace("\r\n", "\n").replace("\n ", "");
    let name = manifest
        .lines()
        .find_map(|line| line.strip_prefix("Main-Class:"));
    let name = name.ok_or_else(|| invalid("a tool does not say how it starts"))?;
    Ok(name.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::library_files;
    use crate::rules::default_environment;
    use std::io::{Cursor, Write};

    /// The installer with the parts that are read before its tools run.
    fn installer(recipe: &serde_json::Value) -> ForgeInstaller {
        let mut jar = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name: &str, bytes: &[u8]| {
            let options = zip::write::SimpleFileOptions::default();
            jar.start_file(name, options).unwrap();
            jar.write_all(bytes).unwrap();
        };
        let install = &recipe["install"];
        add("install_profile.json", install.to_string().as_bytes());
        add("version.json", recipe["version"].to_string().as_bytes());
        let data = install["data"].as_object().unwrap().values();
        let data = data.filter_map(|sides| sides["client"].as_str()?.strip_prefix('/'));
        for name in data.collect::<BTreeSet<_>>() {
            add(name, b"data");
        }
        ForgeInstaller::read(&jar.finish().unwrap().into_inner()).unwrap()
    }

    /// The names of the files that stay.
    async fn kept(recipe: &serde_json::Value) -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        let folder = GameFolder::open(root.path().to_owned(), [], false).await;
        let game = serde_json::json!({"id": recipe["minecraft"]});
        let game = serde_json::from_value(game).unwrap();
        let installer = installer(recipe);
        let libraries = library_files(&installer.libraries, &default_environment()).unwrap();
        let brought = libraries
            .into_iter()
            .filter(|library| !library.url.is_empty());
        let brought = brought.map(|library| GameFile {
            path: library.wanted().path,
            sha1: String::new(),
            size: 0,
            stamp: None,
        });
        let brought = brought.collect::<Vec<_>>();
        let java = PathBuf::new();
        let shop = Workshop::open(&installer, Vec::new(), &game, &folder, java, &brought);
        let results = shop.await.unwrap().results().unwrap();
        let names = results.iter().map(|path| path.rsplit('/').next().unwrap());
        names.map(str::to_owned).collect()
    }

    #[tokio::test]
    async fn installers_of_every_generation_keep_the_files_that_their_loader_reads() {
        let recipes = include_str!("../../tests/fixtures/installer-recipes.json");
        let mut recipes = serde_json::from_str::<Vec<serde_json::Value>>(recipes).unwrap();
        let expected: [&[&str]; 11] = [
            &[
                "client-1.13.2-20190213.203750-srg.jar",
                "client-1.13.2-extra.jar",
                "client-1.13.2-slim.jar",
                "forge-1.13.2-25.0.223-client.jar",
            ],
            &[
                "client-1.14.4-20190829.143755-srg.jar",
                "client-1.14.4-extra-stable.jar",
                "client-1.14.4-slim-stable.jar",
                "forge-1.14.4-28.2.26-client.jar",
            ],
            &[
                "client-1.17.1-20210706.113038-extra.jar",
                "client-1.17.1-20210706.113038-slim.jar",
                "client-1.17.1-20210706.113038-srg.jar",
                "forge-1.17.1-37.1.1-client.jar",
            ],
            &[
                "client-1.20.3-20231205.124940-srg.jar",
                "forge-1.20.3-49.0.2-client.jar",
            ],
            &[
                "mcp_config-1.20.6-20240429.135109-mappings.tsrg",
                "client-1.20.6-official.jar",
                "forge-1.20.6-50.2.17-client.jar",
            ],
            &[
                "client-1.21.11-official.jar",
                "forge-1.21.11-61.2.6-client.jar",
            ],
            &["forge-26.1-62.0.9-client.jar"],
            &[
                "client-1.20.3-20231205.165107-extra.jar",
                "client-1.20.3-20231205.165107-slim.jar",
                "client-1.20.3-20231205.165107-srg.jar",
                "neoforge-20.3.8-beta-client.jar",
            ],
            &[
                "client-1.21.9-20250930.151910-extra.jar",
                "client-1.21.9-20250930.151910-slim.jar",
                "client-1.21.9-20250930.151910-srg.jar",
                "neoforge-21.9.16-beta-client.jar",
            ],
            &["minecraft-client-patched-21.11.48.jar"],
            &["minecraft-client-patched-26.4.1.5-beta.jar"],
        ];
        assert_eq!(recipes.len(), expected.len());
        for (recipe, expected) in recipes.iter_mut().zip(expected) {
            assert_eq!(kept(recipe).await, expected);
            // The next build may come with another tool and other arguments.
            for tool in recipe["install"]["processors"].as_array_mut().unwrap() {
                let args = tool["args"].as_array_mut().unwrap();
                args.insert(0, "--new=[a-z]".into());
                args.push("'{literal}'".into());
            }
            assert_eq!(kept(recipe).await, expected);
        }
    }
}
