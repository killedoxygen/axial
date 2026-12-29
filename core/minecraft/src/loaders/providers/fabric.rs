//! The versions of Fabric.

use super::common::{
    FABRIC_META_BASE, build_record, fetch_json, infer_loader_build_metadata, profile_install_source,
};
use crate::loaders::types::{
    LoaderBuildRecord, LoaderComponentId, LoaderError, LoaderInstallStrategy, LoaderVersionIndex,
};
use serde::Deserialize;

/// The names of an unobfuscated Minecraft (26.1 and newer), which needs none.
const NO_NAMES: &str = "0.0.0";
const LAUNCH_WRAPPER: &str = "net.minecraft.launchwrapper.Launch";

#[derive(Deserialize)]
struct Build {
    loader: Loader,
    intermediary: Names,
    #[serde(rename = "launcherMeta")]
    launcher: Launcher,
}

#[derive(Deserialize)]
struct Loader {
    version: String,
    #[serde(default)]
    stable: bool,
}

#[derive(Deserialize)]
struct Names {
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Launcher {
    main_class: MainClass,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MainClass {
    Sides {
        #[serde(default)]
        client: String,
    },
    Both(String),
}

pub async fn fetch_builds(minecraft_version: &str) -> Result<LoaderVersionIndex, LoaderError> {
    fetch_builds_from(
        &format!("{FABRIC_META_BASE}/loader/{minecraft_version}"),
        minecraft_version,
    )
    .await
}

pub(crate) async fn fetch_builds_from(
    url: &str,
    minecraft_version: &str,
) -> Result<LoaderVersionIndex, LoaderError> {
    let builds = fetch_json::<Vec<Build>>(url).await?;
    let builds = builds
        .into_iter()
        .filter(|build| starts(build, minecraft_version));
    let mut records = Vec::<LoaderBuildRecord>::new();
    for build in builds {
        let loader = build.loader;
        if records
            .iter()
            .any(|record| record.loader_version == loader.version)
        {
            continue;
        }
        let meta =
            infer_loader_build_metadata(&loader.version, &[], false, false, Some(loader.stable));
        let install = profile_install_source(
            FABRIC_META_BASE,
            LoaderInstallStrategy::FabricProfile,
            minecraft_version,
            &loader.version,
        )?;
        let version = loader.version;
        let component = LoaderComponentId::Fabric;
        records.push(build_record(
            component,
            minecraft_version,
            version,
            meta,
            install,
        )?);
    }
    Ok(LoaderVersionIndex {
        component_id: LoaderComponentId::Fabric,
        builds: records,
    })
}

/// Fabric also lists builds that cannot start this version.
fn starts(build: &Build, minecraft_version: &str) -> bool {
    let main_class = match &build.launcher.main_class {
        MainClass::Sides { client } => client.trim(),
        MainClass::Both(both) => both.trim(),
    };
    match build.intermediary.version.as_str() {
        NO_NAMES => !main_class.is_empty() && main_class != LAUNCH_WRAPPER,
        names => !main_class.is_empty() && names == minecraft_version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_without_a_program_or_the_right_names_are_left_out() {
        let starts = |names: &str, main_class: serde_json::Value| {
            let build = serde_json::json!({
                "loader": {"version": "0.19.3", "stable": true},
                "intermediary": {"version": names},
                "launcherMeta": {"mainClass": main_class},
            });
            starts(&serde_json::from_value(build).unwrap(), "26.1")
        };
        let knot = "net.fabricmc.loader.impl.launch.knot.KnotClient";
        for main_class in [serde_json::json!(knot), serde_json::json!({"client": knot})] {
            assert!(starts("26.1", main_class.clone()));
            assert!(starts("0.0.0", main_class.clone()));
            assert!(!starts("1.21", main_class));
        }
        assert!(starts("26.1", serde_json::json!(LAUNCH_WRAPPER)));
        assert!(!starts("0.0.0", serde_json::json!(LAUNCH_WRAPPER)));
        assert!(!starts("26.1", serde_json::json!({})));
        assert!(!starts("26.1", serde_json::json!("  ")));
    }
}
