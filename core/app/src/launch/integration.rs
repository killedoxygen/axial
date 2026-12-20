//! Selection happens before publication. Only the retained launch receipts can
//! turn the selection into a JVM argument.
use super::model::LaunchPlanRequest;
use crate::settings::{ConfigJvmPreset, ConfigPerformanceMode, EffectiveLaunchSettings};
use axial_minecraft::{
    JavaVersion, VersionJson, effective_java_version_for, launch::java_path_argument,
};

pub(super) fn java_for(base: &str, version: &VersionJson) -> JavaVersion {
    effective_java_version_for(base, &version.kind, &version.java_version)
}

// The Java adapter reads the class fingerprints from the same immutable rows.
const RELEASES: &str = include_str!("../../../../runtime/releases.tsv");

pub(super) fn supports_bridge(
    base: &str,
    loader: &str,
    version: &VersionJson,
    settings: &EffectiveLaunchSettings,
) -> bool {
    if loader != "vanilla"
        || !settings.auto_optimize
        || settings.performance_mode != ConfigPerformanceMode::Managed
        || settings.jvm_preset != ConfigJvmPreset::Automatic
        || !settings.java_path.is_empty()
        || !settings.extra_jvm_args.trim().is_empty()
        || base != version.id
        || version.materialized
        || !version.inherits_from.is_empty()
        || version.kind != "release"
    {
        return false;
    }
    let Some(client) = &version.downloads.client else {
        return false;
    };
    let java = &version.java_version;
    RELEASES.lines().any(|line| {
        let mut fields = line.split('\t');
        fields.next() == Some(base)
            && fields.next().and_then(|major| major.parse().ok()) == Some(java.major_version)
            && fields.next() == Some(java.component.as_str())
            && fields.next() == Some(version.main_class.as_str())
            && fields.next() == Some(client.sha1.as_str())
    })
}

pub(super) fn argument(request: &LaunchPlanRequest) -> Option<String> {
    let path = request.prepared_natives.as_ref()?.bridge_jar()?;
    let version = request.installed.version();
    if request.runtime.info().major != version.java_version.major_version as u32
        || !request.managed_launch.as_ref()?.instrumentation_available()
    {
        return None;
    }
    let path = java_path_argument(&path).ok()?;
    // HotSpot splits agent options at the first '=' and loads the jar via
    // platform-native path APIs before any Java fallback code can run.
    if path.contains('=') || (cfg!(windows) && (!path.is_ascii() || path.len() >= 260)) {
        return None;
    }
    Some(format!("-javaagent:{path}={}", version.id))
}

/// Child output is diagnostic only. Never accept names, paths or commands.
pub(super) enum Observation {
    Title(FirstTitle),
    World(u64),
    Frame(u64),
    Tick(u64),
}

impl Observation {
    pub fn parse(line: &str) -> Option<Self> {
        let (kind, value) = line.strip_prefix("Axial/1 ")?.split_once(' ')?;
        if kind == "title" {
            return FirstTitle::parse(line).map(Self::Title);
        }
        if !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        match (kind, value.parse::<u64>().ok()?) {
            ("world", ms @ 1..=3_600_000) => Some(Self::World(ms)),
            ("frame", us @ 1..=60_000_000) => Some(Self::Frame(us)),
            ("tick", us @ 1..=60_000_000) => Some(Self::Tick(us)),
            _ => None,
        }
    }
}

/// Untrusted, diagnostic-only event from the bundled Java bridge.
pub(super) struct FirstTitle {
    pub agent_ms: u64,
    pub registry_ms: u64,
    pub checks_skipped: u32,
}

impl FirstTitle {
    pub fn parse(line: &str) -> Option<Self> {
        let mut fields = line.strip_prefix("Axial/1 title ")?.split(' ');
        let mut number = || {
            let field = fields.next()?;
            field
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| field.parse::<u64>().ok())?
        };
        let agent_ms = number()?;
        let registry_ms = number()?;
        let checks_skipped = u32::try_from(number()?).ok()?;
        if fields.next().is_some() || registry_ms > agent_ms || agent_ms == 0 {
            return None;
        }
        Some(Self {
            agent_ms,
            registry_ms,
            checks_skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ConfigView, InstanceSettings};

    #[test]
    fn only_exact_managed_vanilla_profiles_get_the_bridge() {
        let settings = InstanceSettings {
            auto_optimize: true,
            ..Default::default()
        }
        .effective(&ConfigView::default())
        .unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for row in RELEASES.lines() {
            let fields: Vec<_> = row.split('\t').collect();
            let base = fields[0];
            assert!(ids.insert(base));
            let major = fields[1].parse::<i32>().unwrap();
            let (component, main, sha1) = (fields[2], fields[3], fields[4]);
            let mut version: VersionJson = serde_json::from_value(serde_json::json!({
                "id": base, "type": "release", "mainClass": main,
                "javaVersion": {"majorVersion": major, "component": component},
                "downloads": {"client": {"sha1": sha1}}
            }))
            .unwrap();
            assert!(supports_bridge(base, "vanilla", &version, &settings));
            assert!(!supports_bridge("unknown", "vanilla", &version, &settings));
            for loader in ["fabric", "forge", "neoforge", "quilt", "unknown"] {
                assert!(!supports_bridge(base, loader, &version, &settings));
            }
            let disabled = |change: fn(&mut EffectiveLaunchSettings)| {
                let mut options = settings.clone();
                change(&mut options);
                assert!(!supports_bridge(base, "vanilla", &version, &options));
            };
            disabled(|s| s.auto_optimize = false);
            disabled(|s| s.performance_mode = ConfigPerformanceMode::Vanilla);
            disabled(|s| s.performance_mode = ConfigPerformanceMode::Custom);
            disabled(|s| s.jvm_preset = ConfigJvmPreset::Smooth);
            disabled(|s| s.java_path = "/custom/java".into());
            disabled(|s| s.extra_jvm_args = "-Xint".into());
            version.main_class.push('X');
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
            version.main_class.pop();
            version.materialized = true;
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
            version.materialized = false;
            version.inherits_from = base.into();
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
            version.inherits_from.clear();
            version.java_version.component.push('X');
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
            version.java_version.component.pop();
            version.java_version.major_version += 1;
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
            version.java_version.major_version = major;
            version.kind = "snapshot".into();
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
            version.kind = "release".into();
            version.id = "99.1".into();
            assert!(!supports_bridge(
                &version.id,
                "vanilla",
                &version,
                &settings
            ));
            version.id = base.into();
            version.downloads.client.as_mut().unwrap().sha1.clear();
            assert!(!supports_bridge(base, "vanilla", &version, &settings));
        }
        assert_eq!(ids.len(), 105);
        for id in ["1.0", "1.5.2", "1.8.9", "1.17", "1.18", "1.21.11", "26.4.1"] {
            assert!(ids.contains(id));
        }
    }
}
