//! What the archives in a mods folder say about themselves: names, needs, Mixin
//! configs and packages. They are read, never run.

use crate::resources::metadata::lenient_json;
use regex::{Regex, bytes::Regex as ByteRegex};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io::{Cursor, Read, Seek},
    sync::{Arc, LazyLock},
};

/// Some of the mods in a pack, by position.
pub(super) type Set = BTreeSet<usize>;

const MAX_METADATA: u64 = 4 << 20;
const MAX_NESTED: u64 = 64 << 20;
const MAX_DEPTH: u8 = 3;

#[derive(Clone, Debug, Default)]
pub(super) struct Mod {
    /// Its name in the mods folder.
    pub(super) file: String,
    /// The first id is its own. The others belong to archives inside it.
    pub(super) ids: Vec<String>,
    name: Option<String>,
    needs: BTreeSet<String>,
    /// What the archives inside it need.
    inner: BTreeSet<String>,
    configs: HashSet<String>,
    packages: HashSet<String>,
    /// Its archives, and each class that it brings or changes without a Mixin. One in a line.
    pub(super) classes: Arc<str>,
    /// It changes how the loader works, so no other start is like one without it.
    pub(super) is_deep: bool,
}

impl Mod {
    pub(super) fn read(loader: &str, file: String, bytes: &[u8]) -> Self {
        let mut found = Self {
            file,
            ..Self::default()
        };
        let mut classes = BTreeSet::from([own_name(&found.file)]);
        if let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) {
            describe(&mut found, &mut classes, &mut archive, loader, 0);
        }
        found.classes = classes.into_iter().collect::<Vec<_>>().join("\n").into();
        found
    }

    pub(super) fn id(&self) -> &str {
        self.ids.first().unwrap_or(&self.file)
    }

    pub(super) fn name(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| self.id())
    }
}

#[derive(Debug, Default)]
pub(super) struct Pack {
    pub(super) loader: String,
    pub(super) mods: Vec<Mod>,
    ids: HashMap<String, usize>,
    /// What each mod needs directly.
    down: Vec<Set>,
}

impl Pack {
    #[cfg(test)]
    pub(super) fn read(loader: &str, archives: impl Iterator<Item = (String, Vec<u8>)>) -> Self {
        let mods = archives.map(|(file, bytes)| Mod::read(loader, file, &bytes));
        Self::of(loader, mods.collect())
    }

    pub(super) fn of(loader: &str, mods: Vec<Mod>) -> Self {
        let mut ids = HashMap::new();
        for (i, found) in mods.iter().enumerate() {
            for id in &found.ids {
                ids.entry(id.clone()).or_insert(i);
            }
        }
        // Another mod can carry a copy of this one.
        for (i, found) in mods.iter().enumerate() {
            if let Some(id) = found.ids.first() {
                ids.insert(id.clone(), i);
            }
        }
        let down = mods
            .iter()
            .enumerate()
            .map(|(i, found)| {
                let inner = found.inner.iter().filter(|id| !found.ids.contains(id));
                let needs = found.needs.iter().chain(inner);
                needs
                    .filter_map(|id| ids.get(id).copied())
                    .filter(|other| *other != i)
                    .collect()
            })
            .collect();
        Self {
            loader: loader.to_owned(),
            mods,
            ids,
            down,
        }
    }

    pub(super) fn all(&self) -> Set {
        (0..self.mods.len()).collect()
    }

    /// The mod with this id. Loaders write some ids in another way.
    pub(super) fn by_id(&self, id: &str) -> Option<usize> {
        let exact = self.ids.get(id);
        let other = || self.ids.get(&id.replace('_', "-"));
        let another = || self.ids.get(&id.replace('-', "_"));
        exact.or_else(other).or_else(another).copied()
    }

    /// Mixin writes the id of a mod into the names of its methods.
    pub(super) fn by_method_id(&self, id: &str) -> Option<usize> {
        let plain = |id: &str| {
            id.to_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_")
        };
        let wanted = plain(id);
        let found = self.ids.iter().find(|(id, _)| plain(id) == wanted);
        self.by_id(id).or(found.map(|(_, i)| *i))
    }

    pub(super) fn by_file(&self, file: &str) -> Option<usize> {
        self.mods.iter().position(|found| found.file == file)
    }

    pub(super) fn by_config(&self, config: &str) -> Option<usize> {
        self.mods
            .iter()
            .position(|found| found.configs.contains(config))
    }

    /// The mods that carry the package of this class.
    pub(super) fn carriers(&self, class: &str) -> Vec<usize> {
        let package = class.rsplit_once('.').map_or("", |(package, _)| package);
        let carries = |i: &usize| self.mods[*i].packages.contains(package);
        (0..self.mods.len()).filter(carries).collect()
    }

    /// The one mod that this class belongs to.
    pub(super) fn owner(&self, class: &str) -> Option<usize> {
        match self.carriers(class)[..] {
            [] => None,
            [one] => Some(one),
            ref several => several
                .iter()
                .copied()
                .find(|i| !self.mods[*i].ids.is_empty()),
        }
    }

    /// These mods and everything that they need.
    pub(super) fn close(&self, some: &Set) -> Set {
        let mut out = some.clone();
        let mut open: Vec<_> = some.iter().copied().collect();
        while let Some(i) = open.pop() {
            open.extend(self.down[i].iter().filter(|need| out.insert(**need)));
        }
        out
    }

    /// These mods and everything that needs them.
    pub(super) fn dependents(&self, some: &Set) -> Set {
        let mut out = some.clone();
        loop {
            let before = out.len();
            for (i, needs) in self.down.iter().enumerate() {
                if !out.contains(&i) && !needs.is_disjoint(&out) {
                    out.insert(i);
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }

    /// How many other mods stop working without this one.
    pub(super) fn needed_by(&self, i: usize) -> usize {
        self.dependents(&Set::from([i])).len() - 1
    }
}

fn read(archive: &mut zip::ZipArchive<impl Read + Seek>, name: &str, max: u64) -> Option<Vec<u8>> {
    let entry = archive.by_name(name).ok()?;
    if entry.size() > max {
        return None;
    }
    let mut bytes = Vec::new();
    entry.take(max).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Names each class that a list of changes to the game touches.
fn changed(name: &str, text: &str, classes: &mut BTreeSet<String>) {
    static ENUM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""enum"\s*:\s*"([^"]+)""#).unwrap());
    let words = |line: &str| -> Vec<String> {
        let line = line.split('#').next().unwrap_or_default();
        line.split_whitespace().map(str::to_owned).collect()
    };
    let is_widener = name.ends_with(".accesswidener") || name.ends_with(".classtweaker");
    for line in text.lines() {
        match &words(line)[..] {
            [_, kind, class, ..]
                if is_widener && ["class", "method", "field"].contains(&&**kind) =>
            {
                classes.insert(class.replace('/', "."));
            }
            [_, class, ..] if !is_widener && name.ends_with(".cfg") => {
                classes.insert(class.clone());
            }
            _ => (),
        }
    }
    let enums = ENUM
        .captures_iter(text)
        .map(|found| found[1].replace('/', "."));
    classes.extend(enums.filter(|_| name.ends_with(".json")));
}

fn own_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn describe(
    found: &mut Mod,
    classes: &mut BTreeSet<String>,
    archive: &mut zip::ZipArchive<impl Read + Seek>,
    loader: &str,
    depth: u8,
) {
    let names = archive.file_names().filter_map(Result::ok);
    let names: Vec<String> = names.map(|name| name.into_owned()).collect();
    for name in &names {
        let lower = name.to_lowercase();
        if let Some(class) = name.strip_suffix(".class") {
            let (package, own) = name.rsplit_once('/').unwrap_or(("", name));
            found.packages.insert(package.replace('/', "."));
            // An inner class goes with the one around it.
            let inner = own.find('$').filter(|at| *at > 0);
            let end = inner.map_or(class.len(), |at| name.len() - own.len() + at);
            if !name.starts_with("META-INF/") {
                classes.insert(class[..end].replace('/', "."));
            }
        } else if name.starts_with("META-INF/services/") || name == "META-INF/coremods.json" {
            const LOADER: [&str; 4] = ["coremod", "modlauncher", "forgespi", "fml.loading"];
            found.is_deep |= LOADER.iter().any(|part| name.contains(part));
        } else if lower.ends_with(".accesswidener")
            || lower.ends_with(".classtweaker")
            || lower.ends_with("accesstransformer.cfg")
            || lower.ends_with("_at.cfg")
            || lower.ends_with(".json") && lower.contains("enumextension")
        {
            let text = read(archive, name, MAX_METADATA).unwrap_or_default();
            changed(&lower, &String::from_utf8_lossy(&text), classes);
        } else if !name.contains('/') && name.ends_with(".json") && name.contains("mixin") {
            found.configs.insert(name.clone());
        }
    }
    let mut nested = Vec::new();
    let is_fabric = matches!(loader, "fabric" | "quilt");
    let json = |archive: &mut _, name| lenient_json(&read(archive, name, MAX_METADATA)?);
    if loader == "quilt"
        && let Some(tree) = json(archive, "quilt.mod.json")
    {
        quilt(found, &mut nested, &tree, depth);
    } else if is_fabric && let Some(tree) = json(archive, "fabric.mod.json") {
        fabric(found, &mut nested, &tree, depth);
    }
    if !is_fabric {
        for name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
            let text = read(archive, name, MAX_METADATA);
            let text = text.and_then(|bytes| String::from_utf8(bytes).ok());
            if let Some(tree) = text.and_then(|text| text.parse::<toml::Table>().ok()) {
                forge(found, &toml::Value::Table(tree), depth);
                break;
            }
        }
        if let Some(tree) = json(archive, "META-INF/jarjar/metadata.json") {
            nested.extend(texts(&tree["jars"], "path"));
        }
        if found.ids.is_empty()
            && let Some(tree) = json(archive, "mcmod.info")
        {
            legacy(found, &tree);
            if depth == 0 {
                legacy_needs(found, archive, &names);
            }
        }
    }
    if depth < MAX_DEPTH {
        for name in nested {
            if let Some(bytes) = read(archive, &name, MAX_NESTED)
                && let Ok(mut inside) = zip::ZipArchive::new(Cursor::new(bytes.as_slice()))
            {
                classes.insert(own_name(&name));
                describe(found, classes, &mut inside, loader, depth + 1);
            }
        }
    }
}

fn texts(list: &Value, key: &str) -> Vec<String> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|item| item.as_str().or_else(|| item[key].as_str()))
        .map(str::to_owned)
        .collect()
}

impl Mod {
    fn is(&mut self, id: &str, name: Option<&str>) {
        if self.ids.is_empty() {
            self.name = name.filter(|name| !name.is_empty()).map(str::to_owned);
        }
        self.ids.push(id.to_owned());
    }

    fn needs(&mut self, depth: u8) -> &mut BTreeSet<String> {
        if depth == 0 {
            &mut self.needs
        } else {
            &mut self.inner
        }
    }
}

fn fabric(found: &mut Mod, nested: &mut Vec<String>, tree: &Value, depth: u8) {
    nested.extend(texts(&tree["jars"], "file"));
    let Some(id) = tree["id"].as_str() else {
        return;
    };
    found.is(id, tree["name"].as_str());
    found.is_deep |= tree["entrypoints"]["mm:early_risers"].is_array();
    found.ids.extend(texts(&tree["provides"], "id"));
    if let Some(needs) = tree["depends"].as_object() {
        found.needs(depth).extend(needs.keys().cloned());
    }
    found.configs.extend(texts(&tree["mixins"], "config"));
}

fn quilt(found: &mut Mod, nested: &mut Vec<String>, tree: &Value, depth: u8) {
    let loader = &tree["quilt_loader"];
    nested.extend(texts(&loader["jars"], "file"));
    let Some(id) = loader["id"].as_str() else {
        return;
    };
    found.is(id, loader["metadata"]["name"].as_str());
    found.ids.extend(texts(&loader["provides"], "id"));
    let needs = texts(&loader["depends"], "id");
    found.needs(depth).extend(needs);
    found.configs.extend(texts(&tree["mixin"], "config"));
    found
        .configs
        .extend(tree["mixin"].as_str().map(str::to_owned));
}

fn forge(found: &mut Mod, tree: &toml::Value, depth: u8) {
    let list = |value: Option<&toml::Value>| value.and_then(|v| v.as_array().cloned());
    let text = |value: &toml::Value, key: &str| value.get(key)?.as_str().map(str::to_owned);
    for part in list(tree.get("mods")).into_iter().flatten() {
        if let Some(id) = text(&part, "modId") {
            found.is(&id, text(&part, "displayName").as_deref());
        }
    }
    let needs = tree.get("dependencies").and_then(|v| v.as_table());
    for need in needs
        .into_iter()
        .flat_map(|by_mod| by_mod.values())
        .filter_map(|needs| needs.as_array())
        .flatten()
    {
        let required = match text(need, "type") {
            Some(kind) => kind.eq_ignore_ascii_case("required"),
            None => need.get("mandatory").and_then(|v| v.as_bool()) != Some(false),
        };
        if required && let Some(id) = text(need, "modId") {
            found.needs(depth).insert(id);
        }
    }
    for mixin in list(tree.get("mixins")).into_iter().flatten() {
        found.configs.extend(text(&mixin, "config"));
    }
}

fn legacy(found: &mut Mod, tree: &Value) {
    let list = tree.get("modList").unwrap_or(tree).as_array();
    for part in list.into_iter().flatten() {
        if let Some(id) = part["modid"].as_str() {
            found.is(id, part["name"].as_str());
        }
    }
}

/// Before 1.13 a mod wrote what it needs into the annotation of its main class.
fn legacy_needs(
    found: &mut Mod,
    archive: &mut zip::ZipArchive<impl Read + Seek>,
    names: &[String],
) {
    static NEEDS: LazyLock<ByteRegex> =
        LazyLock::new(|| ByteRegex::new(r"(?-u)required[-a-z]*:([^;@\x00-\x1f]+)").unwrap());
    const MARK: &[u8] = b"/fml/common/Mod;";
    for name in names {
        if !name.ends_with(".class") || name.contains('$') {
            continue;
        }
        let Some(class) = read(archive, name, MAX_METADATA) else {
            continue;
        };
        if class.windows(MARK.len()).any(|part| part == MARK) {
            for need in NEEDS.captures_iter(&class) {
                let id = String::from_utf8_lossy(&need[1]);
                found.needs.insert(id.trim().to_owned());
            }
        }
    }
}

/// `[1.0,2.0)` and `>=1.0` in words that fit after "needs version".
pub(super) fn wanted(range: &str) -> Option<String> {
    static AT_LEAST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:>=\s*([^\s,<]+)|\[([^,\]]+),\s*\)?|([\w.+\-]+) or (?:later|newer|above))$")
            .unwrap()
    });
    let range = range.trim();
    let plain = |text: &str| {
        let version = text.strip_suffix('-').unwrap_or(text);
        (!version.is_empty()).then(|| version.to_owned())
    };
    if let Some(found) = AT_LEAST.captures(range) {
        let version = found.iter().skip(1).flatten().next()?;
        return plain(version.as_str()).map(|version| format!("{version} or newer"));
    }
    let exact = range.trim_start_matches('=');
    let is_version = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_digit()) && !text.contains([' ', ',', '*', '|'])
    };
    is_version(exact).then(|| exact.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write as _;

    pub(crate) fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn pack(loader: &str, jars: Vec<(&str, Vec<u8>)>) -> Pack {
        let jars = jars.into_iter().map(|(name, jar)| (name.to_owned(), jar));
        Pack::read(loader, jars)
    }

    #[test]
    fn a_pack_knows_who_needs_whom_even_through_archives_inside() {
        let inner = jar(&[(
            "fabric.mod.json",
            br#"{"id":"inner","depends":{"base":"*"}}"#,
        )]);
        let pack = pack(
            "fabric",
            vec![
                (
                    "base.jar",
                    jar(&[("fabric.mod.json", br#"{"id":"base","name":"Base"}"#)]),
                ),
                (
                    "outer.jar",
                    jar(&[
                        (
                            "fabric.mod.json",
                            br#"{"id":"outer","jars":[{"file":"META-INF/jars/inner.jar"}]}"#,
                        ),
                        ("META-INF/jars/inner.jar", &inner),
                        ("net/outer/Main.class", b""),
                    ]),
                ),
                (
                    "alone.jar",
                    jar(&[(
                        "fabric.mod.json",
                        br#"{"id":"alone","depends":{"outer":"*"}}"#,
                    )]),
                ),
            ],
        );
        let named = |set: Set| -> Vec<_> { set.iter().map(|i| pack.mods[*i].id()).collect() };
        assert_eq!(
            named(pack.close(&Set::from([2]))),
            ["base", "outer", "alone"]
        );
        assert_eq!(named(pack.dependents(&Set::from([1]))), ["outer", "alone"]);
        assert_eq!(pack.needed_by(0), 2);
        assert_eq!(pack.owner("net.outer.Main"), Some(1));
        assert_eq!(pack.mods[0].name(), "Base");
    }

    #[test]
    fn optional_needs_hold_nothing_together() {
        let toml = br#"
            [[mods]]
            modId = "main"
            displayName = "Main"
            [[dependencies.main]]
            modId = "wanted"
            type = "required"
            [[dependencies.main]]
            modId = "liked"
            type = "optional"
            [[mixins]]
            config = "main.mixins.json"
        "#;
        let other = |id: &str| {
            let toml = format!("[[mods]]\nmodId = \"{id}\"\n");
            jar(&[("META-INF/neoforge.mods.toml", toml.as_bytes())])
        };
        let pack = pack(
            "neoforge",
            vec![
                (
                    "main.jar",
                    jar(&[("META-INF/neoforge.mods.toml", toml.as_slice())]),
                ),
                ("wanted.jar", other("wanted")),
                ("liked.jar", other("liked")),
            ],
        );
        assert_eq!(pack.close(&Set::from([0])), Set::from([0, 1]));
        assert_eq!(pack.by_config("main.mixins.json"), Some(0));
    }

    #[test]
    fn old_mods_name_their_needs_in_a_class() {
        let class = b"\xca\xfe\xba\xbe\0Lnet/minecraftforge/fml/common/Mod;\0\
            required-after:base@[1.0,);after:other\0";
        let pack = pack(
            "forge",
            vec![
                (
                    "old.jar",
                    jar(&[
                        ("mcmod.info", br#"[{"modid":"old","name":"Old"}]"#),
                        ("a/Old.class", class),
                    ]),
                ),
                ("base.jar", jar(&[("mcmod.info", br#"[{"modid":"base"}]"#)])),
                (
                    "other.jar",
                    jar(&[("mcmod.info", br#"[{"modid":"other"}]"#)]),
                ),
            ],
        );
        assert_eq!(pack.close(&Set::from([0])), Set::from([0, 1]));
    }

    #[test]
    fn a_mod_names_every_class_that_it_brings_or_changes() {
        let inner = jar(&[("net/inner/Main.class", b"")]);
        let own = Mod::read(
            "neoforge",
            "own.jar".into(),
            &jar(&[
                ("net/own/Main$Part$1.class", b""),
                ("net/own/$Odd.class", b""),
                ("META-INF/versions/21/net/own/Main.class", b""),
                (
                    "META-INF/accesstransformer.cfg",
                    b"# all\npublic net.minecraft.Item id # x\n",
                ),
                (
                    "META-INF/enumextensions.json",
                    br#"{"entries":[{"enum":"net/minecraft/Rarity"}]}"#,
                ),
                (
                    "own.accesswidener",
                    b"accessWidener v2 named\naccessible method net/minecraft/Block a ()V\n",
                ),
                (
                    "META-INF/jarjar/metadata.json",
                    br#"{"jars":[{"path":"META-INF/jarjar/inner.jar"}]}"#,
                ),
                ("META-INF/jarjar/inner.jar", &inner),
            ]),
        );
        let mut classes: Vec<_> = own.classes.lines().collect();
        classes.sort_unstable();
        assert_eq!(
            classes,
            [
                "inner.jar",
                "net.inner.Main",
                "net.minecraft.Block",
                "net.minecraft.Item",
                "net.minecraft.Rarity",
                "net.own.$Odd",
                "net.own.Main",
                "own.jar",
            ]
        );
        assert!(!own.is_deep);
        let deep = jar(&[("META-INF/coremods.json", b"{}")]);
        assert!(Mod::read("forge", "deep.jar".into(), &deep).is_deep);
    }

    #[test]
    fn a_range_reads_like_a_sentence() {
        for (range, expected) in [
            (">=1.8.0", Some("1.8.0 or newer")),
            ("[2.27.3,)", Some("2.27.3 or newer")),
            ("0.8.7 or later", Some("0.8.7 or newer")),
            ("=0.6.13", Some("0.6.13")),
            (">=1.0 <2.0", None),
            ("*", None),
        ] {
            assert_eq!(wanted(range).as_deref(), expected, "{range}");
        }
    }
}
