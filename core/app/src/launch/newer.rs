//! Java 17 for releases that were made for Java 8 or 16. It starts from a class
//! image and compiles better code. The release, its loader and every mod have
//! to be known to run on it; everything else keeps the Java of its release.
//!
//! TODO(optimization): nothing here runs for now, because `has_prepared_start` only admits releases
//! for Java 21 and later. Bring prepared starts back for 1.13 to 1.17.1 once each release is shown
//! to play on Windows as smoothly as its original start.

use super::{
    compiler::{self, java_home, java_path},
    coordinator::LaunchCoordinator,
    delivery::{Answer, Slot},
    model::LaunchOptions,
    mods::ModSet,
    tool::{self, Stop, blocking},
};
use crate::{
    install::artifacts::InstalledVersionReceipt,
    instances::model::Instance,
    runtime::discovery::SelectedRuntime,
    settings::{ConfigJvmPreset, ConfigPerformanceMode},
    tasks::CancellationToken,
};
use axial_minecraft::{JavaRequirement, JavaVersion, VersionJson, launch::JAVA_RUNTIME_GAMMA};
use sha2::Digest;
use std::{io, path::Path};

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
        && numbers.next() == Some(Ok(1))
        && matches!(
            (numbers.next(), version.java_for(minecraft).major_version),
            (Some(Ok(13..=16)), 8) | (Some(Ok(17)), 16)
        );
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
            // Forge 37.0.60 is the first for 1.17.1 whose scripts run there.
            ("forge", "cpw.mods.bootstraplauncher.BootstrapLauncher") => {
                let scripts = "org.openjdk.nashorn:nashorn-core:15.3";
                version
                    .libraries
                    .iter()
                    .any(|library| library.name == scripts)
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
    slot: Slot,
    mods: Option<ModSet>,
    runs: Option<bool>,
}

impl NewerJava {
    /// A preparation `installs` Java 17. Play takes it only where it already is.
    pub(super) async fn find(
        launches: &LaunchCoordinator,
        installed: &InstalledVersionReceipt,
        instance: &Instance,
        options: &LaunchOptions,
        mods: Option<&ModSet>,
        installs: bool,
        cancel: &CancellationToken,
    ) -> Option<Self> {
        let version = installed.version();
        let modded = instance.loader_key != "vanilla";
        if !supports(version, &instance.minecraft_version, &instance.loader_key)
            || options.performance_mode != ConfigPerformanceMode::Managed
            || options.jvm_preset != ConfigJvmPreset::Automatic
            || !options.extra_jvm_args.is_empty()
            || modded && mods.is_none()
        {
            return None;
        }
        let (java, runtimes) = (self::version(), &launches.runtimes);
        let runtime = if installs {
            Box::pin(runtimes.prepare_for_launch(&java, "", cancel)).await
        } else {
            runtimes.select(&java, "", cancel).await
        }
        .ok()?;
        // The libraries of the release are for one processor.
        let old = JavaRequirement::for_game(&version.java_for(&instance.minecraft_version)).ok()?;
        if runtime.managed.is_none() || runtime.probe.architecture() != old.architecture {
            return None;
        }
        let key = compiler::key("newer java", installed, mods);
        let slot = Slot::new(&launches.storage, key.finalize().into());
        let known = slot.clone();
        let runs = blocking(move || known.get()).await.ok()?;
        Some(Self {
            runtime,
            slot,
            mods: mods.cloned(),
            runs: runs
                .map(|answer| answer == Answer::Yes)
                .or((!modded).then_some(true)),
        })
    }

    pub(super) fn runs(&self) -> bool {
        self.runs == Some(true)
    }

    /// Mods made for an old Java can name what a newer one no longer has.
    pub(super) async fn check(
        &mut self,
        host: &Path,
        old: &Path,
        library: &Path,
        stop: &Stop,
    ) -> io::Result<()> {
        let (None, Some(mods)) = (self.runs, &self.mods) else {
            return Ok(());
        };
        let mut command = compiler::command(host, library, 512, &[])?;
        command.args([
            "newer",
            &java_home(old)?,
            &java_home(self.runtime.probe.executable())?,
            &java_path(&mods.directory()?)?,
        ]);
        let checked = tool::run(command, stop).await;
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
        let slot = self.slot.clone();
        blocking(move || slot.put(if runs { Answer::Yes } else { Answer::No })).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_releases_and_loaders_get_a_newer_java() {
        let made_for = |java: i32, id: &str, main: &str| -> VersionJson {
            serde_json::from_value(serde_json::json!({
                "id": id, "type": "release", "mainClass": main,
                "javaVersion": { "component": "java", "majorVersion": java }
            }))
            .unwrap()
        };
        let release = |id: &str, main: &str| made_for(8, id, main);
        let game = "net.minecraft.client.main.Main";
        let vanilla = |id| supports(&release(id, game), id, "vanilla");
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

        for (java, id, runs) in [
            (16, "1.17", true),
            (16, "1.17.1", true),
            (17, "1.17.1", false),
            (17, "1.18.2", false),
        ] {
            assert_eq!(
                supports(&made_for(java, id, game), id, "vanilla"),
                runs,
                "{id}"
            );
        }
        let mut forge = made_for(16, "forge", "cpw.mods.bootstraplauncher.BootstrapLauncher");
        for (scripts, runs) in [("15.2", false), ("15.3", true)] {
            forge.libraries = serde_json::from_value(serde_json::json!([
                { "name": format!("org.openjdk.nashorn:nashorn-core:{scripts}") }
            ]))
            .unwrap();
            assert_eq!(supports(&forge, "1.17.1", "forge"), runs, "{scripts}");
        }
    }
}
