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
    launch::{JAVA_RUNTIME_BETA, JAVA_RUNTIME_GAMMA, maven_to_path},
};

pub(super) struct Platform {
    pub stock: Vec<String>,
    pub runtime: SelectedRuntime,
}

pub(crate) async fn installed(
    discovery: &RuntimeDiscovery,
    version: &VersionJson,
    loader: &str,
    options: &LaunchOptions,
    cancel: &CancellationToken,
) -> Option<SelectedRuntime> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || loader != "vanilla"
        || options.performance_mode != ConfigPerformanceMode::Managed
        || !options.jvm_preset.is_empty()
        || version.java_version.component != JAVA_RUNTIME_BETA
        || version.java_version.major_version != 17
        || version.downloads.client.as_ref()?.sha1 != "2e9a3e3107cca00d6bc9c97bf7d149cae163ef21"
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
    pub fn bind(
        runtime: SelectedRuntime,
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
        let native = translate(root, libraries)?;
        op.observe_validated(|| {
            for (file, &(_, _, size, _)) in native.iter().zip(BUNDLE) {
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

fn translate(root: &Path, stock: &[Input]) -> Option<Vec<Input>> {
    let dir = root.join("libraries");
    let mut native = Vec::with_capacity(stock.len());
    let mut expected = Vec::new();
    for &(old, name, _, digest) in BUNDLE {
        let path = dir.join(maven_to_path(name));
        expected.push(dir.join(maven_to_path(old)));
        native.push(Input {
            path,
            sha256: digest.into(),
        });
    }
    expected.push(dir.join(maven_to_path(
        "ca.weblite:java-objc-bridge:1.0.0:natives-osx",
    )));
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
const BUNDLE: &[(&str, &str, u64, &str)] = &[
    ("ca.weblite:java-objc-bridge:1.0.0", "ca.weblite:java-objc-bridge:1.1", 1330045,
     "77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332"),
    ("net.java.dev.jna:jna-platform:5.10.0", "net.java.dev.jna:jna-platform:5.12.1", 1356627,
     "8ce969116cac95bd61b07a8d5e07174b352e63301473caac72c395e3c08488d2"),
    ("net.java.dev.jna:jna:5.10.0", "net.java.dev.jna:jna:5.12.1", 1866196,
     "91a814ac4f40d60dee91d842e1a8ad874c62197984403d0e3c30d39e55cf53b3"),
    ("org.lwjgl:lwjgl-glfw:3.2.1", "org.lwjgl:lwjgl-glfw:3.3.1", 128801,
     "08bbc34eb752f863e37f83ab1c7b0c22f7cb26d0f8fb0a4a4a8c6028ac45b385"),
    ("org.lwjgl:lwjgl-glfw:3.2.1:natives-macos", "org.lwjgl:lwjgl-glfw:3.3.1:natives-macos-arm64", 129077,
     "9c795578748d58f42d5d472ed80d2e96993bd4fb1ffc0058ceda2c631ef3989a"),
    ("org.lwjgl:lwjgl-jemalloc:3.2.1", "org.lwjgl:lwjgl-jemalloc:3.3.1", 36601,
     "ee49fc0a8d9456452e54cd6f777823eda666e2c63fc14d65b2fd2cc2cfed5dbe"),
    ("org.lwjgl:lwjgl-jemalloc:3.2.1:natives-macos", "org.lwjgl:lwjgl-jemalloc:3.3.1:natives-macos-arm64", 103475,
     "e74d0e13ac02f4102c20c17f0d416608ad85343495ecae30029df6568bac2d27"),
    ("org.lwjgl:lwjgl-openal:3.2.1", "org.lwjgl:lwjgl-openal:3.3.1", 88237,
     "7325ee1b91a8a10c0626c69b557a88f2df6ac1bdca0e52e2a92d324249f2cad0"),
    ("org.lwjgl:lwjgl-openal:3.2.1:natives-macos", "org.lwjgl:lwjgl-openal:3.3.1:natives-macos-arm64", 346125,
     "c22ecbcef8fee4aeeaf981032df3e2cbc30a911a90252edac1f149797d587575"),
    ("org.lwjgl:lwjgl-opengl:3.2.1", "org.lwjgl:lwjgl-opengl:3.3.1", 921563,
     "e436d2144f3a36fff772fd64233316809b795f390defd4d55660fc686e7c2834"),
    ("org.lwjgl:lwjgl-opengl:3.2.1:natives-macos", "org.lwjgl:lwjgl-opengl:3.3.1:natives-macos-arm64", 41665,
     "dbd110044eae8adbca8e3c7a730529a351559e74cea887bb3cd6ef0dc016f295"),
    ("org.lwjgl:lwjgl-stb:3.2.1", "org.lwjgl:lwjgl-stb:3.3.1", 112380,
     "64e5ccce2fc7cbcf0c834a5be8642d9e2498ce3fe31c14ff1df741878a3f8121"),
    ("org.lwjgl:lwjgl-stb:3.2.1:natives-macos", "org.lwjgl:lwjgl-stb:3.3.1:natives-macos-arm64", 178408,
     "0d7a0ff2db68f3abe4169167e2f489dff77bda282f42f86e41e944be7c436dd8"),
    ("org.lwjgl:lwjgl-tinyfd:3.2.1", "org.lwjgl:lwjgl-tinyfd:3.3.1", 6767,
     "488f51ed95f0fac48d1d87cb0e3bac08c012dcbf6ef3c1688685d708cdbccd56"),
    ("org.lwjgl:lwjgl-tinyfd:3.2.1:natives-macos", "org.lwjgl:lwjgl-tinyfd:3.3.1:natives-macos-arm64", 41380,
     "118d5589765d6686d4783719c2de8ca665a2497d8b9dc28ad34fd10ed5343faa"),
    ("org.lwjgl:lwjgl:3.2.1", "org.lwjgl:lwjgl:3.3.1", 724243,
     "cf83f90e32fb973ff5edfca4ef35f55ca51bb70a579b6a1f290744f552e8e484"),
    ("org.lwjgl:lwjgl:3.2.1:natives-macos", "org.lwjgl:lwjgl:3.3.1:natives-macos-arm64", 42693,
     "7197e89ab80a2a2183b4ee925ccb44e572f0cb757a92776adf8265269200a36a"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_intel_library_set_can_be_replaced() {
        let root = Path::new("fixture");
        let file = |coord| Input {
            path: root.join("libraries").join(maven_to_path(coord)),
            sha256: String::new(),
        };
        let mut stock: Vec<_> = BUNDLE.iter().map(|row| file(row.0)).collect();
        stock.reverse();
        assert!(translate(root, &stock).is_none());
        stock.push(file("ca.weblite:java-objc-bridge:1.0.0:natives-osx"));
        stock.insert(0, file("com.example:before:1"));
        stock.push(file("com.example:after:1"));
        let native = translate(root, &stock).unwrap();
        assert_eq!(native.len(), 19);
        for (input, &(_, coord, size, hash)) in native.iter().zip(BUNDLE) {
            assert!(size > 0 && hash.len() == 64 && hex::decode(hash).is_ok());
            assert_eq!(input.path, file(coord).path);
            assert_eq!(input.sha256, hash);
        }
        assert_eq!(native[17].path, stock[0].path);
        assert_eq!(native[18].path, stock.last().unwrap().path);
        stock.push(file("org.lwjgl:other:1"));
        assert!(translate(root, &stock).is_none());
        stock.pop();
        stock[1] = stock[2].clone();
        assert!(translate(root, &stock).is_none());
    }
}
