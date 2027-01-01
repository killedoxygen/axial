//! Libraries that stand in for the ones that the metadata names.
//!
//! Current updates of Java 8 broke two generations of Forge. The loader of 1.16
//! has a repaired release, and a tweaker of our own repairs that of 1.7.
//!
//! Mojang names no arm64 macOS library before 1.19. The replacements keep the
//! API that older clients call: LWJGL 2.9.4 for every LWJGL 2 client, and LWJGL
//! 3.3.1, the release Mojang moved to for Apple silicon, for every LWJGL 3
//! client.
//!
//! `runtime/libraries` builds and documents the artifacts that nobody publishes.

use super::{Argument, ArgumentsSection, Library, LibraryArtifact, LibraryDownload};
use crate::rules::{Environment, evaluate_rules};
use std::collections::HashSet;

const MODLAUNCHER: &str = "cpw.mods:modlauncher:8.1.3";
const TWEAKS: &str = "run.axial:tweaks:1";
const TWEAKER: &str = "axial.launchwrapper.Tweaks";
const LWJGL_2: &str = "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209";
const LWJGL_2_UTIL: &str = "org.lwjgl.lwjgl:lwjgl_util:2.9.4-nightly-20150209";
const LWJGL_2_NATIVES: &str =
    "org.lwjgl.lwjgl:lwjgl-platform:2.9.4-nightly-20150209:natives-osx-arm64";
const LWJGL_MEMBERS: &str = "run.axial:lwjgl-members:3.1.2";
const GLFW_ICONS: &str = "run.axial:glfw-icons:3.3.1:natives-macos-arm64";
const OPENAL_NATIVES: &str = "org.lwjgl:lwjgl-openal:3.3.1:natives-macos-arm64";
const JINPUT_NATIVES: &str = "net.java.jinput:jinput:2.0.10:natives-all";
const JNA: &str = "net.java.dev.jna:jna:5.12.1";
const JNA_PLATFORM: &str = "net.java.dev.jna:jna-platform:5.12.1";
const OBJC_BRIDGE: &str = "ca.weblite:java-objc-bridge:1.1-java8";

/// Name, SHA-1 and size of every replacement.
#[rustfmt::skip]
const JARS: &[(&str, &str, i64)] = &[
    (MODLAUNCHER, "6d0bfd78e025a87d43985e30907aa9ecbc51b2d6", 126747),
    (TWEAKS, "432c24dddbcaffadb739e73c6fdd586eb90d925d", 2436),
    (LWJGL_2, "697517568c68e78ae0b4544145af031c81082dfe", 1047168),
    (LWJGL_2_UTIL, "d51a7c040a721d13efdfbd34f8b257b2df882ad0", 173887),
    (LWJGL_2_NATIVES, "a937f24eb54b7d87d62a349c4cc5f2ac9fb21864", 86582),
    (LWJGL_MEMBERS, "ee80724a79f7b7d39242396932f3a18ff5cd4fa4", 37794),
    (GLFW_ICONS, "aee88a4e36c29f0c29719ca8df7228e5eaeae01a", 845),
    (OBJC_BRIDGE, "28078091f4f4986f547c622a1db5fbfb1dc1eea4", 71292),
    (JINPUT_NATIVES, "d3c92af9ffdc5923bef52e3dfd4ea10148290a1b", 255841),
    (JNA, "b1e93a735caea94f503e95e6fe79bf9cdc1e985d", 1866196),
    (JNA_PLATFORM, "097406a297c852f4a41e688a176ec675f72e8329", 1356627),
    ("org.lwjgl:lwjgl:3.3.1", "ae58664f88e18a9bb2c77b063833ca7aaec484cb", 724243),
    ("org.lwjgl:lwjgl:3.3.1:natives-macos-arm64", "71d0d5e469c9c95351eb949064497e3391616ac9", 42693),
    ("org.lwjgl:lwjgl-glfw:3.3.1", "cbac1b8d30cb4795149c1ef540f912671a8616d0", 128801),
    ("org.lwjgl:lwjgl-glfw:3.3.1:natives-macos-arm64", "cac0d3f712a3da7641fa174735a5f315de7ffe0a", 129077),
    ("org.lwjgl:lwjgl-jemalloc:3.3.1", "a817bcf213db49f710603677457567c37d53e103", 36601),
    ("org.lwjgl:lwjgl-jemalloc:3.3.1:natives-macos-arm64", "e577b87d8ad2ade361aaea2fcf226c660b15dee8", 103475),
    ("org.lwjgl:lwjgl-openal:3.3.1", "2623a6b8ae1dfcd880738656a9f0243d2e6840bd", 88237),
    (OPENAL_NATIVES, "23d55e7490b57495320f6c9e1936d78fd72c4ef8", 346125),
    ("org.lwjgl:lwjgl-opengl:3.3.1", "831a5533a21a5f4f81bbc51bb13e9899319b5411", 921563),
    ("org.lwjgl:lwjgl-opengl:3.3.1:natives-macos-arm64", "eafe34b871d966292e8db0f1f3d6b8b110d4e91d", 41665),
    ("org.lwjgl:lwjgl-stb:3.3.1", "b119297cf8ed01f247abe8685857f8e7fcf5980f", 112380),
    ("org.lwjgl:lwjgl-stb:3.3.1:natives-macos-arm64", "fcf073ed911752abdca5f0b00a53cfdf17ff8e8b", 178408),
    ("org.lwjgl:lwjgl-tinyfd:3.3.1", "0ff1914111ef2e3e0110ef2dabc8d8cdaad82347", 6767),
    ("org.lwjgl:lwjgl-tinyfd:3.3.1:natives-macos-arm64", "972ecc17bad3571e81162153077b4d47b7b9eaa9", 41380),
];

/// The artifacts that Axial brings along, built by `runtime/libraries/build.py`.
#[rustfmt::skip]
const BUNDLED: &[(&str, &[u8])] = &[
    (TWEAKS, include_bytes!("../../../../runtime/libraries/tweaks.jar")),
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    (LWJGL_2_NATIVES, include_bytes!("../../../../runtime/libraries/lwjgl-natives.jar")),
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    (LWJGL_MEMBERS, include_bytes!("../../../../runtime/libraries/lwjgl-members.jar")),
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    (GLFW_ICONS, include_bytes!("../../../../runtime/libraries/glfw-icons.jar")),
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    (OBJC_BRIDGE, include_bytes!("../../../../runtime/libraries/java-objc-bridge.jar")),
];

/// A library that comes with the launcher instead of a download.
pub(crate) fn bundled(url: &str) -> Option<&'static [u8]> {
    let name = url.strip_prefix(BUNDLED_SCHEME)?;
    BUNDLED
        .iter()
        .find_map(|&(bundled, bytes)| (bundled == name).then_some(bytes))
}

const BUNDLED_SCHEME: &str = "axial:";

/// Replaces the selected libraries that this computer or its Java cannot run
/// and returns what took their place. The result maps to itself, so a stored
/// one can be derived again. Loader profiles name some of these libraries too.
pub(crate) fn replace_libraries(
    libraries: &mut Vec<Library>,
    arguments: Option<&mut ArgumentsSection>,
    legacy_arguments: &mut String,
    env: &Environment,
) -> Vec<LibraryArtifact> {
    let mut set = Set::default();
    let sorts_tweakers = libraries.iter().any(|lib| {
        lib.name.starts_with("net.minecraft:launchwrapper:") && release(&lib.name) >= [1, 7, 0]
    }) && legacy_arguments.contains("cpw.mods.fml.common.launcher.FMLTweaker");
    if sorts_tweakers {
        set.add(TWEAKS);
        if !legacy_arguments.contains(TWEAKER) {
            // The first tweaker names the class to start, so this one comes last.
            legacy_arguments.push_str(" --tweakClass ");
            legacy_arguments.push_str(TWEAKER);
        }
    }
    let apple_silicon = env.os_name == "osx" && env.os_arch == "arm64";
    let lwjgl = libraries
        .iter()
        .find(|lib| {
            let native = lib.natives.contains_key(&env.os_name);
            apple_silicon && native && lib.name.starts_with("org.lwjgl:")
        })
        .map(|lib| release(&lib.name))
        .filter(|&release| release <= [3, 3, 1]);
    if lwjgl.is_some_and(|release| release < [3, 1, 6]) {
        set.add(LWJGL_MEMBERS);
    }
    // Snapshots from 22w16a on bring LWJGL 3.3.1 themselves and only miss its natives.
    if lwjgl.is_some_and(|release| release < [3, 3, 1]) {
        set.add(GLFW_ICONS);
        let library = "-Dorg.lwjgl.glfw.libname=${natives_directory}/libglfw-icons.dylib";
        if let Some(arguments) = arguments {
            arguments.jvm.push(Argument {
                value: vec![library.into()],
                ..Default::default()
            });
        }
    }
    for library in std::mem::take(libraries) {
        let names = if !evaluate_rules(&library.rules, env) {
            Vec::new()
        } else if library.name.starts_with("cpw.mods:modlauncher:8.0.") {
            vec![MODLAUNCHER.into()]
        } else if apple_silicon {
            native_libraries(&library.name, lwjgl.is_some())
        } else {
            Vec::new()
        };
        if names.is_empty() && !set.added.contains(&library.name) {
            set.libraries.push(library);
        }
        for name in names {
            set.add(&name);
        }
    }
    *libraries = set.libraries;
    set.artifacts
}

#[derive(Default)]
struct Set {
    libraries: Vec<Library>,
    added: HashSet<String>,
    artifacts: Vec<LibraryArtifact>,
}

impl Set {
    fn add(&mut self, name: &str) {
        if let Some((library, artifact)) = library(name)
            && self.added.insert(name.to_owned())
        {
            self.libraries.push(library);
            self.artifacts.push(artifact);
        }
    }
}

/// What stands in for one Intel library; empty to keep it.
fn native_libraries(name: &str, intel_lwjgl_3: bool) -> Vec<String> {
    let mut parts = name.split(':');
    let names: &[&str] = match (parts.next(), parts.next()) {
        (Some("org.lwjgl.lwjgl"), Some("lwjgl")) => &[LWJGL_2],
        (Some("org.lwjgl.lwjgl"), Some("lwjgl_util")) => &[LWJGL_2_UTIL],
        (Some("org.lwjgl.lwjgl"), Some("lwjgl-platform")) => &[LWJGL_2_NATIVES, OPENAL_NATIVES],
        (Some("net.java.jinput"), Some("jinput-platform")) => &[JINPUT_NATIVES],
        // JNA runs on arm64 macOS since 5.7.
        (Some("net.java.dev.jna"), Some("jna")) if release(name) < [5, 7, 0] => &[JNA],
        (Some("net.java.dev.jna"), Some("platform" | "jna-platform"))
            if release(name) < [5, 7, 0] =>
        {
            &[JNA_PLATFORM]
        }
        (Some("ca.weblite"), Some("java-objc-bridge")) if release(name) < [1, 1, 0] => {
            &[OBJC_BRIDGE]
        }
        (Some("org.lwjgl"), Some(module)) if intel_lwjgl_3 => {
            let jar = format!("org.lwjgl:{module}:3.3.1");
            return vec![format!("{jar}:natives-macos-arm64"), jar];
        }
        _ => &[],
    };
    names.iter().map(|&name| name.to_owned()).collect()
}

/// The numbers a Maven version starts with.
fn release(name: &str) -> [u32; 3] {
    let version = name.split(':').nth(2).unwrap_or_default();
    let mut numbers = version
        .split(['.', '-'])
        .map_while(|number| number.parse().ok());
    std::array::from_fn(|_| numbers.next().unwrap_or(0))
}

fn library(name: &str) -> Option<(Library, LibraryArtifact)> {
    let &(_, sha1, size) = JARS.iter().find(|jar| jar.0 == name)?;
    let parts = name.split(':').collect::<Vec<_>>();
    let [group, artifact, version, ref classifier @ ..] = parts[..] else {
        return None;
    };
    let file = [&[artifact, version], classifier].concat().join("-");
    let path = format!(
        "{}/{artifact}/{version}/{file}.jar",
        group.replace('.', "/")
    );
    let url = match name {
        TWEAKS | LWJGL_2_NATIVES | LWJGL_MEMBERS | GLFW_ICONS | OBJC_BRIDGE => {
            format!("{BUNDLED_SCHEME}{name}")
        }
        MODLAUNCHER => format!("https://maven.minecraftforge.net/{path}"),
        JINPUT_NATIVES => format!("https://repo1.maven.org/maven2/{path}"),
        _ => format!("https://libraries.minecraft.net/{path}"),
    };
    let artifact = LibraryArtifact {
        path,
        sha1: sha1.into(),
        size,
        url,
    };
    let library = Library {
        name: name.into(),
        downloads: Some(LibraryDownload {
            artifact: Some(artifact.clone()),
            ..Default::default()
        }),
        ..Default::default()
    };
    Some((library, artifact))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::VersionJson;
    use crate::launch::resolve_libraries;
    use crate::rules::default_environment;
    use sha1::Digest as _;
    use std::path::Path;

    fn environment() -> Environment {
        Environment {
            os_name: "osx".into(),
            os_arch: "arm64".into(),
            ..default_environment()
        }
    }

    fn replace(version: &mut VersionJson, env: &Environment) -> Vec<LibraryArtifact> {
        let (arguments, legacy) = (&mut version.arguments, &mut version.minecraft_arguments);
        replace_libraries(&mut version.libraries, arguments.as_mut(), legacy, env)
    }

    fn version(libraries: serde_json::Value) -> VersionJson {
        serde_json::from_value(serde_json::json!({
            "id": "test", "arguments": {}, "libraries": libraries
        }))
        .unwrap()
    }

    fn intel(name: &str, key: &str) -> serde_json::Value {
        let jar = serde_json::json!({ "path": format!("{name}.jar"), "url": "https://a.invalid" });
        serde_json::json!({ "name": name, "natives": { "osx": key },
            "downloads": { "artifact": jar, "classifiers": { key: jar } } })
    }

    fn plain(name: &str) -> serde_json::Value {
        serde_json::json!({ "name": name })
    }

    fn selected(version: &VersionJson) -> Vec<String> {
        resolve_libraries(version, Path::new("root"), &environment())
            .into_iter()
            .map(|library| library.name)
            .collect()
    }

    #[test]
    fn every_replacement_is_complete_and_the_carried_ones_are_the_pinned_bytes() {
        for &(name, sha1, size) in JARS {
            let (_, jar) = library(name).unwrap();
            assert_eq!((jar.sha1.as_str(), jar.size), (sha1, size));
            assert_eq!(Path::new(&jar.path), crate::launch::maven_to_path(name));
            if let Some(bytes) = bundled(&jar.url) {
                assert_eq!(bytes.len() as i64, size, "{name}");
                assert_eq!(hex::encode(sha1::Sha1::digest(bytes)), sha1, "{name}");
            } else {
                let carried = jar.url.starts_with(BUNDLED_SCHEME);
                let macos = cfg!(all(target_os = "macos", target_arch = "aarch64"));
                assert!(!carried || !macos && name != TWEAKS, "{name}");
            }
        }
    }

    #[test]
    fn an_lwjgl_2_client_gets_one_native_set_whatever_release_it_names() {
        for release in ["2.9.0", "2.9.1-nightly-20131017", "2.9.2-nightly-20140822"] {
            let mut version = version(serde_json::json!([
                plain("net.java.jinput:jinput:2.0.5"),
                plain(&format!("org.lwjgl.lwjgl:lwjgl:{release}")),
                plain(&format!("org.lwjgl.lwjgl:lwjgl_util:{release}")),
                intel(&format!("org.lwjgl.lwjgl:lwjgl-platform:{release}"), "natives-osx"),
                { "name": "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209",
                  "rules": [{ "action": "allow" }, { "action": "disallow", "os": { "name": "osx" } }] },
                intel("net.java.jinput:jinput-platform:2.0.5", "natives-osx"),
                plain("net.java.dev.jna:jna:3.4.0"),
                plain("net.java.dev.jna:platform:3.4.0"),
            ]));
            let artifacts = replace(&mut version, &environment());
            let expected = [
                "net.java.jinput:jinput:2.0.5",
                LWJGL_2,
                LWJGL_2_UTIL,
                LWJGL_2_NATIVES,
                OPENAL_NATIVES,
                JINPUT_NATIVES,
                JNA,
                JNA_PLATFORM,
            ];
            assert_eq!(selected(&version), expected);
            assert_eq!(artifacts.len(), 7);
            assert!(version.arguments.as_ref().unwrap().jvm.is_empty());
            let native = resolve_libraries(&version, Path::new("root"), &environment());
            assert_eq!(native.iter().filter(|library| library.is_native).count(), 3);
            let stored = version.clone();
            replace(&mut version, &environment());
            assert_eq!(version, stored);
        }
    }

    #[test]
    fn an_lwjgl_3_client_gets_the_first_native_release() {
        for (release, members, icons) in [
            ("3.1.2", true, true),
            ("3.1.6", false, true),
            ("3.2.1", false, true),
            ("3.3.1", false, false),
        ] {
            let mut libraries = Vec::new();
            for module in ["lwjgl", "lwjgl-glfw", "lwjgl-stb"] {
                let name = format!("org.lwjgl:{module}:{release}");
                libraries.extend([plain(&name), intel(&name, "natives-macos")]);
            }
            for name in ["ca.weblite:java-objc-bridge:1.0.0"; 2] {
                libraries.push(plain(name));
            }
            libraries.push(plain("net.java.dev.jna:jna:5.8.0"));
            let mut version = version(libraries.into());
            replace(&mut version, &environment());
            let names = selected(&version);
            assert_eq!(names.iter().any(|name| name == LWJGL_MEMBERS), members);
            assert_eq!(names.iter().any(|name| name == GLFW_ICONS), icons);
            assert_eq!(
                version.arguments.as_ref().unwrap().jvm.len(),
                usize::from(icons)
            );
            // The classes with the restored members precede the ones they stand in for.
            assert!(!members || names[0] == LWJGL_MEMBERS);
            for module in ["lwjgl", "lwjgl-glfw", "lwjgl-stb"] {
                let name = format!("org.lwjgl:{module}:3.3.1");
                let count = |name: &str| names.iter().filter(|other| *other == name).count();
                assert_eq!(count(&name), 1);
                assert_eq!(count(&format!("{name}:natives-macos-arm64")), 1);
            }
            assert_eq!(
                names[names.len() - 2..],
                [OBJC_BRIDGE, "net.java.dev.jna:jna:5.8.0"]
            );
            let stored = version.clone();
            assert!(replace(&mut version, &environment()).is_empty());
            assert_eq!(version, stored);
        }
    }

    #[test]
    fn clients_with_native_libraries_keep_them() {
        let mut version = version(serde_json::json!([
            plain("org.lwjgl:lwjgl:3.3.1"),
            plain("org.lwjgl:lwjgl:3.3.1:natives-macos"),
            plain("org.lwjgl:lwjgl:3.3.1:natives-macos-arm64"),
            intel("org.lwjgl:lwjgl-glfw:3.3.3", "natives-macos"),
            plain("ca.weblite:java-objc-bridge:1.1"),
            plain("net.java.dev.jna:jna:5.10.0"),
        ]));
        let original = version.clone();
        assert!(replace(&mut version, &environment()).is_empty());
        assert_eq!(version, original);
    }

    #[test]
    fn a_loader_that_current_java_broke_is_repaired_everywhere() {
        let linux = Environment {
            os_name: "linux".into(),
            os_arch: "x86_64".into(),
            ..default_environment()
        };
        let mut modern = version(serde_json::json!([
            plain("org.ow2.asm:asm:7.2"),
            plain("cpw.mods:modlauncher:8.0.9"),
            plain("cpw.mods:grossjava9hacks:1.3.0"),
        ]));
        assert_eq!(replace(&mut modern, &linux).len(), 1);
        assert_eq!(modern.libraries[1].name, MODLAUNCHER);
        assert_eq!(modern.libraries.len(), 3);
        for kept in ["cpw.mods:modlauncher:7.0.1", "cpw.mods:modlauncher:8.1.3"] {
            let mut version = version(serde_json::json!([plain(kept)]));
            assert!(replace(&mut version, &linux).is_empty());
            assert_eq!(version.libraries[0].name, kept);
        }

        const FML: &str = "--username a --tweakClass cpw.mods.fml.common.launcher.FMLTweaker";
        for (wrapper, arguments, repaired) in [
            ("1.9", FML, true),
            ("1.12", FML, true),
            ("1.3", FML, false),
            (
                "1.12",
                "--tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker",
                false,
            ),
            ("1.12", "", false),
        ] {
            let wrapper = format!("net.minecraft:launchwrapper:{wrapper}");
            let mut version = version(serde_json::json!([plain(&wrapper)]));
            version.minecraft_arguments = arguments.into();
            assert_eq!(replace(&mut version, &linux).len(), usize::from(repaired));
            let added = if repaired {
                " --tweakClass axial.launchwrapper.Tweaks"
            } else {
                ""
            };
            assert_eq!(version.minecraft_arguments, format!("{arguments}{added}"));
            let stored = version.clone();
            assert_eq!(replace(&mut version, &linux).len(), usize::from(repaired));
            assert_eq!(version, stored);
        }
    }
}
