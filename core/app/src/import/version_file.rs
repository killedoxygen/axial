//! `<version>.json`, from which every launcher starts the game. The loaders'
//! installers write it, and launchers add to it in their own ways.

use super::{LOADERS, Loader, loader_version};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VersionFile {
    id: Option<String>,
    /// The plain version that this one builds on.
    pub(super) inherits_from: Option<String>,
    jar: Option<String>,
    /// Only PCL writes it.
    client_version: Option<String>,
    /// Only HMCL writes them: what it put together to make this version.
    #[serde(default)]
    pub(super) patches: Vec<Patch>,
    #[serde(default)]
    libraries: Vec<Library>,
    #[serde(default)]
    arguments: Arguments,
}

#[derive(Deserialize)]
pub(super) struct Patch {
    #[serde(default)]
    id: String,
    #[serde(default)]
    version: String,
}

#[derive(Deserialize)]
struct Library {
    #[serde(default)]
    name: String,
}

#[derive(Default, Deserialize)]
struct Arguments {
    #[serde(default)]
    game: Vec<serde_json::Value>,
}

impl VersionFile {
    /// The game version, and a loader's name and version.
    pub(super) fn uses(&self) -> (Option<String>, Option<Loader>) {
        let loader = self.loader();
        let minecraft = self
            .inherits_from
            .as_deref()
            .or_else(|| self.patch("game"))
            .or(self.client_version.as_deref())
            .or_else(|| self.argument("--fml.mcVersion"))
            .or_else(|| self.library("net.fabricmc:intermediary"))
            // Forge puts the game version first: `1.20.1-47.2.0`.
            .or_else(|| Some(self.forge()?.split_once('-')?.0))
            .or(self.jar.as_deref())
            .or(self.id.as_deref().filter(|_| loader.is_none()))
            .map(str::to_owned);
        let loader = loader.map(|(name, version)| {
            let version = loader_version(version, minecraft.as_deref().unwrap_or(""));
            (name.to_owned(), version)
        });
        (minecraft, loader)
    }

    pub(super) fn optifine(&self) -> bool {
        self.patch("optifine").is_some() || self.library("optifine:OptiFine").is_some()
    }

    fn loader(&self) -> Option<(&'static str, &str)> {
        let patched = |name: &&'static str| Some((*name, self.patch(name)?));
        // NeoForge for 1.20.1 still used Forge's names.
        let neoforged = self.library("net.neoforged.fancymodloader:loader");
        let forge = if neoforged.is_some() {
            "neoforge"
        } else {
            "forge"
        };
        LOADERS
            .iter()
            .find_map(patched)
            .or_else(|| Some(("quilt", self.library("org.quiltmc:quilt-loader")?)))
            .or_else(|| Some(("fabric", self.library("net.fabricmc:fabric-loader")?)))
            .or_else(|| Some(("neoforge", self.argument("--fml.neoForgeVersion")?)))
            .or_else(|| Some((forge, self.argument("--fml.forgeVersion")?)))
            .or_else(|| Some((forge, self.forge()?)))
    }

    fn forge(&self) -> Option<&str> {
        self.library("net.minecraftforge:fmlloader")
            .or_else(|| self.library("net.minecraftforge:forge"))
    }

    fn patch(&self, id: &str) -> Option<&str> {
        let patch = self.patches.iter().find(|patch| patch.id == id);
        patch.map(|patch| patch.version.as_str())
    }

    fn library(&self, name: &str) -> Option<&str> {
        self.libraries.iter().find_map(|library| {
            let version = library.name.strip_prefix(name)?.strip_prefix(':')?;
            version.split(['@', ':']).next()
        })
    }

    fn argument(&self, name: &str) -> Option<&str> {
        let words = self.arguments.game.iter().map(|word| word.as_str());
        words
            .clone()
            .zip(words.skip(1))
            .find(|(word, _)| *word == Some(name))
            .and_then(|(_, value)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Names and arguments as the real installers and launchers write them.
    #[test]
    fn the_game_and_its_loader_are_read_from_what_installers_write() {
        let libraries = |names: &[&str]| {
            let named = names.iter().map(|name| json!({ "name": name }));
            named.collect::<Vec<_>>()
        };
        for (file, minecraft, loader) in [
            (json!({ "id": "1.21.4" }), "1.21.4", None),
            (
                json!({ "inheritsFrom": "1.21.1", "libraries": libraries(&["net.fabricmc:fabric-loader:0.16.5"]) }),
                "1.21.1",
                Some(("fabric", "0.16.5")),
            ),
            (
                json!({ "inheritsFrom": "1.21.1", "libraries": libraries(&["org.quiltmc:quilt-loader:0.26.4"]) }),
                "1.21.1",
                Some(("quilt", "0.26.4")),
            ),
            (
                json!({ "inheritsFrom": "1.21.1",
                    "libraries": libraries(&["net.neoforged.fancymodloader:loader:4.0.29@jar"]),
                    "arguments": { "game": ["--fml.neoForgeVersion", "21.1.72", "--fml.mcVersion", "1.21.1"] } }),
                "1.21.1",
                Some(("neoforge", "21.1.72")),
            ),
            (
                json!({ "inheritsFrom": "1.20.1",
                    "libraries": libraries(&["net.neoforged.fancymodloader:loader:47.2.2"]),
                    "arguments": { "game": ["--launchTarget", "forgeclient", "--fml.forgeVersion", "47.1.106"] } }),
                "1.20.1",
                Some(("neoforge", "47.1.106")),
            ),
            (
                json!({ "inheritsFrom": "1.20.1",
                    "libraries": libraries(&["net.minecraftforge:fmlloader:1.20.1-47.2.0"]),
                    "arguments": { "game": [{ "rules": [] }, "--fml.forgeVersion", "47.2.0"] } }),
                "1.20.1",
                Some(("forge", "47.2.0")),
            ),
            // Some launchers put the plain version and the loader into one file.
            (
                json!({ "id": "My pack",
                    "libraries": libraries(&["net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10"]) }),
                "1.7.10",
                Some(("forge", "10.13.4.1614")),
            ),
            (
                json!({ "id": "My pack",
                    "libraries": libraries(&["net.fabricmc:intermediary:1.20.4", "net.fabricmc:fabric-loader:0.15.7"]) }),
                "1.20.4",
                Some(("fabric", "0.15.7")),
            ),
            (
                json!({ "id": "My pack", "patches": [
                    { "id": "game", "version": "1.20.1" }, { "id": "forge", "version": "47.2.0" }] }),
                "1.20.1",
                Some(("forge", "47.2.0")),
            ),
        ] {
            let read: VersionFile = serde_json::from_value(file.clone()).unwrap();
            let loader = loader.map(|(name, version)| (name.to_owned(), version.to_owned()));
            assert_eq!(read.uses(), (Some(minecraft.to_owned()), loader), "{file}");
        }
    }
}
