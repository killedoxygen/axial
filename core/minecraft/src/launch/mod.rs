use crate::paths::libraries_dir;
use crate::rules::{
    Environment, Rule, evaluate_rules, is_native_library, native_classifier_candidates,
    native_name_matches_env,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use thiserror::Error;

mod replacements;
pub use replacements::bundled as bundled_library;
pub(crate) use replacements::replace_libraries;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionJson {
    pub id: String,
    #[serde(
        rename = "inheritsFrom",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub inherits_from: String,
    #[serde(
        rename = "axialMaterialized",
        default,
        skip_serializing_if = "is_false"
    )]
    pub materialized: bool,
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
    #[serde(rename = "assetIndex", default)]
    pub asset_index: AssetIndex,
    #[serde(default)]
    pub assets: String,
    #[serde(default)]
    pub downloads: Downloads,
    #[serde(rename = "javaVersion", default)]
    pub java_version: JavaVersion,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub logging: Option<LoggingConf>,
}

pub const MACOS_GLFW_SHA1: &str = "87bbcaded8ba9821991bd096d43f55e6626f1e17";

impl VersionJson {
    pub fn java_for(&self, base: &str) -> JavaVersion {
        effective_java_version_for(base, &self.kind, &self.java_version)
    }

    /// Derives the launch from the original metadata. A substituted library
    /// must also be among the installed files when the version is opened again.
    pub fn apply_launch_defaults(&mut self, env: &Environment) -> Vec<LibraryArtifact> {
        if self.asset_index.id.is_empty() {
            self.asset_index.id.clone_from(&self.assets);
        }
        self.java_version = effective_java_version_for(&self.id, &self.kind, &self.java_version);
        let mut replaced = replace_libraries(
            &mut self.libraries,
            self.arguments.as_mut(),
            &mut self.minecraft_arguments,
            env,
        );
        if env.os_name != "osx" || env.os_arch != "arm64" {
            replaced.extend(self.repair_snapshot(&env.os_name).cloned());
        }
        replaced
    }

    /// Replaces the one library that keeps a snapshot from starting on this system.
    fn repair_snapshot(&mut self, os: &str) -> Option<&LibraryArtifact> {
        if self.kind != "snapshot" {
            return None;
        }
        let jar = |path: String, sha1: &str, size| LibraryArtifact {
            url: format!("https://libraries.minecraft.net/{path}"),
            path,
            sha1: sha1.into(),
            size,
        };
        // These clients treat Cocoa display errors and GLFW 3.4's icon warning as fatal.
        if os == "osx" {
            let (version, digest, size, dylib) = match self.id.as_str() {
                "1.13-pre3" => (
                    "3.1.2",
                    "fbe42a1ccc7a9106bbf06b420aa8e96656ccf252",
                    44031,
                    "libglfw-legacy.dylib",
                ),
                "1.13-pre4" | "1.13-pre5" => (
                    "3.1.6",
                    "5f32c8924b07538c48f7854b25ac1d6bcbdec584",
                    59991,
                    "libglfw.3.dylib",
                ),
                _ => return None,
            };
            let name = format!("org.lwjgl:lwjgl-glfw:{version}");
            let path =
                format!("org/lwjgl/lwjgl-glfw/{version}/lwjgl-glfw-{version}-natives-macos.jar");
            let key = "natives-macos";
            let lib = self.libraries.iter_mut().find(|lib| {
                lib.name == name
                    && lib.rules.is_empty()
                    && lib.natives.get(os).is_some_and(|k| k == key)
            })?;
            let native = lib.downloads.as_mut()?.classifiers.get_mut(key)?;
            if *native != jar(path, digest, size) {
                return None;
            }
            // LWJGL 3.1 otherwise reuses the old dylib in its shared extraction cache.
            self.arguments.as_mut()?.jvm.push(Argument {
                value: vec![format!(
                    "-Dorg.lwjgl.glfw.libname=${{natives_directory}}/{dylib}"
                )],
                ..Default::default()
            });
            let archive = "3.3.9/glfw-3.3.9.bin.MACOS.zip";
            *native = LibraryArtifact {
                path: format!("glfw/glfw/{archive}"),
                url: format!("https://github.com/glfw/glfw/releases/download/{archive}"),
                sha1: MACOS_GLFW_SHA1.into(),
                size: 1245085,
            };
            return Some(native);
        }
        // These narrator builds use JNA's MSVCR100-dependent Windows DLL.
        // 17w18a ships the same API with a self-contained native library.
        const SNAPSHOTS: [&str; 8] = [
            "17w13a", "17w13b", "17w14a", "17w15a", "17w16a", "17w16b", "17w17a", "17w17b",
        ];
        if os != "windows" || !SNAPSHOTS.contains(&self.id.as_str()) {
            return None;
        }
        let jna = |version: &str, digest: &str, size| {
            let path = format!("net/java/dev/jna/jna/{version}/jna-{version}.jar");
            Library {
                name: format!("net.java.dev.jna:jna:{version}"),
                downloads: Some(LibraryDownload {
                    artifact: Some(jar(path, digest, size)),
                    ..Default::default()
                }),
                ..Default::default()
            }
        };
        let old = jna("4.2.2", "5012450aee579c3118ff09461d5ce210e0cdc2a9", 1137286);
        let library = self.libraries.iter_mut().find(|lib| **lib == old)?;
        *library = jna("4.4.0", "cb208278274bf12ebdb56c61bd7407e6f774d65a", 1091208);
        library.downloads.as_ref()?.artifact.as_ref()
    }

    pub fn is_legacy_version(&self) -> bool {
        self.arguments.is_none() && !self.minecraft_arguments.is_empty()
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ArgumentsSection {
    #[serde(default)]
    pub game: Vec<Argument>,
    #[serde(default)]
    pub jvm: Vec<Argument>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Argument {
    pub rules: Vec<Rule>,
    pub value: Vec<String>,
}

impl<'de> Deserialize<'de> for Argument {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawArgument {
            Plain(String),
            Conditional {
                #[serde(default)]
                rules: Vec<Rule>,
                value: RawArgumentValue,
            },
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawArgumentValue {
            Single(String),
            Many(Vec<String>),
        }

        let raw = RawArgument::deserialize(deserializer)?;
        Ok(match raw {
            RawArgument::Plain(value) => Self {
                rules: Vec::new(),
                value: vec![value],
            },
            RawArgument::Conditional { rules, value } => Self {
                rules,
                value: match value {
                    RawArgumentValue::Single(value) => vec![value],
                    RawArgumentValue::Many(values) => values,
                },
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AssetIndex {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: i64,
    #[serde(rename = "totalSize", default)]
    pub total_size: i64,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Downloads {
    #[serde(default)]
    pub client: Option<DownloadEntry>,
    #[serde(default)]
    pub server: Option<DownloadEntry>,
    #[serde(rename = "client_mappings", default)]
    pub client_mappings: Option<DownloadEntry>,
    #[serde(rename = "server_mappings", default)]
    pub server_mappings: Option<DownloadEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DownloadEntry {
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct JavaVersion {
    #[serde(default)]
    pub component: String,
    #[serde(rename = "majorVersion", default)]
    pub major_version: i32,
}

pub const JAVA_RUNTIME_LEGACY: &str = "jre-legacy";
pub const JAVA_RUNTIME_ALPHA: &str = "java-runtime-alpha";
pub const JAVA_RUNTIME_BETA: &str = "java-runtime-beta";
pub const JAVA_RUNTIME_GAMMA: &str = "java-runtime-gamma";
pub const JAVA_RUNTIME_DELTA: &str = "java-runtime-delta";
pub const JAVA_RUNTIME_EPSILON: &str = "java-runtime-epsilon";

pub const JAVA_RUNTIMES: &[(&str, i32)] = &[
    (JAVA_RUNTIME_EPSILON, 25),
    (JAVA_RUNTIME_DELTA, 21),
    (JAVA_RUNTIME_GAMMA, 17),
    ("java-runtime-gamma-snapshot", 17),
    (JAVA_RUNTIME_BETA, 17),
    (JAVA_RUNTIME_ALPHA, 16),
    (JAVA_RUNTIME_LEGACY, 8),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Library {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub downloads: Option<LibraryDownload>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default, serialize_with = "serialize_sorted_map")]
    pub natives: HashMap<String, String>,
    #[serde(default)]
    pub extract: Option<ExtractRule>,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checksums: Vec<String>,
    #[serde(default)]
    pub size: i64,
}

impl Library {
    pub(crate) fn native_classifier(
        &self,
        env: &Environment,
    ) -> Option<(String, Option<&LibraryArtifact>)> {
        let base = self.natives.get(&env.os_name)?;
        let keys = native_classifier_candidates(base, &env.os_arch);
        if let Some(downloads) = &self.downloads {
            for key in &keys {
                if let Some(jar) = downloads.classifiers.get(key) {
                    return Some((format!("{}:{key}", self.name), Some(jar)));
                }
            }
        }
        Some((format!("{}:{}", self.name, keys.first()?), None))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LibraryDownload {
    #[serde(default)]
    pub artifact: Option<LibraryArtifact>,
    #[serde(default, serialize_with = "serialize_sorted_map")]
    pub classifiers: HashMap<String, LibraryArtifact>,
}

fn serialize_sorted_map<S, T>(values: &HashMap<String, T>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
    T: Serialize,
{
    values
        .iter()
        .collect::<BTreeMap<_, _>>()
        .serialize(serializer)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LibraryArtifact {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExtractRule {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoggingConf {
    #[serde(default)]
    pub client: Option<LoggingEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoggingEntry {
    #[serde(default)]
    pub argument: String,
    pub file: LoggingFile,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LoggingFile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLibrary {
    pub abs_path: PathBuf,
    pub is_native: bool,
    pub name: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct LaunchVars {
    pub auth_player_name: String,
    pub version_name: String,
    pub game_directory: String,
    pub assets_root: String,
    pub asset_index_name: String,
    pub auth_uuid: String,
    pub auth_access_token: String,
    pub client_id: String,
    pub auth_xuid: String,
    pub user_type: String,
    pub version_type: String,
    pub launcher_name: String,
    pub launcher_version: String,
    pub natives_directory: String,
    pub classpath: String,
    pub library_directory: String,
    pub resolution_width: String,
    pub resolution_height: String,
    pub game_assets: String,
}

impl std::fmt::Debug for LaunchVars {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchVars")
            .field("version_name", &self.version_name)
            .field("auth_access_token", &"[redacted]")
            .finish_non_exhaustive()
    }
}

pub fn resolve_libraries(
    version: &VersionJson,
    mc_dir: &Path,
    env: &Environment,
) -> Vec<ResolvedLibrary> {
    let lib_dir = libraries_dir(mc_dir);
    let mut resolved = Vec::new();
    let mut seen_libraries = HashSet::new();
    let mut seen_native_libraries = HashSet::new();

    for lib in &version.libraries {
        if !evaluate_rules(&lib.rules, env) {
            continue;
        }

        let is_native = is_native_library(&lib.name);
        if is_native && !native_name_matches_env(&lib.name, env) {
            continue;
        }

        if let Some((name, jar)) = lib.native_classifier(env) {
            let path = jar.map_or_else(|| maven_to_path(&name), |jar| PathBuf::from(&jar.path));
            if (jar.is_some() || !path.as_os_str().is_empty())
                && seen_native_libraries.insert(name.clone())
            {
                resolved.push(ResolvedLibrary {
                    abs_path: lib_dir.join(path),
                    is_native: true,
                    name,
                });
            }
        }

        let jar = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref());
        if !lib.natives.is_empty() && lib.downloads.is_some() && jar.is_none() {
            continue;
        }
        if !seen_libraries.insert(library_merge_key(&lib.name)) {
            continue;
        }
        let path = jar.map_or_else(|| maven_to_path(&lib.name), |jar| PathBuf::from(&jar.path));
        if jar.is_some() || !path.as_os_str().is_empty() {
            resolved.push(ResolvedLibrary {
                abs_path: lib_dir.join(path),
                is_native,
                name: lib.name.clone(),
            });
        }
    }

    resolved
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("The filesystem path cannot be represented by Java launch arguments.")]
pub enum LaunchPathError {
    Unsupported,
}

/// Between the entries of a class or module path.
pub const PATH_SEPARATOR: &str = if cfg!(windows) { ";" } else { ":" };

pub fn java_path_argument(path: &Path) -> Result<String, LaunchPathError> {
    #[cfg(windows)]
    let path = windows_java_path(path)?;
    path.to_str()
        .filter(|value| !value.chars().any(char::is_control))
        .map(str::to_owned)
        .ok_or(LaunchPathError::Unsupported)
}

#[cfg(windows)]
fn windows_java_path(path: &Path) -> Result<PathBuf, LaunchPathError> {
    use std::path::{Component, Prefix};

    fn validate_name(name: &std::ffi::OsStr) -> Result<(), LaunchPathError> {
        let name = name.to_str().ok_or(LaunchPathError::Unsupported)?;
        if crate::portable_path::windows_file_name_is_safe(name) {
            Ok(())
        } else {
            Err(LaunchPathError::Unsupported)
        }
    }

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(LaunchPathError::Unsupported);
    };
    let mut encoded = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            PathBuf::from(format!("{}:\\", char::from(drive)))
        }
        Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
            validate_name(host)?;
            validate_name(share)?;
            let mut encoded = PathBuf::from(r"\\");
            encoded.push(host);
            encoded.push(share);
            encoded
        }
        _ => return Err(LaunchPathError::Unsupported),
    };
    if components.next() != Some(Component::RootDir) {
        return Err(LaunchPathError::Unsupported);
    }
    for component in components {
        let Component::Normal(name) = component else {
            return Err(LaunchPathError::Unsupported);
        };
        validate_name(name)?;
        encoded.push(name);
    }
    Ok(encoded)
}

pub fn build_classpath(
    libraries: &[ResolvedLibrary],
    client_jar_path: Option<&Path>,
) -> Result<String, LaunchPathError> {
    let mut seen = HashSet::<&Path>::new();
    let mut parts = Vec::new();
    for path in libraries
        .iter()
        .map(|library| library.abs_path.as_path())
        .chain(client_jar_path)
    {
        if !seen.insert(path) {
            continue;
        }
        let encoded = java_path_argument(path)?;
        if encoded.is_empty() || encoded.contains(PATH_SEPARATOR) {
            return Err(LaunchPathError::Unsupported);
        }
        parts.push(encoded);
    }
    Ok(parts.join(PATH_SEPARATOR))
}

pub fn resolve_arguments(
    version: &VersionJson,
    env: &Environment,
    vars: &LaunchVars,
) -> (Vec<String>, Vec<String>) {
    ArgumentTemplates::prepare(version, env).resolve(vars)
}

/// The rules only depend on the metadata and this computer. The player, Java
/// and folders are filled in when a command is built.
pub struct ArgumentTemplates {
    jvm: Vec<String>,
    game: Vec<String>,
    logging: Option<LoggingEntry>,
}

impl ArgumentTemplates {
    pub fn prepare(version: &VersionJson, env: &Environment) -> Self {
        let eligible = |args: &[Argument]| {
            args.iter()
                .filter(|arg| evaluate_rules(&arg.rules, env))
                .flat_map(|arg| arg.value.iter().cloned())
                .collect::<Vec<_>>()
        };
        let legacy = || {
            version
                .minecraft_arguments
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let uses = |name: &str| {
            version
                .libraries
                .iter()
                .any(|lib| lib.name == name && evaluate_rules(&lib.rules, env))
        };
        let (mut jvm_args, game_args) = if version.is_legacy_version() {
            let mut jvm = vec![
                "-Dminecraft.applet.TargetDirectory=${game_directory}".into(),
                "-Djava.library.path=${natives_directory}".into(),
                "-Dminecraft.launcher.brand=${launcher_name}".into(),
                "-Dminecraft.launcher.version=${launcher_version}".into(),
                "-cp".into(),
                "${classpath}".into(),
            ];
            // Windows GDI exposes only OpenGL 1.1. Other clients can hang or draw blank menus.
            const GDI_CLIENTS: &str = "
            1.4.7 1.4.6 1.4.5 1.4.4 1.4.3 1.4.2 1.4.1 1.4 1.3.2 1.3.1 1.3
            1.2.5 1.2.4 1.2.3 1.2.2 1.2.1 1.1 1.0 b1.8.1 b1.8 b1.7.3 b1.7.2 b1.7
            b1.6.6 b1.6.5 b1.6.4 b1.6.3 b1.6.2 b1.6.1 b1.6 b1.5_01 b1.5 b1.4_01 b1.4
            inf-20100618 c0.30_01c c0.0.13a c0.0.13a_03 c0.0.11a
            rd-161348 rd-160052 rd-20090515 rd-132328 rd-132211";
            if env.os_name == "windows"
                && GDI_CLIENTS
                    .split_ascii_whitespace()
                    .any(|id| id == version.id)
                && uses("org.lwjgl.lwjgl:lwjgl:2.9.0")
            {
                jvm.push("-Dorg.lwjgl.opengl.Display.allowSoftwareOpenGL=true".into());
            }
            // Up to 1.2.5 the game looks for gamepads that it never reads. On macOS jinput opens
            // the keyboard for that, and the system asks whether Java may receive all keystrokes.
            if env.os_name == "osx" && version.release_time.as_str() < "2012-07" {
                jvm.push("-Djinput.useDefaultPlugin=false".into());
            }
            (jvm, legacy())
        } else if let Some(arguments) = &version.arguments {
            let mut game = legacy();
            game.extend(eligible(&arguments.game));
            (eligible(&arguments.jvm), game)
        } else {
            (Vec::new(), Vec::new())
        };

        // The Linux 3.1.6 allocator can crash in STB texture decoding. Later JVM options still win.
        if env.os_name == "linux" && uses("org.lwjgl:lwjgl-jemalloc:3.1.6") {
            jvm_args.insert(0, "-Dorg.lwjgl.system.allocator=system".into());
        }
        Self {
            jvm: jvm_args,
            game: game_args,
            logging: version
                .logging
                .as_ref()
                .and_then(|logging| logging.client.as_ref())
                .cloned(),
        }
    }

    pub fn resolve(&self, vars: &LaunchVars) -> (Vec<String>, Vec<String>) {
        let values = vars.build_var_map();
        let bind = |args: &[String]| {
            args.iter()
                .map(|arg| substitute_vars(arg, &values))
                .collect::<Vec<_>>()
        };
        let mut jvm = bind(&self.jvm);
        let mut game = bind(&self.game);
        if let Some(logging) = &self.logging {
            let argument = resolve_logging_arg(logging, &vars.assets_root);
            if !argument.is_empty() {
                jvm.push(argument);
                // Lets Java's monitoring tools change the log. Setting that up delays every start.
                jvm.push("-Dlog4j2.disable.jmx=true".into());
            }
        }
        game.retain(|arg| arg != "--demo");
        (jvm, game)
    }
}

pub fn offline_uuid(username: &str) -> String {
    let data = format!("OfflinePlayer:{username}");
    let digest = md5::compute(data.as_bytes());
    let mut hash = digest.0;
    hash[6] = (hash[6] & 0x0f) | 0x30;
    hash[8] = (hash[8] & 0x3f) | 0x80;

    hex::encode(hash)
}

impl LaunchVars {
    pub fn build_var_map(&self) -> HashMap<&str, String> {
        let mut vars = HashMap::new();
        vars.insert("auth_player_name", self.auth_player_name.clone());
        vars.insert("version_name", self.version_name.clone());
        vars.insert("game_directory", self.game_directory.clone());
        vars.insert("assets_root", self.assets_root.clone());
        vars.insert("assets_index_name", self.asset_index_name.clone());
        vars.insert("auth_uuid", self.auth_uuid.clone());
        vars.insert("auth_access_token", self.auth_access_token.clone());
        vars.insert(
            "auth_session",
            format!("token:{}:{}", self.auth_access_token, self.auth_uuid),
        );
        vars.insert("clientid", self.client_id.clone());
        vars.insert("auth_xuid", self.auth_xuid.clone());
        vars.insert("user_type", self.user_type.clone());
        vars.insert("version_type", self.version_type.clone());
        vars.insert("launcher_name", self.launcher_name.clone());
        vars.insert("launcher_version", self.launcher_version.clone());
        vars.insert("natives_directory", self.natives_directory.clone());
        vars.insert("classpath", self.classpath.clone());
        vars.insert("library_directory", self.library_directory.clone());
        vars.insert("classpath_separator", PATH_SEPARATOR.into());
        vars.insert("resolution_width", self.resolution_width.clone());
        vars.insert("resolution_height", self.resolution_height.clone());
        vars.insert("game_assets", self.game_assets_dir());
        vars.insert("user_properties", "{}".to_string());
        vars
    }

    fn game_assets_dir(&self) -> String {
        if self.game_assets.is_empty() {
            self.assets_root.clone()
        } else {
            self.game_assets.clone()
        }
    }
}

pub fn merge_libraries_prefer_first(preferred: &[Library], fallback: &[Library]) -> Vec<Library> {
    let mut seen = HashSet::new();
    let mut unconditional_seen = HashSet::new();
    let mut merged = Vec::with_capacity(preferred.len() + fallback.len());

    for library in preferred.iter().chain(fallback.iter()) {
        if merged.iter().any(|existing| existing == library) {
            continue;
        }
        if let Some(first) = merged
            .iter()
            .position(|existing| repeats(existing, library))
        {
            let mut others = merged.split_off(first);
            others.retain(|existing| !repeats(existing, library));
            merged.push(library.clone());
            merged.append(&mut others);
            continue;
        }
        let key = library_merge_key(&library.name);
        let duplicate = !seen.insert(key.clone());
        if duplicate
            && library.rules.is_empty()
            && !library_has_native_classifier_variants(library)
            && unconditional_seen.contains(&key)
        {
            continue;
        }
        if library.rules.is_empty() {
            unconditional_seen.insert(key);
        }
        merged.push(library.clone());
    }

    merged
}

/// Old loader profiles repeat libraries of the game by name alone, some of them
/// twice, with and without the rules of the game. The game's own declaration
/// says where the same artifact is and what it holds.
fn repeats(library: &Library, declared: &Library) -> bool {
    library.name == declared.name
        && (library.rules.is_empty() || library.rules == declared.rules)
        && *library
            == Library {
                name: declared.name.clone(),
                rules: library.rules.clone(),
                natives: declared.natives.clone(),
                extract: declared.extract.clone(),
                ..Library::default()
            }
}

fn library_has_native_classifier_variants(library: &Library) -> bool {
    !library.natives.is_empty()
        || library
            .downloads
            .as_ref()
            .is_some_and(|downloads| !downloads.classifiers.is_empty())
}

pub(crate) fn library_merge_key(name: &str) -> String {
    let parts = name.split(':').collect::<Vec<_>>();
    if parts.len() < 2 {
        return name.to_string();
    }

    let mut key = format!("{}:{}", parts[0], parts[1]);
    if let Some(classifier) = parts.get(3) {
        key.push(':');
        key.push_str(classifier);
    }
    key
}

pub fn effective_java_version_for(
    version_id: &str,
    raw_kind: &str,
    declared: &JavaVersion,
) -> JavaVersion {
    let inferred = || inferred_java_version_for(version_id, raw_kind);
    let declared_component = declared.component.trim();
    let component_major = java_major_for_component(declared_component);

    let major_version = if declared.major_version > 0 {
        declared.major_version
    } else {
        component_major.unwrap_or_else(|| inferred().major_version)
    };
    let component = if declared_component.is_empty() {
        java_component_for_major(major_version)
            .map(str::to_owned)
            .unwrap_or_else(|| inferred().component)
    } else {
        declared_component.to_string()
    };
    // Mojang has neither runtime for Apple silicon. Its Java 17 runs the same clients.
    if cfg!(all(target_os = "macos", target_arch = "aarch64"))
        && matches!(component.as_str(), JAVA_RUNTIME_ALPHA | JAVA_RUNTIME_BETA)
    {
        return java_version(JAVA_RUNTIME_GAMMA, 17);
    }

    JavaVersion {
        component,
        major_version,
    }
}

/// The runtime that a release of this version usually declares. Only its verified manifest decides.
pub fn expected_java(version_id: &str) -> JavaVersion {
    effective_java_version_for(version_id, "", &JavaVersion::default())
}

pub fn java_component_for_major(major_version: i32) -> Option<&'static str> {
    JAVA_RUNTIMES.iter().find_map(|&(id, major)| {
        (major == major_version || (major >= 21 && major_version >= major)).then_some(id)
    })
}

pub fn java_major_for_component(component: &str) -> Option<i32> {
    let component = component.trim();
    JAVA_RUNTIMES
        .iter()
        .find_map(|&(id, major)| (component == id).then_some(major))
}

fn inferred_java_version_for(version_id: &str, raw_kind: &str) -> JavaVersion {
    if matches!(raw_kind, "old_alpha" | "old_beta") {
        return java_version(JAVA_RUNTIME_LEGACY, 8);
    }

    let Some(release) = parse_release_prefix(version_id) else {
        // Some 2013 manifests omit javaVersion. Weekly builds used Java 8 through 21w18a.
        return match crate::version_meta::weekly_snapshot(version_id) {
            Some((13..=20, _) | (21, 1..=18)) => java_version(JAVA_RUNTIME_LEGACY, 8),
            None if ["a1.", "b1.", "c0.", "inf-", "rd-"]
                .iter()
                .any(|old| version_id.starts_with(old)) =>
            {
                java_version(JAVA_RUNTIME_LEGACY, 8)
            }
            _ => java_version(JAVA_RUNTIME_DELTA, 21),
        };
    };
    match release.as_slice() {
        [1, minor, ..] if *minor < 17 => java_version(JAVA_RUNTIME_LEGACY, 8),
        [1, 17, ..] => java_version(JAVA_RUNTIME_ALPHA, 16),
        [1, 18..=19, ..] => java_version(JAVA_RUNTIME_GAMMA, 17),
        [1, 20] => java_version(JAVA_RUNTIME_GAMMA, 17),
        [1, 20, patch, ..] if *patch < 5 => java_version(JAVA_RUNTIME_GAMMA, 17),
        [26, ..] => java_version(JAVA_RUNTIME_EPSILON, 25),
        _ => java_version(JAVA_RUNTIME_DELTA, 21),
    }
}

fn java_version(component: &str, major_version: i32) -> JavaVersion {
    JavaVersion {
        component: component.to_string(),
        major_version,
    }
}

fn parse_release_prefix(version_id: &str) -> Option<Vec<u32>> {
    let prefix = version_id
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?;
    crate::version_meta::parse_release_components(prefix.strip_suffix('.').unwrap_or(prefix))
        .filter(|parts| parts.len() >= 2)
}

fn resolve_logging_arg(entry: &LoggingEntry, assets_root: &str) -> String {
    if entry.argument.is_empty() || entry.file.id.is_empty() {
        return String::new();
    }

    entry.argument.replace(
        "${path}",
        &Path::new(assets_root)
            .join("log_configs")
            .join(&entry.file.id)
            .to_string_lossy(),
    )
}

fn substitute_vars(input: &str, var_map: &HashMap<&str, String>) -> String {
    // Only expands names in the original template: a path or player name that
    // contains one stays as it is.
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((prefix, token)) = rest.split_once("${") {
        let Some((name, tail)) = token.split_once('}') else {
            break;
        };
        output.push_str(prefix);
        if let Some(value) = var_map.get(name) {
            output.push_str(value);
        } else {
            output.push_str(&rest[prefix.len()..rest.len() - tail.len()]);
        }
        rest = tail;
    }
    output.push_str(rest);
    output
}

pub fn maven_to_path(coordinate: &str) -> PathBuf {
    let mut coordinate = coordinate.to_string();
    let mut extension = "jar".to_string();
    if let Some(index) = coordinate.rfind('@') {
        let raw_extension = coordinate[(index + 1)..].trim().trim_start_matches('.');
        if !raw_extension.is_empty() {
            extension = raw_extension.to_string();
        }
        coordinate.truncate(index);
    }

    let parts = coordinate.split(':').collect::<Vec<_>>();
    if parts.len() < 3 {
        return PathBuf::new();
    }

    let group = parts[0].replace('.', std::path::MAIN_SEPARATOR_STR);
    let artifact = parts[1];
    let version = parts[2];

    let mut filename = format!("{artifact}-{version}");
    if let Some(classifier) = parts.get(3) {
        filename.push('-');
        filename.push_str(classifier);
    }
    filename.push('.');
    filename.push_str(&extension);

    PathBuf::from(group)
        .join(artifact)
        .join(version)
        .join(filename)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{Environment, OsRule, Rule, default_environment};

    #[test]
    fn argument_values_cannot_expand_other_tokens() {
        let vars = HashMap::from([("a", "${b}".to_owned()), ("b", "two".to_owned())]);
        assert_eq!(
            substitute_vars("x${a}${b}${other}${", &vars),
            "x${b}two${other}${"
        );
    }

    #[test]
    fn classpath_preserves_entry_order_and_uses_exact_path_identity() {
        let root = PathBuf::from(if cfg!(windows) {
            r"C:\library"
        } else {
            "/library"
        });
        let first = root.join("café").join("first.jar");
        let second = root.join("second.jar");
        let libraries = [
            ResolvedLibrary {
                abs_path: first.clone(),
                is_native: false,
                name: "first".into(),
            },
            ResolvedLibrary {
                abs_path: second.clone(),
                is_native: false,
                name: "second".into(),
            },
            ResolvedLibrary {
                abs_path: first.clone(),
                is_native: false,
                name: "first".into(),
            },
        ];
        assert_eq!(
            build_classpath(&libraries, Some(&second)).unwrap(),
            [
                java_path_argument(&first).unwrap(),
                java_path_argument(&second).unwrap()
            ]
            .join(PATH_SEPARATOR),
        );
    }

    #[test]
    fn classpath_refuses_paths_that_encode_additional_entries() {
        let path = PathBuf::from(if cfg!(windows) {
            r"C:\library;unverified\client.jar"
        } else {
            "/library:unverified/client.jar"
        });
        assert_eq!(
            build_classpath(&[], Some(&path)),
            Err(LaunchPathError::Unsupported)
        );
    }

    #[cfg(unix)]
    #[test]
    fn classpath_refuses_non_unicode_instead_of_replacing_file_identity() {
        use std::os::unix::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_vec(b"/library/\xff.jar".to_vec()));
        assert_eq!(
            build_classpath(&[], Some(&path)),
            Err(LaunchPathError::Unsupported)
        );
    }

    #[cfg(windows)]
    #[test]
    fn java_paths_convert_only_supported_typed_windows_prefixes() {
        for (original, encoded) in [
            (
                r"\\?\C:\library café\client.jar",
                r"C:\library café\client.jar",
            ),
            (r"C:\library café\client.jar", r"C:\library café\client.jar"),
            (
                r"\\?\UNC\server\share\café\client.jar",
                r"\\server\share\café\client.jar",
            ),
            (
                r"\\server\share\café\client.jar",
                r"\\server\share\café\client.jar",
            ),
        ] {
            assert_eq!(
                java_path_argument(Path::new(original)).as_deref(),
                Ok(encoded)
            );
        }
        let decomposed = format!("{}\\client.jar", "C:\\cafe\u{0301}");
        assert_eq!(
            java_path_argument(Path::new(&decomposed)).unwrap(),
            decomposed
        );
        let long_name = format!(r"\\?\C:\{}\client.jar", "é".repeat(200));
        assert!(
            java_path_argument(Path::new(&long_name)).is_ok(),
            "external ancestors do not inherit managed UTF-8 byte bounds"
        );
    }

    #[cfg(windows)]
    #[test]
    fn java_paths_refuse_windows_names_that_change_without_verbatim_semantics() {
        for original in [
            r"\\?\C:\library.\client.jar",
            r"\\?\C:\library \client.jar",
            r"\\?\C:\NUL\client.jar",
            r"\\?\C:\COM1.log\client.jar",
            r"\\?\C:\LPT²\client.jar",
            r"\\?\C:\library\..\client.jar",
            r"\\?\C:\library\client.jar:stream",
            r"\\.\C:\library\client.jar",
            r"\\?\Volume{identity}\library\client.jar",
            r"C:library\client.jar",
        ] {
            assert_eq!(
                java_path_argument(Path::new(original)),
                Err(LaunchPathError::Unsupported)
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn java_paths_refuse_unpaired_utf16_instead_of_replacing_file_identity() {
        use std::os::windows::ffi::OsStringExt;
        let mut name = "C:\\library\\".encode_utf16().collect::<Vec<_>>();
        name.push(0xd800);
        name.extend(".jar".encode_utf16());
        let path = PathBuf::from(std::ffi::OsString::from_wide(&name));
        assert_eq!(
            build_classpath(&[], Some(&path)),
            Err(LaunchPathError::Unsupported)
        );
    }

    fn library(name: &str) -> Library {
        Library {
            name: name.into(),
            ..Library::default()
        }
    }

    #[test]
    fn narrator_fix_requires_the_exact_windows_snapshot_artifact() {
        let path = "net/java/dev/jna/jna/4.2.2/jna-4.2.2.jar";
        let mut v: VersionJson = serde_json::from_value(serde_json::json!({
            "id": "17w17b", "type": "snapshot", "libraries": [{
                "name": "net.java.dev.jna:jna:4.2.2", "downloads": {"artifact": {
                    "path":path, "url":format!("https://libraries.minecraft.net/{path}"),
                    "sha1":"5012450aee579c3118ff09461d5ce210e0cdc2a9", "size":1137286
                }}
            }]
        }))
        .unwrap();
        assert!(v.repair_snapshot("linux").is_none());
        let mut other = v.clone();
        other.id = "17w18a".into();
        assert!(other.repair_snapshot("windows").is_none());
        other.id.clone_from(&v.id);
        let downloads = other.libraries[0].downloads.as_mut().unwrap();
        downloads.artifact.as_mut().unwrap().size += 1;
        assert!(other.repair_snapshot("windows").is_none());
        let jar = v.repair_snapshot("windows").unwrap();
        assert_eq!(jar.sha1, "cb208278274bf12ebdb56c61bd7407e6f774d65a");
        assert_eq!(v.libraries[0].name, "net.java.dev.jna:jna:4.4.0");
        assert!(v.repair_snapshot("windows").is_none());
    }

    #[test]
    fn cocoa_fix_only_replaces_the_affected_macos_classifier() {
        for id in ["1.13-pre3", "1.13-pre4", "1.13-pre5"] {
            let (version, sha1, size, file) = if id == "1.13-pre3" {
                (
                    "3.1.2",
                    "fbe42a1ccc7a9106bbf06b420aa8e96656ccf252",
                    44031,
                    "libglfw-legacy.dylib",
                )
            } else {
                (
                    "3.1.6",
                    "5f32c8924b07538c48f7854b25ac1d6bcbdec584",
                    59991,
                    "libglfw.3.dylib",
                )
            };
            let path =
                format!("org/lwjgl/lwjgl-glfw/{version}/lwjgl-glfw-{version}-natives-macos.jar");
            let mut v: VersionJson = serde_json::from_value(serde_json::json!({
                "id": id, "type":"snapshot", "arguments":{}, "libraries": [{
                    "name":format!("org.lwjgl:lwjgl-glfw:{version}"),
                    "natives":{"osx":"natives-macos"}, "downloads":{
                        "artifact":{"path":"bindings.jar"}, "classifiers":{"natives-macos":{
                            "path":path, "url":format!("https://libraries.minecraft.net/{path}"),
                            "sha1":sha1,"size":size
                        }}
                    }
                }]
            }))
            .unwrap();
            assert!(v.repair_snapshot("windows").is_none());
            let mut other = v.clone();
            for neighbor in ["1.13-pre2", "1.13-pre6"] {
                other.id = neighbor.into();
                assert!(other.repair_snapshot("osx").is_none());
            }
            other.id.clone_from(&v.id);
            let jars = &mut other.libraries[0].downloads.as_mut().unwrap().classifiers;
            jars.get_mut("natives-macos").unwrap().sha1.clear();
            assert!(other.repair_snapshot("osx").is_none());
            let jar = v.repair_snapshot("osx").unwrap();
            assert_eq!(jar.sha1, "87bbcaded8ba9821991bd096d43f55e6626f1e17");
            let env = Environment {
                os_name: "osx".into(),
                ..default_environment()
            };
            let mut vars = default_launch_vars();
            vars.natives_directory = "/verified natives".into();
            let (jvm, _) = resolve_arguments(&v, &env, &vars);
            assert_eq!(
                jvm,
                [format!("-Dorg.lwjgl.glfw.libname=/verified natives/{file}")]
            );
            let libs = resolve_libraries(&v, Path::new("root"), &env);
            let native = "glfw-3.3.9.bin.MACOS.zip";
            assert!(libs[0].is_native && libs[0].abs_path.ends_with(native));
            assert!(!libs[1].is_native && libs[1].abs_path.ends_with("bindings.jar"));
            assert!(v.repair_snapshot("osx").is_none());
        }
    }

    #[test]
    fn lwjgl_fallbacks_follow_enabled_library_and_platform() {
        let mut env = default_environment();
        let mut version = default_version();
        let vars = default_launch_vars();
        version.minecraft_arguments = "--username ${auth_player_name} --demo".into();
        let software = "-Dorg.lwjgl.opengl.Display.allowSoftwareOpenGL=true";
        let system = "-Dorg.lwjgl.system.allocator=system";
        let lwjgl = "org.lwjgl.lwjgl:lwjgl:2.9.0";
        let allocator = "org.lwjgl:lwjgl-jemalloc:3.1.6";
        for (os, name, other, flag) in [
            ("linux", allocator, "org.lwjgl:lwjgl-jemalloc:3.2.1", system),
            ("windows", lwjgl, "org.lwjgl.lwjgl:lwjgl:2.9.1", software),
        ] {
            version.id = "1.0".into();
            version.arguments = (os == "linux").then(ArgumentsSection::default);
            let mut excluded = library(name);
            excluded.rules = vec![allow_os_rule("osx")];
            for (target, lib, expected) in [
                ("linux", library(name), os == "linux"),
                ("windows", library(name), os == "windows"),
                ("osx", library(name), false),
                (os, excluded, false),
                (os, library(other), false),
            ] {
                env.os_name = target.into();
                version.libraries = vec![lib];
                let (jvm, game) = resolve_arguments(&version, &env, &vars);
                assert_eq!(game, ["--username", "Player"]);
                assert_eq!(jvm.iter().any(|arg| arg == flag), expected);
            }
        }
        env.os_name = "windows".into();
        version.arguments = None;
        version.libraries = vec![library(lwjgl)];
        for id in ["1.0-custom", "1.5", "13w17a", "1.7.2", "a1.2.6", "b1.3_01"] {
            version.id = id.into();
            let (jvm, _) = resolve_arguments(&version, &env, &vars);
            assert!(!jvm.iter().any(|arg| arg == software));
        }
    }

    #[test]
    fn only_old_mac_clients_leave_gamepads_alone() {
        let mut env = default_environment();
        let mut version = default_version();
        version.minecraft_arguments = "${auth_player_name}".into();
        for (os, released, expected) in [
            ("osx", "2012-03-29T22:00:00+00:00", true),
            ("osx", "2012-07-25T22:00:00+00:00", false),
            ("windows", "2012-03-29T22:00:00+00:00", false),
        ] {
            env.os_name = os.into();
            version.release_time = released.into();
            let (jvm, _) = resolve_arguments(&version, &env, &default_launch_vars());
            let flag = "-Djinput.useDefaultPlugin=false";
            assert_eq!(jvm.iter().any(|arg| arg == flag), expected);
        }
    }

    #[test]
    fn resolve_arguments_fills_legacy_auth_session() {
        let version = VersionJson {
            id: "1.5.2".to_string(),
            minecraft_arguments: "${auth_player_name} ${auth_session}".to_string(),
            ..default_version()
        };
        let mut vars = default_launch_vars();
        vars.auth_access_token = "access-token".to_string();
        vars.auth_uuid = "offline-uuid".to_string();

        let (_jvm_args, game_args) = resolve_arguments(&version, &default_environment(), &vars);

        assert_eq!(game_args, ["Player", "token:access-token:offline-uuid"]);
    }

    #[test]
    fn vanilla_1_20_1_arguments_do_not_advertise_unsupported_quick_play() {
        let version: VersionJson = serde_json::from_str(include_str!(
            "../../../../acceptance/fixtures/providers/mojang-1.20.1.json"
        ))
        .unwrap();
        let mut vars = default_launch_vars();
        vars.version_name = version.id.clone();
        vars.resolution_width = "1280".into();
        vars.resolution_height = "720".into();
        let mut environment = default_environment();
        let resolve = |env: &Environment| {
            let (jvm, game) = resolve_arguments(&version, env, &vars);
            assert!(jvm.windows(2).any(|p| p == ["-cp", "client.jar"]));
            assert!(jvm.iter().chain(&game).all(|arg| !arg.contains("${")));
            assert!(game.iter().all(|arg| !arg.starts_with("--quickPlay")));
            game
        };
        let mut expected = resolve(&environment);
        assert_eq!(expected.len(), 22);
        let prefix = [
            "--username",
            "Player",
            "--version",
            "1.20.1",
            "--gameDir",
            ".",
        ];
        assert_eq!(expected[..prefix.len()], prefix);
        environment
            .features
            .insert("has_custom_resolution".into(), true);
        expected.extend(["--width", "1280", "--height", "720"].map(String::from));
        assert_eq!(resolve(&environment), expected);
    }

    #[test]
    fn launch_vars_debug_redacts_auth_access_token() {
        let raw_token = "secret-auth-access-token";
        let mut vars = default_launch_vars();
        vars.auth_access_token = raw_token.to_string();
        vars.game_directory = "/private/instance".into();
        vars.auth_xuid = "private-xuid".into();

        let debug = format!("{vars:?}");
        for value in [
            raw_token,
            &vars.game_directory,
            &vars.auth_xuid,
            &vars.auth_uuid,
        ] {
            assert!(!debug.contains(value));
        }
        assert!(debug.contains("auth_access_token: \"[redacted]\""));
        assert_eq!(
            vars.build_var_map()
                .get("auth_access_token")
                .map(String::as_str),
            Some(raw_token)
        );
    }

    #[test]
    fn managed_runtime_coordinates_cover_snapshot_and_java_25_manifests() {
        for (id, major) in [
            ("java-runtime-gamma-snapshot", 17),
            ("java-runtime-epsilon", 25),
        ] {
            assert!(crate::is_known_runtime_component(id));
            assert_eq!(java_major_for_component(id), Some(major));
        }
        assert_eq!(java_component_for_major(17), Some(JAVA_RUNTIME_GAMMA));
        assert_eq!(java_component_for_major(25), Some(JAVA_RUNTIME_EPSILON));
        let native = cfg!(all(target_os = "macos", target_arch = "aarch64"));
        for (component, major) in [(JAVA_RUNTIME_ALPHA, 16), (JAVA_RUNTIME_BETA, 17)] {
            let declared = java_version(component, major);
            let expected = if native {
                java_version(JAVA_RUNTIME_GAMMA, 17)
            } else {
                declared.clone()
            };
            assert_eq!(
                effective_java_version_for("1.17.1", "release", &declared),
                expected
            );
        }
        let inferred = effective_java_version_for("1.17", "release", &JavaVersion::default());
        assert_eq!(inferred.major_version, if native { 17 } else { 16 });
    }

    #[test]
    fn missing_java_version_infers_java8_for_legacy_versions() {
        for (version_id, kind) in [
            ("1.8.9", "release"),
            ("1.12.2", "release"),
            ("13w24a", "snapshot"),
            ("13w38c", "snapshot"),
            ("21w18a", "snapshot"),
            ("b1.7.3", ""),
            ("a1.2.6", ""),
            ("c0.30_01c", ""),
            ("rd-132211", ""),
        ] {
            let java = effective_java_version_for(version_id, kind, &JavaVersion::default());
            assert_eq!(java.component, JAVA_RUNTIME_LEGACY);
            assert_eq!(java.major_version, 8);
        }
    }

    fn default_version() -> VersionJson {
        serde_json::from_value(serde_json::json!({
            "id": "test",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "assetIndex": { "id": "1.20.1" }
        }))
        .unwrap()
    }

    fn default_launch_vars() -> LaunchVars {
        LaunchVars {
            auth_player_name: "Player".to_string(),
            version_name: "test".to_string(),
            game_directory: ".".to_string(),
            assets_root: ".".to_string(),
            asset_index_name: "1.20.1".to_string(),
            auth_uuid: offline_uuid("Player"),
            auth_access_token: "0".to_string(),
            client_id: String::new(),
            auth_xuid: String::new(),
            user_type: "msa".to_string(),
            version_type: "release".to_string(),
            launcher_name: "axial".to_string(),
            launcher_version: "1.0.0".to_string(),
            natives_directory: String::new(),
            classpath: "client.jar".to_string(),
            library_directory: "libraries".to_string(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            game_assets: String::new(),
        }
    }

    #[test]
    fn logging_arg_uses_assets_root_once() {
        let entry = LoggingEntry {
            argument: "-Dlog4j.configurationFile=${path}".to_string(),
            file: LoggingFile {
                id: "client-1.12.xml".to_string(),
                ..LoggingFile::default()
            },
            ..LoggingEntry::default()
        };

        let resolved = resolve_logging_arg(&entry, "C:/axial/library/assets");
        assert_eq!(
            resolved,
            format!(
                "-Dlog4j.configurationFile={}",
                Path::new("C:/axial/library/assets")
                    .join("log_configs")
                    .join("client-1.12.xml")
                    .display()
            )
        );
    }

    #[test]
    fn native_classifier_prefers_windows_x64_fallback() {
        let candidates = native_classifier_candidates("natives-windows-${arch}", "x86_64");
        assert_eq!(candidates[0], "natives-windows-64");
        assert!(candidates.iter().any(|id| id == "natives-windows"));
    }

    #[test]
    fn merge_libraries_prefers_child_version_for_same_artifact() {
        let merged = merge_libraries_prefer_first(
            &[library("org.ow2.asm:asm:9.9")],
            &[library("org.ow2.asm:asm:9.6")],
        );

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "org.ow2.asm:asm:9.9");
    }

    #[test]
    fn merge_libraries_keeps_distinct_classifiers() {
        let merged = merge_libraries_prefer_first(
            &[
                library("org.lwjgl:lwjgl:3.3.3"),
                library("org.lwjgl:lwjgl:3.3.3:natives-windows"),
            ],
            &[],
        );

        assert_eq!(merged.len(), 2);
    }

    fn lwjgl_for(version: &str, os: &str) -> Library {
        Library {
            rules: vec![allow_os_rule(os)],
            ..library(&format!("org.lwjgl:lwjgl:{version}"))
        }
    }

    #[test]
    fn merge_libraries_keeps_rule_variant_duplicates() {
        let mac = [lwjgl_for("3.2.1", "osx")];
        let linux = [lwjgl_for("3.2.2", "linux")];
        assert_eq!(
            merge_libraries_prefer_first(&mac, &linux),
            [mac, linux].concat()
        );
    }

    #[test]
    fn merge_libraries_drops_exact_rule_variant_duplicates() {
        let mut windows = library("org.lwjgl.lwjgl:lwjgl:2.9.0");
        windows.rules.push(allow_os_rule("windows"));
        let libs = [windows];
        assert_eq!(merge_libraries_prefer_first(&libs, &libs), libs);
    }

    #[test]
    fn a_repeated_name_takes_the_declaration_of_the_game() {
        let mut declared = lwjgl_for("2.9.0", "osx");
        declared.downloads = lwjgl_with_native()[0].downloads.clone();
        let named = lwjgl_for("2.9.0", "osx");
        let mirrored = Library {
            url: "https://example.invalid/".into(),
            ..named.clone()
        };
        let anywhere = library(&named.name);
        let other = library("org.example:other:1");
        let game = [declared.clone()];
        assert_eq!(
            merge_libraries_prefer_first(&[anywhere, other.clone(), named], &game),
            [declared.clone(), other]
        );
        // One with a source of its own can be another file.
        assert_eq!(
            merge_libraries_prefer_first(std::slice::from_ref(&mirrored), &game),
            [mirrored, declared]
        );
    }

    fn lwjgl_with_native() -> Vec<Library> {
        let base = library("org.lwjgl:lwjgl:3.1.6");
        let jar = |suffix: &str| LibraryArtifact {
            path: format!("org/lwjgl/lwjgl/3.1.6/lwjgl-3.1.6{suffix}.jar"),
            ..LibraryArtifact::default()
        };
        let downloads = LibraryDownload {
            artifact: Some(jar("")),
            ..LibraryDownload::default()
        };
        let mut native = downloads.clone();
        native
            .classifiers
            .insert("natives-windows".into(), jar("-natives-windows"));
        vec![
            Library {
                downloads: Some(downloads),
                ..base.clone()
            },
            Library {
                natives: HashMap::from([("windows".into(), "natives-windows".into())]),
                downloads: Some(native),
                ..base
            },
        ]
    }

    #[test]
    fn merge_libraries_keeps_native_classifier_duplicate() {
        let mut libraries = lwjgl_with_native();
        libraries[1].downloads.as_mut().unwrap().artifact = None;
        let merged = merge_libraries_prefer_first(&libraries, &[]);
        assert_eq!(merged.len(), 2);
        assert!(merged[1].natives.contains_key("windows"));
    }

    #[test]
    fn resolve_libraries_skips_duplicate_artifact_versions_from_existing_manifest() {
        let mut version = default_version();
        version.libraries = vec![
            library("org.ow2.asm:asm:9.9"),
            library("org.ow2.asm:asm:9.6"),
        ];

        let env = default_environment();
        let resolved = resolve_libraries(&version, Path::new("/tmp/axial"), &env);
        assert_eq!(resolved.len(), 1);
        assert!(
            resolved[0]
                .abs_path
                .ends_with("org/ow2/asm/asm/9.9/asm-9.9.jar")
        );
    }

    #[test]
    fn resolve_libraries_applies_rules_before_duplicate_keys() {
        let mut version = default_version();
        version.libraries = vec![lwjgl_for("3.2.1", "osx"), lwjgl_for("3.2.2", "linux")];
        let env = Environment {
            os_name: "linux".to_string(),
            os_arch: "x86_64".to_string(),
            ..default_environment()
        };

        let resolved = resolve_libraries(&version, Path::new("/tmp/axial"), &env);

        assert_eq!(resolved.len(), 1);
        assert!(
            resolved[0]
                .abs_path
                .ends_with("org/lwjgl/lwjgl/3.2.2/lwjgl-3.2.2.jar")
        );
    }

    #[test]
    fn resolve_libraries_resolves_native_classifier_before_duplicate_artifact_key() {
        let mut version = default_version();
        version.libraries = lwjgl_with_native();
        let env = Environment {
            os_name: "windows".to_string(),
            os_arch: "x86_64".to_string(),
            ..default_environment()
        };

        let resolved = resolve_libraries(&version, Path::new("C:/axial/library"), &env);

        assert_eq!(resolved.len(), 2);
        for (native, file) in [
            (false, "lwjgl-3.1.6.jar"),
            (true, "lwjgl-3.1.6-natives-windows.jar"),
        ] {
            assert!(
                resolved
                    .iter()
                    .any(|lib| lib.is_native == native && lib.abs_path.ends_with(file))
            );
        }
    }

    fn allow_os_rule(name: &str) -> Rule {
        Rule {
            action: "allow".to_string(),
            os: Some(OsRule {
                name: name.to_string(),
                arch: String::new(),
                version: String::new(),
            }),
            features: None,
        }
    }
}
