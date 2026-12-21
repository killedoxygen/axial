//! Optional native Java 17 and library set for the Intel macOS client.
//! The compiler sees the same classpath the JVM will run. The ordinary
//! installation, including its original Java receipt, stays intact.

use super::{Input, ManagedLibraryOperation, Path, java_path_argument};
use crate::{
    launch::model::LaunchOptions,
    runtime::discovery::{RuntimeDiscovery, SelectedRuntime},
    settings::ConfigPerformanceMode,
    tasks::CancellationToken,
};
use axial_minecraft::{
    JavaArchitecture, JavaVersion, VersionJson,
    launch::{
        JAVA_RUNTIME_ALPHA, JAVA_RUNTIME_BETA, JAVA_RUNTIME_GAMMA, JAVA_RUNTIME_LEGACY,
        maven_to_path,
    },
};

pub(super) struct Platform {
    pub stock: Vec<String>,
    pub runtime: SelectedRuntime,
}

// Only these signed releases were checked against the Intel library layouts.
// The normal inventory and compiler still verify the installed client bytes.
const RELEASES: &[(&str, &str)] = &[
    ("1.13", "c0b970952cdd279912da384cdbfc0c26e6c6090b"),
    ("1.13.1", "8de235e5ec3a7fce168056ea395d21cbdec18d7c"),
    ("1.13.2", "30bfe37a8db404db11c7edf02cb5165817afb4d9"),
    ("1.14", "7a762a59345c13af7d87111207a93f5a8607f6c0"),
    ("1.14.1", "55ba86ddcbc3579397f41910463ffd4056e1e523"),
    ("1.14.2", "ca6c5a139045967229975c0c0b7f93e78b4314c2"),
    ("1.14.3", "af100b34ec7ef2b8b9cf7775b544d21d690dddec"),
    ("1.14.4", "8c325a0c5bd674dd747d6ebaa4c791fd363ad8a9"),
    ("1.15", "7b07fd09d1e3aae1bc7a1304fedc73bfe5d81800"),
    ("1.15.1", "8b11614bea9293592a947ea8f4fd72981ea66677"),
    ("1.15.2", "e3f78cd16f9eb9a52307ed96ebec64241cc5b32d"),
    ("1.16", "228fdf45541c4c2fe8aec4f20e880cb8fcd46621"),
    ("1.16.1", "c9abbe8ee4fa490751ca70635340b7cf00db83ff"),
    ("1.16.2", "653e97a2d1d76f87653f02242d243cdee48a5144"),
    ("1.16.3", "1321521b2caf934f7fc9665aab7e059a7b2bfcdf"),
    ("1.16.4", "1952d94a0784e7abda230aae6a1e8fc0522dba99"),
    ("1.16.5", "37fd3c903861eeff3bc24b71eed48f828b5269c8"),
    ("1.17", "1cf89c77ed5e72401b869f66410934804f3d6f52"),
    ("1.17.1", "8d9b65467c7913fcf6f5b2e729d44a1e00fde150"),
    ("1.18", "d49eb6caed53d23927648c97451503442f9e26fd"),
    ("1.18.1", "7e46fb47609401970e2818989fa584fd467cd036"),
    ("1.18.2", "2e9a3e3107cca00d6bc9c97bf7d149cae163ef21"),
];

fn eligible(version: &VersionJson, loader: &str, options: &LaunchOptions) -> bool {
    let Some(client) = &version.downloads.client else {
        return false;
    };
    let java = &version.java_version;
    let expected = match version.id.split('.').nth(1) {
        Some("18") => (JAVA_RUNTIME_BETA, 17),
        Some("17") => (JAVA_RUNTIME_ALPHA, 16),
        _ => (JAVA_RUNTIME_LEGACY, 8),
    };
    loader == "vanilla"
        && version.kind == "release"
        && version.main_class == "net.minecraft.client.main.Main"
        && options.performance_mode == ConfigPerformanceMode::Managed
        && options.jvm_preset.is_empty()
        && options.extra_jvm_args.is_empty()
        && (java.component.as_str(), java.major_version) == expected
        && RELEASES.contains(&(version.id.as_str(), client.sha1.as_str()))
}

pub(crate) async fn installed(
    discovery: &RuntimeDiscovery,
    version: &VersionJson,
    loader: &str,
    options: &LaunchOptions,
    cancel: &CancellationToken,
) -> Option<SelectedRuntime> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || !eligible(version, loader, options)
    {
        return None;
    }
    let gamma = JavaVersion {
        component: JAVA_RUNTIME_GAMMA.into(),
        major_version: 17,
    };
    let runtime = discovery.select(&gamma, "", cancel).await.ok()?;
    (runtime.managed.is_some() && runtime.probe.architecture() == JavaArchitecture::Aarch64)
        .then_some(runtime)
}

impl Platform {
    // Before 1.18, Minecraft calls glfwSetWindowIcon on Cocoa. Require its
    // guard in the verified output before changing Java or libraries.
    pub fn compatible(java: u32, window_icon: bool) -> bool {
        java == 17 || (matches!(java, 8 | 16) && window_icon)
    }

    pub fn bind(
        runtime: SelectedRuntime,
        version: &VersionJson,
        root: &Path,
        op: &ManagedLibraryOperation,
        libraries: &mut Vec<Input>,
        client: &Input,
    ) -> Option<Self> {
        let stock = libraries
            .iter()
            .chain([client])
            .map(|file| java_path_argument(&file.path).ok())
            .collect::<Option<_>>()?;
        let native = translate(root, version, libraries)?;
        op.observe_validated(|| {
            for (file, &(_, size, _)) in native.iter().zip(BUNDLE) {
                let observed = op.observe_file(&file.relative(root).ok()?).ok()??;
                if observed.size() != size {
                    return None;
                }
            }
            Some(())
        })
        .ok()??;
        *libraries = native;
        Some(Self { stock, runtime })
    }

    pub fn valid(&self) -> bool {
        let probe = &self.runtime.probe;
        probe.revalidate().is_ok()
            && self
                .runtime
                .managed
                .as_ref()
                .is_some_and(|receipt| receipt.validate_program(probe.executable()).is_ok())
    }
}

fn translate(root: &Path, version: &VersionJson, stock: &[Input]) -> Option<Vec<Input>> {
    let dir = root.join("libraries");
    let path = |coord: &str| dir.join(maven_to_path(coord));
    let minor = version.id.split('.').nth(1)?.parse::<u8>().ok()?;
    let lwjgl = match version.id.as_str() {
        "1.14.3" => "3.2.2",
        _ if minor == 13 => "3.1.6",
        _ => "3.2.1",
    };
    let (jna, platform) = match version.id.as_str() {
        "1.18.2" => ("5.10.0", "jna-platform:5.10.0"),
        "1.18" | "1.18.1" => ("5.9.0", "jna-platform:5.9.0"),
        "1.17" | "1.17.1" => ("5.8.0", "jna-platform:5.8.0"),
        _ => ("4.4.0", "platform:3.4.0"),
    };
    let mut expected = vec![
        path("ca.weblite:java-objc-bridge:1.0.0"),
        path("ca.weblite:java-objc-bridge:1.0.0:natives-osx"),
        path(&format!("net.java.dev.jna:jna:{jna}")),
        path(&format!("net.java.dev.jna:{platform}")),
    ];
    let mut native = Vec::with_capacity(stock.len() + 1);
    for &(name, _, digest) in BUNDLE {
        native.push(Input {
            path: path(name),
            sha256: digest.into(),
        });
        if let Some(module) = name
            .strip_prefix("org.lwjgl:")
            .and_then(|n| n.strip_suffix(":3.3.1"))
        {
            if module == "lwjgl-tinyfd" && minor < 15 {
                continue;
            }
            let coord = format!("org.lwjgl:{module}:{lwjgl}");
            expected.push(path(&coord));
            expected.push(path(&format!("{coord}:natives-macos")));
        }
    }
    for file in stock {
        if let Some(i) = expected.iter().position(|p| *p == file.path) {
            expected.swap_remove(i);
        } else if ["org/lwjgl", "ca/weblite", "net/java/dev/jna"]
            .iter()
            .any(|group| file.path.starts_with(dir.join(group)))
        {
            return None;
        } else {
            native.push(file.clone());
        }
    }
    expected.is_empty().then_some(native)
}

// Official 1.19.4 macOS arm64 artifacts. Build::verify_inputs checks each
// SHA-256 on cold publication and binds the exact revisions on reuse.
#[rustfmt::skip]
const BUNDLE: &[(&str, u64, &str)] = &[
    ("ca.weblite:java-objc-bridge:1.1", 1330045,
     "77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332"),
    ("net.java.dev.jna:jna-platform:5.12.1", 1356627,
     "8ce969116cac95bd61b07a8d5e07174b352e63301473caac72c395e3c08488d2"),
    ("net.java.dev.jna:jna:5.12.1", 1866196,
     "91a814ac4f40d60dee91d842e1a8ad874c62197984403d0e3c30d39e55cf53b3"),
    ("org.lwjgl:lwjgl-glfw:3.3.1", 128801,
     "08bbc34eb752f863e37f83ab1c7b0c22f7cb26d0f8fb0a4a4a8c6028ac45b385"),
    ("org.lwjgl:lwjgl-glfw:3.3.1:natives-macos-arm64", 129077,
     "9c795578748d58f42d5d472ed80d2e96993bd4fb1ffc0058ceda2c631ef3989a"),
    ("org.lwjgl:lwjgl-jemalloc:3.3.1", 36601,
     "ee49fc0a8d9456452e54cd6f777823eda666e2c63fc14d65b2fd2cc2cfed5dbe"),
    ("org.lwjgl:lwjgl-jemalloc:3.3.1:natives-macos-arm64", 103475,
     "e74d0e13ac02f4102c20c17f0d416608ad85343495ecae30029df6568bac2d27"),
    ("org.lwjgl:lwjgl-openal:3.3.1", 88237,
     "7325ee1b91a8a10c0626c69b557a88f2df6ac1bdca0e52e2a92d324249f2cad0"),
    ("org.lwjgl:lwjgl-openal:3.3.1:natives-macos-arm64", 346125,
     "c22ecbcef8fee4aeeaf981032df3e2cbc30a911a90252edac1f149797d587575"),
    ("org.lwjgl:lwjgl-opengl:3.3.1", 921563,
     "e436d2144f3a36fff772fd64233316809b795f390defd4d55660fc686e7c2834"),
    ("org.lwjgl:lwjgl-opengl:3.3.1:natives-macos-arm64", 41665,
     "dbd110044eae8adbca8e3c7a730529a351559e74cea887bb3cd6ef0dc016f295"),
    ("org.lwjgl:lwjgl-stb:3.3.1", 112380,
     "64e5ccce2fc7cbcf0c834a5be8642d9e2498ce3fe31c14ff1df741878a3f8121"),
    ("org.lwjgl:lwjgl-stb:3.3.1:natives-macos-arm64", 178408,
     "0d7a0ff2db68f3abe4169167e2f489dff77bda282f42f86e41e944be7c436dd8"),
    ("org.lwjgl:lwjgl-tinyfd:3.3.1", 6767,
     "488f51ed95f0fac48d1d87cb0e3bac08c012dcbf6ef3c1688685d708cdbccd56"),
    ("org.lwjgl:lwjgl-tinyfd:3.3.1:natives-macos-arm64", 41380,
     "118d5589765d6686d4783719c2de8ca665a2497d8b9dc28ad34fd10ed5343faa"),
    ("org.lwjgl:lwjgl:3.3.1", 724243,
     "cf83f90e32fb973ff5edfca4ef35f55ca51bb70a579b6a1f290744f552e8e484"),
    ("org.lwjgl:lwjgl:3.3.1:natives-macos-arm64", 42693,
     "7197e89ab80a2a2183b4ee925ccb44e572f0cb757a92776adf8265269200a36a"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn release(id: &str) -> VersionJson {
        let (_, sha) = RELEASES.iter().find(|r| r.0 == id).unwrap();
        serde_json::from_value(serde_json::json!({
            "id":id, "type":"release", "mainClass":"net.minecraft.client.main.Main",
            "downloads":{"client":{"sha1":sha}},
            "javaVersion":{"component":"jre-legacy","majorVersion":8}
        }))
        .unwrap()
    }

    #[test]
    fn older_clients_require_an_emitted_cocoa_guard() {
        for java in [8, 16] {
            assert!(!Platform::compatible(java, false));
            assert!(Platform::compatible(java, true));
        }
        assert!(Platform::compatible(17, false));
        assert!(!Platform::compatible(21, true));
    }

    #[test]
    fn only_managed_official_vanilla_can_switch_platform() {
        let mut v = release("1.16.5");
        let mut options = LaunchOptions::default();
        assert!(eligible(&v, "vanilla", &options));
        assert!(!eligible(&v, "fabric", &options));
        options.jvm_preset = "legacy".into();
        assert!(!eligible(&v, "vanilla", &options));
        options.jvm_preset.clear();
        v.java_version.major_version = 17;
        assert!(!eligible(&v, "vanilla", &options));
        v.java_version.major_version = 8;
        v.id = "1.16.4".into();
        assert!(!eligible(&v, "vanilla", &options));
    }

    #[test]
    fn only_a_complete_intel_library_set_can_be_replaced() {
        let root = Path::new("fixture");
        let file = |coord: &str| Input {
            path: root.join("libraries").join(maven_to_path(coord)),
            sha256: String::new(),
        };
        let version = release("1.14.3");
        let mut stock = vec![
            file("com.example:before:1"),
            file("ca.weblite:java-objc-bridge:1.0.0"),
            file("net.java.dev.jna:jna:4.4.0"),
            file("net.java.dev.jna:platform:3.4.0"),
        ];
        for suffix in ["", "-stb", "-glfw", "-jemalloc", "-openal", "-opengl"] {
            let name = format!("org.lwjgl:lwjgl{suffix}:3.2.2");
            stock.extend([file(&name), file(&format!("{name}:natives-macos"))]);
        }
        assert!(translate(root, &version, &stock).is_none());
        stock.push(file("ca.weblite:java-objc-bridge:1.0.0:natives-osx"));
        stock.push(file("com.example:after:1"));
        let native = translate(root, &version, &stock).unwrap();
        assert_eq!(native.len(), 19);
        for (input, &(coord, size, hash)) in native.iter().zip(BUNDLE) {
            assert!(size > 0 && hash.len() == 64 && hex::decode(hash).is_ok());
            assert_eq!(input.path, file(coord).path);
            assert_eq!(input.sha256, hash);
        }
        assert_eq!(native[17].path, stock[0].path);
        assert_eq!(native[18].path, stock.last().unwrap().path);
        assert!(translate(root, &release("1.14.4"), &stock).is_none());
        stock.push(file("org.lwjgl:other:1"));
        assert!(translate(root, &version, &stock).is_none());
        stock.pop();
        stock[1] = stock[2].clone();
        assert!(translate(root, &version, &stock).is_none());
    }
}
