//! Command construction from verified, retained feature capabilities.

#[cfg(all(test, windows))]
#[path = "classpath_fixture.rs"]
mod classpath_fixture;

use super::{
    coordinator::{LaunchError, physical_work_error},
    jvm,
    model::{LaunchOptions, LaunchPlanError, LaunchPlanRequest, ValidatedLaunchCommand},
};
use crate::{
    runtime::model::{JavaArchitecture, JavaRequirement},
    tasks::CancellationToken,
};
use axial_minecraft::{
    LaunchVars, build_classpath, default_environment,
    launch::{PATH_SEPARATOR, java_path_argument},
    resolve_arguments, resolve_libraries,
};
use axial_resource::{
    PhysicalIoClass, PhysicalWorkOwner, PhysicalWorkParallelism, PhysicalWorkRequest,
};
use std::path::Path;

/// Builds the command in one admitted worker, off the async executor. Waiting
/// for admission ends on cancellation; an admitted build is always joined.
pub(crate) async fn build_admitted(
    request: LaunchPlanRequest,
    work: &PhysicalWorkOwner,
    cancellation: &CancellationToken,
) -> Result<ValidatedLaunchCommand, LaunchError> {
    // A built command has no game libraries attached yet.
    let admission = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(LaunchError::Cancelled),
        admission = work.admit(PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0)) => {
            admission.map_err(physical_work_error)?
        }
    };
    admission
        .run_parallel(move |_, workers| build(request, &workers))
        .await
        .map_err(physical_work_error)?
        .map_err(|error| {
            tracing::warn!(?error, stage = "build", "Launch plan rejected.");
            LaunchError::PlanRejected
        })
}

pub(super) fn environment(custom_resolution: bool) -> axial_minecraft::rules::Environment {
    let mut environment = default_environment();
    if custom_resolution {
        environment
            .features
            .insert("has_custom_resolution".into(), true);
    }
    environment
}

pub(crate) fn build(
    request: LaunchPlanRequest,
    workers: &PhysicalWorkParallelism,
) -> Result<ValidatedLaunchCommand, LaunchPlanError> {
    request
        .library_operation
        .validate_read_projection(&request.library_dir)
        .map_err(|_| LaunchPlanError::LibraryChanged)?;
    let version = request.installed.version();
    let java = match &request.newer {
        Some(_) => super::newer::version(),
        None => version.java_for(&request.target_version_id),
    };
    JavaRequirement::for_game(&java)
        .and_then(|requirement| {
            requirement.validate(request.runtime.info(), request.runtime.architecture())
        })
        .map_err(|_| LaunchPlanError::RuntimeIncompatible)?;
    if !valid_player_name(&request.auth)
        || request.auth.uuid.len() != 32
        || !request.auth.uuid.bytes().all(|b| b.is_ascii_hexdigit())
        || request.auth.access_token.is_empty()
    {
        return Err(LaunchPlanError::InvalidAccount);
    }
    let settings = &request.settings;
    validate_options(settings, &request.target_version_id, &version.kind)?;
    let (maximum, minimum) = heap(settings);
    let environment = environment(settings.resolution.is_some());
    let prepared = request
        .installed
        .launch_inputs(&request.library_dir, &environment);
    let classpath = if let Some(inputs) = prepared {
        check_natives(
            request.prepared_natives.as_deref(),
            inputs.native_libraries(),
        )?;
        inputs.classpath.clone()
    } else {
        let libraries = resolve_libraries(version, &request.library_dir, &environment);
        check_natives(request.prepared_natives.as_deref(), libraries.iter())?;
        build_classpath(&libraries, Some(request.installed.client_jar()))
            .map_err(|_| LaunchPlanError::InvalidCommand)?
    };
    let encode_path =
        |path: &Path| java_path_argument(path).map_err(|_| LaunchPlanError::InvalidCommand);
    let natives = request
        .prepared_natives
        .as_ref()
        .map(|prepared| encode_path(prepared.path()))
        .transpose()?
        .unwrap_or_default();
    let (width, height) = settings
        .resolution
        .map(|(w, h)| (w.to_string(), h.to_string()))
        .unwrap_or_default();
    let vars = LaunchVars {
        auth_player_name: request.auth.player_name.clone(),
        version_name: version.id.clone(),
        game_directory: encode_path(&request.game_dir)?,
        assets_root: encode_path(&request.library_dir.join("assets"))?,
        asset_index_name: version.asset_index.id.clone(),
        auth_uuid: request.auth.uuid.clone(),
        auth_access_token: request.auth.access_token.clone(),
        client_id: request.auth.client_id.clone(),
        auth_xuid: request.auth.xuid.clone(),
        user_type: request.auth.user_type.clone(),
        version_type: version.kind.clone(),
        launcher_name: settings.launcher_name.clone(),
        launcher_version: settings.launcher_version.clone(),
        natives_directory: natives.clone(),
        classpath,
        library_directory: encode_path(&request.library_dir.join("libraries"))?,
        resolution_width: width,
        resolution_height: height,
        game_assets: request
            .game_assets
            .as_deref()
            .map(encode_path)
            .transpose()?
            .unwrap_or_default(),
    };
    let (mut args, mut game_args) = match prepared {
        Some(inputs) => inputs.arguments.resolve(&vars),
        None => resolve_arguments(version, &environment, &vars),
    };
    jvm::append_launcher_args(&mut args, settings);
    args.extend([format!("-Xmx{maximum}M"), format!("-Xms{minimum}M")]);
    configure_native_paths(&mut args, &natives);
    if request.auth.is_offline()
        && matches!(request.target_version_id.as_str(), "1.16.4" | "1.16.5")
    {
        args.push("-Dminecraft.api.env=custom".into());
        for service in ["auth", "account", "session", "services"] {
            args.push(format!(
                "-Dminecraft.api.{service}.host=https://nope.invalid"
            ));
        }
    }
    // Java stopped accepting the signature of the older game archives. Axial has
    // already compared every archive with its published digest.
    if game_args.iter().any(|arg| arg.ends_with(".FMLTweaker")) {
        args.push("-Dfml.ignoreInvalidMinecraftCertificates=true".into());
    }
    // The first builds with this entry point look for libraries in the game
    // folder, and their profile does not name another one.
    if version.main_class == "net.minecraftforge.bootstrap.ForgeBootstrap"
        && !args
            .iter()
            .any(|arg| arg.starts_with("-DlibraryDirectory="))
    {
        args.push(format!("-DlibraryDirectory={}", vars.library_directory));
    }
    if request.target_version_id == "1.5.2"
        && version
            .libraries
            .iter()
            .any(|library| library.name == "net.minecraftforge:legacyfixer:1.0")
    {
        args.push("-Dfml.core.libraries.mirror=https://web.archive.org/web/20200830040255if_/http://files.minecraftforge.net/fmllibs/%s".into());
    }
    if request.newer.is_some() && version.main_class != "net.minecraft.client.main.Main" {
        args.extend(super::newer::opened());
    }
    args.extend(settings.extra_jvm_args.iter().cloned());
    let delivery = settings
        .delivery
        .as_ref()
        .filter(|_| request.managed_launch.is_some() && settings.extra_jvm_args.is_empty())
        .and_then(|prepared| {
            prepared.admit(&request.library_operation, &request.library_dir, &args)
        })
        .map(|selection| {
            let paths = request
                .prepared_natives
                .as_ref()
                .map(|tree| tree.paths())
                .unwrap_or_default();
            let properties = native_properties(
                &args,
                &natives,
                paths,
                request.runtime.architecture(),
                selection.vanilla(),
            );
            selection.with_properties(properties)
        });
    if version.main_class.is_empty()
        || version.main_class.starts_with('-')
        || !version
            .main_class
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '$'))
    {
        return Err(LaunchPlanError::InvalidCommand);
    }
    args.push(version.main_class.clone());
    if let Some(target) = &request.quick_play {
        target.append(&mut game_args, version)?;
    }
    args.extend(game_args);
    if args.len() > 16_384
        || args.iter().map(String::len).sum::<usize>() > 2 * 1024 * 1024
        || args.iter().any(|value| {
            value.contains("${") || value.chars().any(|c| c == '\0' || c == '\n' || c == '\r')
        })
    {
        return Err(LaunchPlanError::InvalidCommand);
    }
    let command = ValidatedLaunchCommand {
        delivery,
        linked: None,
        start: None,
        quick_play: request.quick_play,
        program: request.runtime.executable().to_owned(),
        args,
        cwd: request.game_dir,
        library_operation: request.library_operation,
        library_dir: request.library_dir,
        version_guard: request.version_guard,
        installed: request.installed,
        prepared_natives: request.prepared_natives,
        game_libraries: None,
        runtime: request.runtime,
        managed_launch: request.managed_launch,
        newer: request.newer,
    };
    command.revalidate(workers)?;
    Ok(command)
}

fn check_natives<'a>(
    natives: Option<&crate::install::vanilla::PreparedNatives>,
    mut libraries: impl Iterator<Item = &'a axial_minecraft::ResolvedLibrary>,
) -> Result<(), LaunchPlanError> {
    if let Some(natives) = natives {
        natives
            .validate_sources(libraries)
            .map_err(|_| LaunchPlanError::NativesUnavailable)
    } else if libraries.any(|library| library.is_native) {
        Err(LaunchPlanError::NativesUnavailable)
    } else {
        Ok(())
    }
}

/// `Configuration.DISABLE_HASH_CHECKS` in LWJGL 3.3.6 and later. Older versions ignore it.
const NO_HASH_CHECKS: &str = "-Dorg.lwjgl.util.NoHashChecks";

fn native_properties(
    args: &[String],
    path: &str,
    paths: crate::install::vanilla::NativePaths,
    architecture: JavaArchitecture,
    vanilla: bool,
) -> Vec<String> {
    let mut properties = Vec::new();
    if path.is_empty() || path.contains(PATH_SEPARATOR) {
        return properties;
    }
    if paths.jna == Some(architecture) && !args.iter().any(|arg| arg.starts_with("-Djna.")) {
        properties.push(format!("-Djna.boot.library.path={path}"));
    }
    if paths.lwjgl
        && !args
            .iter()
            .any(|arg| arg.starts_with("-Dorg.lwjgl.librarypath"))
    {
        properties.push(format!("-Dorg.lwjgl.librarypath={path}"));
        // LWJGL hashes every library that it takes from a native archive. These
        // archives already matched their published digest. A mod can bring its own.
        if vanilla && !args.iter().any(|arg| arg.starts_with(NO_HASH_CHECKS)) {
            properties.push(format!("{NO_HASH_CHECKS}=true"));
        }
    }
    properties
}

fn configure_native_paths(args: &mut Vec<String>, natives: &str) {
    // Verified native payloads are immutable. Runtime extraction and scratch
    // use ordinary JVM/library defaults, never this exact-cleanup directory.
    args.retain(|arg| !sets_runtime_temp_directory(arg));
    if !natives.is_empty() {
        args.push(format!("-Djava.library.path={natives}"));
    }
}

fn sets_runtime_temp_directory(arg: &str) -> bool {
    let Some(property) = arg.strip_prefix("-D") else {
        return false;
    };
    let key = property.split_once('=').map_or(property, |(key, _)| key);
    [
        "java.io.tmpdir",
        "jna.tmpdir",
        "org.lwjgl.system.SharedLibraryExtractPath",
        "io.netty.native.workdir",
    ]
    .contains(&key)
}

fn valid_player_name(auth: &super::model::LaunchAuthContext) -> bool {
    if auth.is_offline() {
        crate::settings::validate_username(&auth.player_name).is_ok()
    } else {
        // Microsoft accepts historical one- and two-character profile names.
        // Offline account creation retains the stricter local naming rule.
        !auth.player_name.is_empty()
            && auth.player_name.len() <= 16
            && auth
                .player_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }
}

/// Refuses an explicit preset meant for another game family. Vanilla adds no
/// launcher flags, so it never applies or refuses a preset; whether the VM
/// runs a preset is proven by `jvm::proven_launcher_args`.
pub(crate) fn validate_options(
    settings: &LaunchOptions,
    target: &str,
    version_kind: &str,
) -> Result<(), LaunchPlanError> {
    validate_settings(settings)?;
    if settings.performance_mode != crate::settings::ConfigPerformanceMode::Vanilla
        && !jvm::preset_targets(&settings.jvm_preset, target, version_kind)
    {
        return Err(LaunchPlanError::IncompatiblePreset);
    }
    Ok(())
}

fn heap(settings: &LaunchOptions) -> (i32, i32) {
    (
        settings.max_memory_mb.unwrap_or(4096),
        settings.min_memory_mb.unwrap_or(512),
    )
}

pub(crate) fn validate_settings(settings: &LaunchOptions) -> Result<(), LaunchPlanError> {
    if let Some((width, height)) = settings.resolution {
        if !(320..=16384).contains(&width) || !(320..=16384).contains(&height) {
            return Err(LaunchPlanError::InvalidResolution);
        }
    }
    let (maximum, minimum) = heap(settings);
    if !(crate::settings::HEAP_MIN_MB..=crate::settings::HEAP_MAX_MB).contains(&maximum)
        || !(crate::settings::INITIAL_HEAP_MIN_MB..=maximum).contains(&minimum)
    {
        return Err(LaunchPlanError::InvalidMemory);
    }
    validate_extra_args(&settings.extra_jvm_args)
}

pub(crate) fn split_extra_args(input: &str) -> Result<Vec<String>, LaunchPlanError> {
    if input.len() > 8192 {
        return Err(LaunchPlanError::InvalidJvmArguments);
    }
    shlex::split(input).ok_or(LaunchPlanError::InvalidJvmArguments)
}

/// The arguments written for another launcher that a launch accepts here, and
/// whether it would refuse others.
pub(crate) fn sort_foreign_args(input: &str) -> (Vec<String>, bool) {
    let Ok(words) = split_extra_args(input) else {
        return (Vec::new(), true);
    };
    let all = words.len();
    let mut accepted = Vec::new();
    for word in words {
        accepted.push(word);
        if validate_extra_args(&accepted).is_err() {
            accepted.pop();
        }
    }
    let refused = accepted.len() < all;
    (accepted, refused)
}

/// Explicit arguments pass to the VM as written, which reports what it does
/// not support; only launcher-owned settings and option ordering are refused.
fn validate_extra_args(args: &[String]) -> Result<(), LaunchPlanError> {
    let unlock = args
        .iter()
        .position(|arg| arg == "-XX:+UnlockExperimentalVMOptions");
    for (index, arg) in args.iter().enumerate() {
        if arg.is_empty() || !arg.starts_with('-') || arg.chars().any(char::is_control) {
            return Err(LaunchPlanError::InvalidJvmArguments);
        }
        if arg.starts_with("-Xmx")
            || arg.starts_with("-Xms")
            || arg.starts_with("-javaagent")
            || arg.starts_with("-agent")
            || arg.starts_with("-Xbootclasspath")
            || sets_runtime_temp_directory(arg)
            || [
                "-cp",
                "-classpath",
                "--class-path",
                "-jar",
                "-m",
                "--module",
                "--module-path",
                "-p",
            ]
            .iter()
            .any(|reserved| arg == reserved || arg.starts_with(&format!("{reserved}=")))
            || arg.strip_prefix("-D").is_some_and(|property| {
                [
                    "java.class.path",
                    "java.library.path",
                    "java.home",
                    "org.lwjgl.librarypath",
                    "minecraft.applet.TargetDirectory",
                ]
                .contains(&property.split_once('=').map_or(property, |(key, _)| key))
            })
        {
            return Err(LaunchPlanError::ReservedJvmArgument);
        }
        if arg.starts_with("-XX:G1NewSizePercent=") || arg.starts_with("-XX:G1MaxNewSizePercent=") {
            if unlock.is_none_or(|unlock| unlock > index) {
                return Err(LaunchPlanError::JvmOptionOrdering);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jna_boot_path_requires_the_probed_jvm_architecture_and_allows_extraction() {
        use JavaArchitecture::{Aarch64, X86_64};
        let paths = crate::install::vanilla::NativePaths {
            jna: Some(X86_64),
            lwjgl: false,
        };
        assert_eq!(
            native_properties(&[], "verified", paths, X86_64, true),
            ["-Djna.boot.library.path=verified"]
        );
        assert!(native_properties(&[], "verified", paths, Aarch64, true).is_empty());
        assert!(
            native_properties(
                &["-Djna.nosys=true".into()],
                "verified",
                paths,
                X86_64,
                true
            )
            .is_empty()
        );
    }

    #[test]
    fn only_verified_vanilla_natives_skip_the_repeated_hash() {
        let properties = |args: &[&str], path, lwjgl, vanilla| {
            let args = args.iter().map(ToString::to_string).collect::<Vec<_>>();
            let paths = crate::install::vanilla::NativePaths { jna: None, lwjgl };
            native_properties(&args, path, paths, JavaArchitecture::Aarch64, vanilla)
        };
        let staged = "-Dorg.lwjgl.librarypath=verified";
        let skipped = "-Dorg.lwjgl.util.NoHashChecks=true";
        assert_eq!(properties(&[], "verified", true, true), [staged, skipped]);
        assert_eq!(properties(&[], "verified", true, false), [staged]);
        for path in ["verified", ""] {
            assert!(properties(&[], path, false, true).is_empty());
        }
        assert!(properties(&[], "", true, true).is_empty());
        // The manifest has the last word on either property.
        assert!(properties(&["-Dorg.lwjgl.librarypath=own"], "verified", true, true).is_empty());
        for own in ["", "=false"] {
            let own = format!("-Dorg.lwjgl.util.NoHashChecks{own}");
            assert_eq!(properties(&[&own], "verified", true, true), [staged]);
        }
    }

    #[test]
    fn legacy_presets_admit_historical_versions_using_their_manifest_kind() {
        for mode in [
            crate::settings::ConfigPerformanceMode::Managed,
            crate::settings::ConfigPerformanceMode::Custom,
        ] {
            for preset in [
                jvm::PRESET_LEGACY,
                jvm::PRESET_LEGACY_PVP,
                jvm::PRESET_LEGACY_HEAVY,
            ] {
                let settings = LaunchOptions {
                    jvm_preset: preset.into(),
                    performance_mode: mode,
                    ..Default::default()
                };
                for (version, kind) in [
                    ("b1.0.2", "old_beta"),
                    ("a1.2.6", "old_alpha"),
                    ("c0.30_01c", "old_alpha"),
                    ("rd-132211", "old_alpha"),
                    ("1.12.2", "release"),
                ] {
                    assert_eq!(
                        validate_options(&settings, version, kind),
                        Ok(()),
                        "{preset} on {version}"
                    );
                }
                assert_eq!(
                    validate_options(&settings, "1.13", "release"),
                    Err(LaunchPlanError::IncompatiblePreset)
                );
                assert_eq!(
                    validate_options(&settings, "future-version", "release"),
                    Err(LaunchPlanError::IncompatiblePreset)
                );
            }
            let settings = LaunchOptions {
                jvm_preset: jvm::PRESET_SMOOTH.into(),
                performance_mode: mode,
                ..Default::default()
            };
            assert_eq!(
                validate_options(&settings, "b1.0.2", "old_beta"),
                Err(LaunchPlanError::IncompatiblePreset)
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn legacy_command_binds_applet_home_to_the_admitted_game_directory() {
        let (_root, prepared) = super::super::prepare::tests::legacy_fixture().await;
        super::super::prepare::tests::validate_before_spawn(&prepared)
            .await
            .unwrap();
        let command = prepared.validated_command();
        assert!(command.installed.version().is_legacy_version());
        assert_eq!(command.runtime.info().major, 8);
        let game = prepared
            .instance()
            .game_directory()
            .read_projection()
            .unwrap();
        let game = game.to_str().unwrap();
        assert!(game.contains(' '));
        assert_eq!(command.cwd().to_str().unwrap(), game);
        let main = command
            .args()
            .iter()
            .position(|arg| arg == &command.installed.version().main_class)
            .unwrap();
        let properties = command.args()[..main]
            .iter()
            .filter(|arg| {
                arg.as_str() == "-Dminecraft.applet.TargetDirectory"
                    || arg.starts_with("-Dminecraft.applet.TargetDirectory=")
            })
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(
            properties,
            [format!("-Dminecraft.applet.TargetDirectory={game}")]
        );
        assert!(
            command.args()[main + 1..]
                .windows(2)
                .any(|pair| pair == ["--gameDir", game])
        );
        // The pre-1.6 index is copied where the client reads it, not left hashed.
        let resources = Path::new(game).join("resources");
        assert!(
            command.args()[main + 1..]
                .windows(2)
                .any(|pair| pair == ["--assetsDir", resources.to_str().unwrap()])
        );
        assert_eq!(
            std::fs::read(resources.join("sound/step.ogg")).unwrap(),
            b"step"
        );
    }

    #[test]
    fn vanilla_1_20_1_keeps_verified_native_search_paths_out_of_runtime_scratch() {
        let version: axial_minecraft::VersionJson = serde_json::from_str(include_str!(
            "../../../../acceptance/fixtures/providers/mojang-1.20.1.json"
        ))
        .expect("real Mojang 1.20.1 manifest");
        let vars = LaunchVars {
            auth_player_name: "Player".into(),
            version_name: version.id.clone(),
            game_directory: "/instance".into(),
            assets_root: "/library/assets".into(),
            asset_index_name: version.asset_index.id.clone(),
            auth_uuid: axial_minecraft::offline_uuid("Player"),
            auth_access_token: "0".into(),
            client_id: String::new(),
            auth_xuid: String::new(),
            user_type: "msa".into(),
            version_type: "release".into(),
            launcher_name: "Axial".into(),
            launcher_version: "test".into(),
            natives_directory: "/verified/natives".into(),
            classpath: "verified-client.jar".into(),
            library_directory: "/library/libraries".into(),
            resolution_width: String::new(),
            resolution_height: String::new(),
            game_assets: String::new(),
        };
        let (mut args, game) = resolve_arguments(&version, &default_environment(), &vars);
        assert!(args.contains(&"-Djava.library.path=/verified/natives".into()));
        assert!(
            !args
                .iter()
                .any(|arg| arg.starts_with("-Dorg.lwjgl.librarypath="))
        );
        assert_eq!(
            args.iter()
                .filter(|arg| sets_runtime_temp_directory(arg))
                .count(),
            3
        );
        configure_native_paths(&mut args, &vars.natives_directory);
        assert!(!args.iter().any(|arg| sets_runtime_temp_directory(arg)));
        assert!(args.contains(&"-Djava.library.path=/verified/natives".into()));
        assert!(
            !args
                .iter()
                .any(|arg| arg.starts_with("-Dorg.lwjgl.librarypath=")),
            "the launcher must preserve standard JNI lookup for legacy native filenames"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-cp", "verified-client.jar"])
        );
        assert!(game.windows(2).any(|pair| pair == ["--username", "Player"]));
        assert!(args.iter().chain(&game).all(|arg| !arg.contains("${")));
    }

    #[test]
    fn authenticated_historical_names_do_not_use_offline_creation_limits() {
        use super::super::model::LaunchAuthContext;
        for name in ["a", "ab", "Valid_Name"] {
            let mut online = LaunchAuthContext::offline(name);
            online.access_token = "authenticated-provider-token".into();
            assert!(valid_player_name(&online), "{name}");
        }
        for name in ["", "a b", "12345678901234567", "a\n"] {
            let mut online = LaunchAuthContext::offline(name);
            online.access_token = "authenticated-provider-token".into();
            assert!(!valid_player_name(&online), "{name:?}");
        }
        assert!(!valid_player_name(&LaunchAuthContext::offline("ab")));
    }
    #[test]
    fn explicit_arguments_cannot_replace_owned_entrypoints_paths_or_runtime_scratch() {
        for arg in [
            "-cp",
            "--class-path=elsewhere",
            "-javaagent:agent.jar",
            "-Xmx8G",
            "-Djava.library.path=elsewhere",
            "-Dorg.lwjgl.librarypath=elsewhere",
            "-Dminecraft.applet.TargetDirectory=elsewhere",
            "-Djava.class.path",
            "-Djava.library.path",
            "-Djava.home",
            "-Dorg.lwjgl.librarypath",
            "-Dminecraft.applet.TargetDirectory",
            "@args",
            "Main",
        ] {
            assert!(validate_extra_args(&[arg.into()]).is_err(), "{arg}");
        }
        for key in [
            "java.io.tmpdir",
            "jna.tmpdir",
            "org.lwjgl.system.SharedLibraryExtractPath",
            "io.netty.native.workdir",
        ] {
            for argument in [format!("-D{key}=/verified/natives"), format!("-D{key}")] {
                assert_eq!(
                    validate_extra_args(&[argument.clone()]),
                    Err(LaunchPlanError::ReservedJvmArgument)
                );
                // Provider arguments are stripped rather than refused.
                let mut provider_args = vec![argument, "-Dunrelated.tmpdir=value".into()];
                configure_native_paths(&mut provider_args, "");
                assert_eq!(provider_args, ["-Dunrelated.tmpdir=value"]);
            }
        }
        for allowed in ["-Dexample=value", "-Djna.tmpdir.other=value"] {
            assert!(validate_extra_args(&[allowed.into()]).is_ok());
        }
    }
    #[test]
    fn quoting_and_experimental_option_order_are_preserved() {
        assert_eq!(
            split_extra_args("-Dlabel='with spaces'").unwrap(),
            ["-Dlabel=with spaces"]
        );
        assert_eq!(
            split_extra_args("-Dlabel='unfinished"),
            Err(LaunchPlanError::InvalidJvmArguments)
        );
        assert_eq!(
            validate_extra_args(&[
                "-XX:G1NewSizePercent=20".into(),
                "-XX:+UnlockExperimentalVMOptions".into()
            ],),
            Err(LaunchPlanError::JvmOptionOrdering)
        );
    }
}
