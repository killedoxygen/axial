//! Java 17 for releases that were made for Java 8. It starts from a class
//! image and compiles better code. The release, its loader and every mod have
//! to be known to run on it; everything else keeps the Java of its release.

use super::{
    delivery::{ModSet, compiler_digest, compiler_path, enrollment},
    linking::java_path,
    model::LaunchOptions,
    tool,
};
use crate::{
    install::artifacts::InstalledVersionReceipt,
    instances::model::Instance,
    runtime::discovery::{RuntimeDiscovery, SelectedRuntime},
    settings::ConfigPerformanceMode,
    storage::MetadataStore,
    tasks::CancellationToken,
};
use axial_minecraft::{JavaRequirement, JavaVersion, VersionJson, launch::JAVA_RUNTIME_GAMMA};
use sha2::{Digest, Sha256};
use std::{io, path::Path, sync::Arc, time::Duration};

/// What a check stores where a delivery has its receipt.
const NEEDS_OLD_JAVA: [u8; 32] = enrollment::ANSWERS[0];
const RUNS: [u8; 32] = enrollment::ANSWERS[1];

pub(super) fn version() -> JavaVersion {
    JavaVersion {
        component: JAVA_RUNTIME_GAMMA.into(),
        major_version: 17,
    }
}

/// Whether this release and its loader support Java 17 themselves.
fn supports(version: &VersionJson, minecraft: &str, loader: &str) -> bool {
    let mut numbers = minecraft.split('.').map(str::parse::<u32>);
    let known = version.kind == "release"
        && version.java_for(minecraft).major_version == 8
        && numbers.next() == Some(Ok(1))
        && matches!(numbers.next(), Some(Ok(13..=16)));
    known
        && match (loader, version.main_class.as_str()) {
            ("vanilla", "net.minecraft.client.main.Main")
            | ("fabric", "net.fabricmc.loader.impl.launch.knot.KnotClient")
            | ("quilt", "org.quiltmc.loader.impl.launch.knot.KnotClient") => true,
            // Late builds for 1.16.5 ask a newer Java to open what they need.
            ("forge", "cpw.mods.modlauncher.Launcher") => {
                version.arguments.as_ref().is_some_and(|arguments| {
                    let opened = "--add-opens=java.base/java.util.jar=ALL-UNNAMED";
                    let mut values = arguments.jvm.iter().flat_map(|arg| &arg.value);
                    values.any(|value| value == opened)
                })
            }
            _ => false,
        }
}

/// Packages that code for an old Java could reach by reflection. A newer one closes them.
#[rustfmt::skip]
const OPENED: &[&str] = &[
    "java.io", "java.lang", "java.lang.annotation", "java.lang.invoke", "java.lang.ref",
    "java.lang.reflect", "java.math", "java.net", "java.nio", "java.nio.channels",
    "java.nio.charset", "java.nio.file", "java.nio.file.attribute", "java.security",
    "java.text", "java.time", "java.util", "java.util.concurrent",
    "java.util.concurrent.atomic", "java.util.concurrent.locks", "java.util.function",
    "java.util.jar", "java.util.regex", "java.util.stream", "java.util.zip", "sun.net.www",
    "sun.net.www.protocol.http", "sun.net.www.protocol.https", "sun.net.www.protocol.jar",
    "sun.nio.ch", "sun.nio.fs", "sun.security.ssl", "sun.security.util",
    "sun.reflect.annotation",
];

pub(super) fn opened() -> impl Iterator<Item = String> {
    let package = |name| format!("--add-opens=java.base/{name}=ALL-UNNAMED");
    OPENED.iter().map(package)
}

#[derive(Clone)]
pub(crate) struct NewerJava {
    pub(super) runtime: SelectedRuntime,
    storage: Arc<MetadataStore>,
    key: [u8; 32],
    mods: Option<ModSet>,
    runs: Option<bool>,
}

impl NewerJava {
    pub(super) async fn find(
        runtimes: &RuntimeDiscovery,
        storage: &Arc<MetadataStore>,
        installed: &InstalledVersionReceipt,
        instance: &Instance,
        options: &LaunchOptions,
        mods: Option<&ModSet>,
        cancel: &CancellationToken,
    ) -> Option<Self> {
        let version = installed.version();
        let modded = instance.loader_key != "vanilla";
        if !supports(version, &instance.minecraft_version, &instance.loader_key)
            || options.performance_mode != ConfigPerformanceMode::Managed
            || !options.jvm_preset.is_empty()
            || !options.extra_jvm_args.is_empty()
            || modded && mods.is_none()
        {
            return None;
        }
        let runtime = runtimes.select(&self::version(), "", cancel).await.ok()?;
        // The libraries of the release are for one processor.
        let old = JavaRequirement::for_game(&version.java_for(&instance.minecraft_version)).ok()?;
        if runtime.managed.is_none() || runtime.probe.architecture() != old.architecture {
            return None;
        }
        let mut key = Sha256::new();
        for part in ["newer java", compiler_digest(), &version.id] {
            key.update(part);
            key.update([0]);
        }
        key.update(installed.code_digest());
        key.update(mods.map_or([0; 32], ModSet::digest));
        let key: [u8; 32] = key.finalize().into();
        let db = storage.clone();
        let runs = tokio::task::spawn_blocking(move || enrollment::receipt(&db, &key))
            .await
            .ok()??
            .map(|receipt| receipt == RUNS)
            .or((!modded).then_some(true));
        Some(Self {
            runtime,
            storage: storage.clone(),
            key,
            mods: mods.cloned(),
            runs,
        })
    }

    pub(super) fn runs(&self) -> bool {
        self.runs == Some(true)
    }

    /// Mods made for an old Java can name what a newer one no longer has.
    pub(super) async fn check(
        &mut self,
        compiler: &Path,
        old: &Path,
        library: &Path,
        stop: &enrollment::Stop,
    ) -> io::Result<()> {
        let (None, Some(mods)) = (self.runs, &self.mods) else {
            return Ok(());
        };
        let home = |java: &Path| {
            let home = java.parent().and_then(Path::parent);
            java_path(home.ok_or(io::ErrorKind::NotFound)?)
        };
        let mut command = tool::java(compiler);
        command
            .arg("-Xmx512m")
            .arg("-jar")
            .arg(java_path(&compiler_path(library))?)
            .arg("newer")
            .arg(home(old)?)
            .arg(home(self.runtime.probe.executable())?)
            .arg(java_path(&mods.directory()?)?);
        let checked = tool::run(command, Duration::from_secs(60), stop).await;
        if !mods.valid() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let runs = match checked {
            Ok(_) => true,
            Err(error) if tool::is_verdict(&error) => false,
            Err(error) => return Err(error),
        };
        self.record(runs).await?;
        self.runs = Some(runs);
        Ok(())
    }

    /// Lets later launches keep the Java of their release, where this one does not.
    pub(super) async fn refuse(&self) -> io::Result<()> {
        self.record(false).await
    }

    async fn record(&self, runs: bool) -> io::Result<()> {
        let (storage, key) = (self.storage.clone(), self.key);
        let receipt = if runs { RUNS } else { NEEDS_OLD_JAVA };
        tokio::task::spawn_blocking(move || enrollment::put_receipt(&storage, &key, &receipt))
            .await
            .map_err(io::Error::other)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_releases_and_loaders_get_a_newer_java() {
        let release = |id: &str, main: &str| -> VersionJson {
            serde_json::from_value(serde_json::json!({
                "id": id, "type": "release", "mainClass": main,
                "javaVersion": { "component": "jre-legacy", "majorVersion": 8 }
            }))
            .unwrap()
        };
        let vanilla = |id| {
            supports(
                &release(id, "net.minecraft.client.main.Main"),
                id,
                "vanilla",
            )
        };
        for id in ["1.13", "1.14.4", "1.16.5"] {
            assert!(vanilla(id), "{id}");
        }
        for id in ["1.12.2", "1.7.10", "1.17.1", "20w14a"] {
            assert!(!vanilla(id), "{id}");
        }
        let fabric = "net.fabricmc.loader.impl.launch.knot.KnotClient";
        assert!(supports(&release("fabric", fabric), "1.16.5", "fabric"));
        assert!(!supports(&release("fabric", fabric), "1.16.5", "quilt"));
        let mut forge = release("forge", "cpw.mods.modlauncher.Launcher");
        assert!(!supports(&forge, "1.16.5", "forge"));
        forge.arguments = serde_json::from_value(serde_json::json!({
            "jvm": ["-DignoreList=a", "--add-opens=java.base/java.util.jar=ALL-UNNAMED"]
        }))
        .unwrap();
        assert!(supports(&forge, "1.16.5", "forge"));
        forge.kind = "snapshot".into();
        assert!(!supports(&forge, "1.16.5", "forge"));
    }
}
