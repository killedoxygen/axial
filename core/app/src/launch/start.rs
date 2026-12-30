//! The entry point that runs before the one of the game. It keeps Java's
//! thorough compiler back while the game loads, which leaves a slow computer
//! about half of its processor time.

use super::{compiler, linking::LAST_KNOWN_JAVA};
use axial_minecraft::managed_path::{ManagedLibraryOperation, PublishedUse};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Cursor, Read},
    path::Path,
    sync::LazyLock,
};

const MAIN: &str = "axial.start.Main";

/// The compiler carries it, because one build makes both.
static JAR: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let read = || {
        let mut archive = zip::ZipArchive::new(Cursor::new(compiler::JAR)).ok()?;
        let mut bytes = Vec::new();
        archive
            .by_name("start.jar")
            .ok()?
            .read_to_end(&mut bytes)
            .ok()?;
        Some(bytes)
    };
    read().unwrap_or_default()
});

static NAME: LazyLock<String> =
    LazyLock::new(|| format!("{}.jar", hex::encode(Sha256::digest(&*JAR))));

pub(super) fn name() -> &'static str {
    &NAME
}

pub(super) fn publish(op: &ManagedLibraryOperation) -> io::Result<()> {
    op.publish_compiled(&JAR, "jar").map(drop)
}

/// Where `publish` left the entry point.
pub(super) fn path(library: &Path) -> io::Result<String> {
    compiler::java_path(&library.join("compiled").join(name()))
}

/// Adds the entry point to the classes of Java itself. The game never sees it there,
/// and Java opens no archive of the game to find it. A class image only suits a
/// start with the same option.
pub(super) fn option(path: &str) -> String {
    format!("-Xbootclasspath/a:{path}")
}

pub(crate) struct Start {
    option: String,
    java: u32,
    main: String,
    /// The game opens this file as it starts.
    _published: PublishedUse,
}

impl Start {
    pub(super) fn of(
        op: &ManagedLibraryOperation,
        library: &Path,
        java: u32,
        main: &str,
    ) -> Option<Self> {
        // On Java 8, the only older one, holding back made no start faster.
        if !(16..=LAST_KNOWN_JAVA).contains(&java) {
            return None;
        }
        publish(op).ok()?;
        Some(Self {
            option: option(&path(library).ok()?),
            java,
            main: main.to_owned(),
            _published: op.use_published([name().to_owned()]).ok()?,
        })
    }

    /// The last change to a command.
    pub(super) fn apply(&self, args: &mut Vec<String>) {
        enter(args, &self.main, &self.option, self.java);
    }
}

fn enter(args: &mut Vec<String>, main: &str, own: &str, java: u32) {
    let Some(at) = args.iter().position(|arg| arg == main) else {
        return;
    };
    args.insert(at, MAIN.into());
    let mut options = [
        own,
        // A Java without these starts all the same.
        "-XX:+IgnoreUnrecognizedVMOptions",
        "-XX:+UnlockDiagnosticVMOptions",
        "-XX:+WhiteBoxAPI",
        "-XX:-DisplayVMOutput",
        // The log goes to Axial, never to a terminal that NeoForge could draw in.
        "-Dterminal.jline=false",
    ]
    .map(str::to_owned)
    .to_vec();
    // Since 17, Java sizes its records of a method by the compilers in use, and holding
    // one back while a record is made would overrun it: this keeps the size the same.
    if java >= 17 {
        options.extend(
            [
                "-XX:+UnlockExperimentalVMOptions",
                "-XX:SpecTrapLimitExtraEntries=0",
            ]
            .map(str::to_owned),
        );
    }
    // Forge for 1.17 and 1.18 starts in a module that only Java itself may enter.
    if let (true, Some((module, _))) = (args.iter().any(|arg| arg == "-p"), main.rsplit_once('.')) {
        options.push(format!("--add-exports={module}/{module}=ALL-UNNAMED"));
    }
    args.splice(0..0, options);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_starts_behind_the_entry_point_of_axial() {
        let start = |java, args: &[&str]| {
            let mut args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
            enter(&mut args, "cpw.Launcher", "own", java);
            args
        };
        let plain = ["-cp", "a.jar", "cpw.Launcher", "--name", "cpw.Launcher"];
        let args = start(17, &plain);
        assert_eq!(args[0], "own");
        assert_eq!(
            args[8..],
            [
                "-cp",
                "a.jar",
                MAIN,
                "cpw.Launcher",
                "--name",
                "cpw.Launcher"
            ]
        );
        assert_eq!(start(16, &plain), [&args[..6], &args[8..]].concat());
        let forge = start(17, &["-cp", "a.jar", "-p", "b.jar", "cpw.Launcher"]);
        assert_eq!(forge[8], "--add-exports=cpw/cpw=ALL-UNNAMED");
    }
}
