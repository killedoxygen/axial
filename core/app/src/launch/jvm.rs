//! The one launch JVM policy: the launcher flags each performance mode adds to
//! a game's own version arguments and explicit preset compatibility. Explicit
//! choices are honoured or refused, never rewritten.
//!
//! Automatic follows the game's required Java generation. The exact VM
//! must report each option applied. Vanilla adds only heap bounds.

use super::{model::LaunchPlanError, resources::Room};
use crate::settings::ConfigPerformanceMode;
use axial_minecraft::{JavaProbeReceipt, JavaRuntimeInfo};

pub const PRESET_SMOOTH: &str = "smooth";
pub const PRESET_PERFORMANCE: &str = "performance";
pub const PRESET_ULTRA_LOW_LATENCY: &str = "ultra_low_latency";
pub const PRESET_LEGACY: &str = "legacy";
pub const PRESET_LEGACY_PVP: &str = "legacy_pvp";
pub const PRESET_LEGACY_HEAVY: &str = "legacy_heavy";

/// Probe one stable set per runtime. MetaspaceSize raises the initial GC
/// threshold during class loading. It neither preallocates nor caps metadata.
pub(crate) fn automatic_args(major: u32, room: Room) -> Vec<String> {
    // Compilation thresholds stay at VM defaults throughout gameplay.
    let mut args = match major {
        8 => vec!["-XX:+UseG1GC".to_string()],
        21 => vec!["-XX:MetaspaceSize=64M".to_string()],
        25 => vec!["-XX:MetaspaceSize=128M".to_string()],
        _ => Vec::new(),
    };
    args.extend(patience(major));
    match room {
        Room::Careful if major >= 17 => args.extend(THRIFT.map(String::from)),
        Room::Enough if matches!(major, 21 | 25) => args.push(CODE_CLEANUP.to_string()),
        _ => {}
    }
    args
}

/// Since 21, Java goes through the whole heap each time compiled code has taken another 15 % of
/// its space, however much is still free (JDK-8340434). With many mods that happens several
/// times during the start and on the way into the world, and occupies one of two processors for
/// seconds. This waits until the space is needed. A computer with 4 GB keeps the usual rule,
/// because its heap only shrinks at the end of such a pass.
const CODE_CLEANUP: &str = "-XX:SweeperThreshold=70";

/// For a computer with 4 GB. A game takes more memory than it uses there: its heap grows long
/// before it is full, and the C library keeps what Java's own threads gave back. After a fast
/// start the system does not know yet which part nobody needs. It threw out the wrong one, and
/// 39 mods stood still for minutes until the disk had brought everything back. With one of
/// these options alone they still did.
const THRIFT: [&str; 2] = [
    "-XX:MinHeapFreeRatio=10",
    "-XX:TrimNativeHeapInterval=10000",
];

/// Before 22, G1 cannot collect while a thread hands data to native code, such
/// as a chunk that is packed and saved. Another one that needs much memory then
/// asks only twice more and fails with an `OutOfMemoryError`, even if nearly
/// all of it is garbage (JDK-8192647).
fn patience(major: u32) -> Vec<String> {
    if major >= 22 {
        return Vec::new();
    }
    vec![
        "-XX:+UnlockDiagnosticVMOptions".to_string(),
        "-XX:GCLockerRetryAllocationCount=100".to_string(),
    ]
}

pub(crate) async fn proven_launcher_args(
    mode: ConfigPerformanceMode,
    preset: &str,
    room: Room,
    probe: &JavaProbeReceipt,
    cancellation: impl std::future::Future<Output = ()>,
) -> Result<Vec<String>, LaunchPlanError> {
    let preset = preset.trim();
    let explicit = !preset.is_empty();
    let args = match (mode, explicit) {
        (ConfigPerformanceMode::Vanilla, _) | (ConfigPerformanceMode::Custom, false) => {
            return Ok(Vec::new());
        }
        (ConfigPerformanceMode::Managed, false) => automatic_args(probe.info().major, room),
        _ if !preset_targets(preset, probe.info().major) => {
            return Err(LaunchPlanError::IncompatiblePreset);
        }
        (_, true) => preset_args(preset, probe.info()),
    };
    if args.is_empty() {
        return Ok(args);
    }
    tokio::pin!(cancellation);
    // Callers observe their own cancellation before classifying this.
    let mut applies = async |args: &[String]| {
        let applied = probe.applies_options(args, &mut cancellation).await;
        applied.map_err(|_| LaunchPlanError::RuntimeChanged)
    };
    if applies(&args).await? {
        return Ok(args);
    }
    if explicit {
        return Err(LaunchPlanError::IncompatiblePreset);
    }
    // The first builds of Java 17 and 21 do not start with an option for little memory.
    let mut others = args.clone();
    others.retain(|arg| !THRIFT.contains(&arg.as_str()));
    if others != args && !others.is_empty() && applies(&others).await? {
        return Ok(others);
    }
    Ok(Vec::new())
}

pub(super) fn append_launcher_args(args: &mut Vec<String>, settings: &super::model::LaunchOptions) {
    if !settings.jvm_preset.trim().is_empty() {
        args.extend_from_slice(&settings.launcher_args);
        return;
    }
    let mut defer_gc = settings.defer_metadata_gc;
    for arg in args.iter().chain(&settings.extra_jvm_args) {
        if overrides_automatic(arg) {
            return;
        }
        if arg.strip_prefix("-XX:").is_some_and(|flag| {
            flag.contains("Metaspace") || flag.starts_with("CompressedClassSpaceSize=")
        }) {
            defer_gc = false;
        }
    }
    args.extend(
        settings
            .launcher_args
            .iter()
            .filter(|arg| defer_gc || !arg.starts_with("-XX:MetaspaceSize="))
            .cloned(),
    );
}

fn overrides_automatic(arg: &str) -> bool {
    let Some(flag) = arg.strip_prefix("-XX:") else {
        return matches!(arg, "-Xint" | "-Xcomp" | "-Xmixed");
    };
    let name = flag.trim_start_matches(['+', '-']);
    name.starts_with("Tier")
        || name.starts_with("Compil")
        || name.starts_with("CICompiler")
        || name.contains("JVMCI")
        || (name.starts_with("Use") && name.ends_with("GC"))
}

fn preset_args(preset: &str, info: &JavaRuntimeInfo) -> Vec<String> {
    let mut args = match preset {
        PRESET_SMOOTH => vec![
            "-XX:+UseShenandoahGC".to_string(),
            "-XX:ShenandoahGCHeuristics=compact".to_string(),
        ],
        PRESET_ULTRA_LOW_LATENCY => {
            let mut args = vec!["-XX:+UseZGC".to_string()];
            // JEP 490 makes ZGC generational unconditionally in JDK 24 and
            // obsoletes this selector.
            if (21..24).contains(&info.major) {
                args.push("-XX:+ZGenerational".to_string());
            }
            args
        }
        PRESET_LEGACY => g1_args(200),
        PRESET_LEGACY_PVP => g1_args(15),
        PRESET_LEGACY_HEAVY => g1_args(100),
        PRESET_PERFORMANCE => g1_args(37),
        _ => return Vec::new(),
    };
    if args[0] == "-XX:+UseG1GC" {
        args.extend(patience(info.major));
    }
    args.push("-XX:+DisableExplicitGC".to_string());
    args
}

fn g1_args(pause_millis: i32) -> Vec<String> {
    vec![
        "-XX:+UseG1GC".to_string(),
        format!("-XX:MaxGCPauseMillis={pause_millis}"),
        "-XX:+UnlockExperimentalVMOptions".to_string(),
        "-XX:G1NewSizePercent=20".to_string(),
        "-XX:G1ReservePercent=20".to_string(),
        "-XX:G1HeapRegionSize=16M".to_string(),
    ]
}

/// Whether a preset is meant for games on this Java: the legacy presets for
/// Java 8, the concurrent collectors, which Java 8 doesn't have, for later ones.
/// Whether the runtime can run it is proven separately on the exact VM.
pub(crate) fn preset_targets(preset: &str, java_major: u32) -> bool {
    match preset {
        "" | PRESET_PERFORMANCE => true,
        PRESET_LEGACY | PRESET_LEGACY_PVP | PRESET_LEGACY_HEAVY => java_major == 8,
        PRESET_SMOOTH | PRESET_ULTRA_LOW_LATENCY => java_major > 8,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_presets_target_the_java_of_their_games() {
        for (preset, version, targeted) in [
            (PRESET_LEGACY_PVP, "1.8.9", true),
            (PRESET_LEGACY, "b1.7.3", true),
            (PRESET_LEGACY, "1.16.5", true),
            (PRESET_LEGACY, "1.20.4", false),
            (PRESET_SMOOTH, "1.16.5", false),
            (PRESET_SMOOTH, "1.17", true),
            (PRESET_ULTRA_LOW_LATENCY, "1.13", false),
            (PRESET_ULTRA_LOW_LATENCY, "1.21.1", true),
            (PRESET_PERFORMANCE, "1.8.9", true),
            ("", "1.21.1", true),
            ("unknown", "1.21.1", false),
        ] {
            let java = axial_minecraft::launch::expected_java(version).major_version;
            assert_eq!(
                preset_targets(preset, java as u32),
                targeted,
                "{preset} on {version}"
            );
        }
        for preset in [
            PRESET_SMOOTH,
            PRESET_PERFORMANCE,
            PRESET_ULTRA_LOW_LATENCY,
            PRESET_LEGACY,
        ] {
            let args = preset_args(preset, &info(21));
            assert!(
                !args.iter().any(|arg| arg.starts_with("-XX:CICompilerCount")
                    || arg.starts_with("-XX:ParallelGCThreads")
                    || arg.starts_with("-XX:ConcGCThreads")
                    || arg == "-XX:+AlwaysPreTouch"),
                "{preset}: {args:?}"
            );
        }
        assert!(
            preset_args(PRESET_ULTRA_LOW_LATENCY, &info(21)).contains(&"-XX:+ZGenerational".into())
        );
        assert!(
            !preset_args(PRESET_ULTRA_LOW_LATENCY, &info(24))
                .contains(&"-XX:+ZGenerational".into())
        );
    }

    #[test]
    fn automatic_tuning_respects_version_and_user_arguments() {
        use super::super::model::LaunchOptions;
        let patient = [
            "-XX:+UnlockDiagnosticVMOptions",
            "-XX:GCLockerRetryAllocationCount=100",
        ];
        assert_eq!(automatic_args(8, Room::Enough)[0], "-XX:+UseG1GC");
        assert_eq!(automatic_args(8, Room::Enough)[1..], patient);
        for major in [16, 17] {
            assert_eq!(automatic_args(major, Room::Enough), patient);
        }
        for major in [22, 26] {
            assert!(automatic_args(major, Room::Enough).is_empty());
        }
        for (major, threshold, others) in [
            (
                21,
                "-XX:MetaspaceSize=64M",
                &[patient[0], patient[1], CODE_CLEANUP][..],
            ),
            (25, "-XX:MetaspaceSize=128M", &[CODE_CLEANUP]),
        ] {
            let mut options = LaunchOptions {
                launcher_args: automatic_args(major, Room::Enough),
                ..Default::default()
            };
            let mut args = vec!["-XstartOnFirstThread".into()];
            append_launcher_args(&mut args, &options);
            assert_eq!(args[0], "-XstartOnFirstThread");
            assert_eq!(args[1..], *others);
            options.defer_metadata_gc = true;
            let mut args = Vec::new();
            append_launcher_args(&mut args, &options);
            assert_eq!(args[0], threshold);
            assert_eq!(args[1..], *others);
            let mut args = vec!["-XX:-TieredCompilation".into()];
            append_launcher_args(&mut args, &options);
            assert_eq!(args, ["-XX:-TieredCompilation"]);
            options
                .extra_jvm_args
                .push("-XX:CompileThresholdScaling=1.5".into());
            let mut args = Vec::new();
            append_launcher_args(&mut args, &options);
            assert!(args.is_empty());
        }
    }

    #[test]
    fn little_memory_only_changes_the_java_that_knows_how() {
        for major in [8, 16] {
            assert_eq!(
                automatic_args(major, Room::Careful),
                automatic_args(major, Room::Enough)
            );
        }
        for major in [17, 21, 25] {
            let mut args = automatic_args(major, Room::Enough);
            args.retain(|arg| arg != CODE_CLEANUP);
            assert_eq!(automatic_args(major, Room::Little), args);
            args.extend(THRIFT.map(String::from));
            assert_eq!(automatic_args(major, Room::Careful), args);
        }
    }

    #[test]
    fn existing_metaspace_policy_takes_precedence() {
        let mut options = super::super::model::LaunchOptions {
            launcher_args: automatic_args(25, Room::Enough),
            defer_metadata_gc: true,
            ..Default::default()
        };
        let mut args = vec!["-XX:MaxMetaspaceSize=64M".into()];
        append_launcher_args(&mut args, &options);
        assert_eq!(args, ["-XX:MaxMetaspaceSize=64M", CODE_CLEANUP]);
        options.extra_jvm_args.push("-XX:MetaspaceSize=32M".into());
        let mut args = Vec::new();
        append_launcher_args(&mut args, &options);
        assert_eq!(args, [CODE_CLEANUP]);
    }

    fn info(major: u32) -> JavaRuntimeInfo {
        JavaRuntimeInfo {
            id: String::new(),
            major,
            update: 0,
            distribution: String::new(),
            path: String::new(),
        }
    }

    /// A VM that answers flag-table probes with `axial-minecraft`'s
    /// `runtime/flag_tables`: captured HotSpot 25 and Temurin 8 tables,
    /// and an OpenJ9 response written to its no-table layout.
    #[cfg(unix)]
    async fn vm(root: &std::path::Path, version: &str, g1_table: &str) -> JavaProbeReceipt {
        use std::os::unix::fs::PermissionsExt as _;
        let tables = "../minecraft/src/runtime/flag_tables";
        let table = |name: &str| {
            std::fs::canonicalize(format!("{}/{tables}/{name}", env!("CARGO_MANIFEST_DIR")))
                .unwrap()
                .display()
                .to_string()
        };
        let java = root.join("java");
        std::fs::write(
            &java,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n\
                 *EnableJVMCI*) cat '{refused}' >&2; exit 1;;\n\
                 *UseZGC*) cat '{zgc}';;\n\
                 *PrintFlagsFinal*) cat '{g1}';;\n\
                 *) printf 'java.version = {version}\\nos.arch = aarch64\\n' >&2;;\n\
                 esac\n",
                refused = table("hotspot25-jvmci-refused.txt"),
                zgc = table("hotspot25-zgc.txt"),
                g1 = table(g1_table),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        axial_minecraft::probe_java(&java, None, std::future::pending())
            .await
            .unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn launcher_flags_are_admitted_only_where_the_exact_vm_applies_them() {
        use ConfigPerformanceMode::{Custom, Managed, Vanilla};
        let roots: Vec<_> = (0..4)
            .map(|_| {
                tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap()
            })
            .collect();
        let modern = vm(roots[0].path(), "25.0.1", "hotspot25-g1.txt").await;
        let legacy = vm(roots[1].path(), "1.8.0_512", "temurin8-g1.txt").await;
        let openj9 = vm(roots[2].path(), "1.8.0_472", "openj9-no-table.txt").await;
        let automatic = vm(roots[3].path(), "25.0.1", "hotspot25-automatic.txt").await;
        let proven = |mode, preset, probe| {
            proven_launcher_args(mode, preset, Room::Enough, probe, std::future::pending())
        };

        assert_eq!(
            proven(Managed, "", &automatic).await,
            Ok(automatic_args(25, Room::Enough))
        );
        // It does not know the ones for little memory and keeps the others.
        assert_eq!(
            proven_launcher_args(
                Managed,
                "",
                Room::Careful,
                &automatic,
                std::future::pending()
            )
            .await,
            Ok(vec!["-XX:MetaspaceSize=128M".to_string()])
        );
        assert_eq!(proven(Managed, "", &modern).await, Ok(Vec::new()));
        assert_eq!(
            proven(Managed, "", &legacy).await,
            Ok(automatic_args(8, Room::Enough))
        );
        let legacy_args = proven(Managed, PRESET_LEGACY, &legacy).await.unwrap();
        assert!(patience(8).iter().all(|arg| legacy_args.contains(arg)));
        assert!(legacy_args.contains(&"-XX:MaxGCPauseMillis=200".to_string()));
        assert!(legacy_args.contains(&"-XX:G1ReservePercent=20".to_string()));
        // Automatic adds nothing where the VM does not prove G1, and refuses nothing.
        assert_eq!(proven(Managed, "", &openj9).await, Ok(Vec::new()));
        assert_eq!(
            proven(Vanilla, PRESET_PERFORMANCE, &openj9).await,
            Ok(Vec::new())
        );
        assert_eq!(proven(Custom, "", &openj9).await, Ok(Vec::new()));

        let performance = proven(Custom, PRESET_PERFORMANCE, &modern).await.unwrap();
        assert!(performance.contains(&"-XX:MaxGCPauseMillis=37".to_string()));
        assert_eq!(
            proven(Managed, PRESET_ULTRA_LOW_LATENCY, &modern).await,
            Ok(vec![
                "-XX:+UseZGC".to_string(),
                "-XX:+DisableExplicitGC".to_string()
            ])
        );
        // Explicit presets the VM refuses or silently ignores are refused, never replaced.
        for (preset, probe) in [
            (PRESET_LEGACY, &modern),
            (PRESET_PERFORMANCE, &openj9),
            (PRESET_LEGACY_PVP, &openj9),
        ] {
            assert_eq!(
                proven(Custom, preset, probe).await,
                Err(LaunchPlanError::IncompatiblePreset),
                "{preset}"
            );
        }
        assert_eq!(
            proven(Custom, "unknown", &modern).await,
            Err(LaunchPlanError::IncompatiblePreset)
        );
    }
}
