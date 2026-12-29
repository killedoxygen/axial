use crate::launch::{ArgumentsSection, Library, VersionJson, merge_libraries_prefer_first};
use serde::Deserialize;

/// What a loader changes in the description of a version. Everything else stays the game's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Default)]
pub struct LoaderProfileFragment {
    #[serde(rename = "inheritsFrom", default)]
    pub inherits_from: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(rename = "mainClass", default)]
    pub main_class: String,
    #[serde(rename = "minimumLauncherVersion", default)]
    pub minimum_launcher_version: i32,
    #[serde(rename = "complianceLevel", default)]
    pub compliance_level: i32,
    #[serde(rename = "releaseTime", default)]
    pub release_time: String,
    #[serde(default)]
    pub time: String,
    #[serde(default)]
    pub arguments: Option<ArgumentsSection>,
    #[serde(rename = "minecraftArguments", default)]
    pub minecraft_arguments: String,
    #[serde(default)]
    pub libraries: Vec<Library>,
}

pub(super) fn compose_loader_version(
    base: &VersionJson,
    id: &str,
    fragment: &LoaderProfileFragment,
) -> VersionJson {
    fn own<T: Clone + Default + PartialEq>(own: &T, base: &T) -> T {
        if *own == T::default() { base } else { own }.clone()
    }
    VersionJson {
        id: id.to_owned(),
        inherits_from: base.id.clone(),
        materialized: true,
        kind: own(&fragment.kind, &base.kind),
        main_class: own(&fragment.main_class, &base.main_class),
        minimum_launcher_version: own(
            &fragment.minimum_launcher_version,
            &base.minimum_launcher_version,
        ),
        compliance_level: own(&fragment.compliance_level, &base.compliance_level),
        release_time: own(&fragment.release_time, &base.release_time),
        time: own(&fragment.time, &base.time),
        arguments: merge_arguments(base.arguments.as_ref(), fragment.arguments.as_ref()),
        minecraft_arguments: own(&fragment.minecraft_arguments, &base.minecraft_arguments),
        libraries: merge_libraries_prefer_first(&fragment.libraries, &base.libraries),
        ..base.clone()
    }
}

fn merge_arguments(
    base: Option<&ArgumentsSection>,
    fragment: Option<&ArgumentsSection>,
) -> Option<ArgumentsSection> {
    let parts = [base, fragment].into_iter().flatten().cloned();
    parts.reduce(|mut merged, part| {
        merged.game.extend(part.game);
        merged.jvm.extend(part.jvm);
        merged
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loader_changes_the_program_and_its_libraries_and_leaves_the_rest() {
        let base = serde_json::from_str::<VersionJson>(
            r#"{
                "id": "1.21.6",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "arguments": {"game": ["--demo"], "jvm": []},
                "assetIndex": {"id": "26", "url": "https://example.invalid/assets.json"},
                "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
                "libraries": [{"name": "org.ow2.asm:asm:9.6"}, {"name": "com.mojang:logging:1"}]
            }"#,
        )
        .unwrap();
        let fragment = serde_json::from_str::<LoaderProfileFragment>(
            r#"{
                "inheritsFrom": "1.21.6",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "arguments": {"game": ["--own"], "jvm": []},
                "libraries": [{"name": "org.ow2.asm:asm:9.9"}]
            }"#,
        )
        .unwrap();
        let composed = compose_loader_version(&base, "own-id", &fragment);
        assert_eq!(
            (composed.id.as_str(), composed.inherits_from.as_str()),
            ("own-id", "1.21.6")
        );
        assert_eq!(composed.main_class, fragment.main_class);
        assert_eq!(composed.asset_index, base.asset_index);
        assert_eq!(composed.java_version, base.java_version);
        assert_eq!(composed.arguments.unwrap().game.len(), 2);
        let names = composed
            .libraries
            .iter()
            .map(|library| library.name.as_str());
        assert_eq!(
            names.collect::<Vec<_>>(),
            ["org.ow2.asm:asm:9.9", "com.mojang:logging:1"]
        );
    }
}
