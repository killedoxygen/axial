//! The entry point that runs before the one of the game. It keeps Java's
//! thorough compiler back while the game loads, which leaves a slow computer
//! about half of its processor time.

use super::{
    compiler,
    linking::{LAST_KNOWN_JAVA, class_path},
};
use axial_minecraft::{
    launch::PATH_SEPARATOR,
    managed_path::{ManagedLibraryOperation, PublishedUse},
};
use std::{
    io::{Cursor, Read},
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

pub(crate) struct Start {
    path: String,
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
        if !(8..=LAST_KNOWN_JAVA).contains(&java) {
            return None;
        }
        let (sha256, _) = op.publish_compiled(&JAR, "jar").ok()?;
        let name = format!("{}.jar", hex::encode(sha256));
        Some(Self {
            path: compiler::java_path(&library.join("compiled").join(&name)).ok()?,
            java,
            main: main.to_owned(),
            _published: op.use_published([name]).ok()?,
        })
    }

    /// The last change to a command.
    pub(super) fn apply(&self, args: &mut Vec<String>) {
        enter(args, &self.main, &self.path, self.java);
    }
}

fn enter(args: &mut Vec<String>, main: &str, jar: &str, java: u32) {
    let at = args.iter().position(|arg| arg == main);
    let (Some(path), Some(at)) = (class_path(args), at) else {
        return;
    };
    if args[path].is_empty() {
        return;
    }
    args.insert(at, MAIN.into());
    args[path] = format!("{}{PATH_SEPARATOR}{jar}", args[path]);
    let mut options = [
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
    if java > 8 {
        options.push("--add-exports=java.base/jdk.internal.misc=ALL-UNNAMED".into());
        // Forge for 1.17 and 1.18 starts in a module that only Java itself may enter.
        if let (true, Some((module, _))) =
            (args.iter().any(|arg| arg == "-p"), main.rsplit_once('.'))
        {
            options.push(format!("--add-exports={module}/{module}=ALL-UNNAMED"));
        }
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
            enter(&mut args, "Game", "start.jar", java);
            args
        };
        let path = format!("a.jar{PATH_SEPARATOR}start.jar");
        let args = start(
            8,
            &["-cp", "a.jar", "-DEmu= Game ", "Game", "--name", "Game"],
        );
        assert_eq!(
            args[5..],
            ["-cp", &path, "-DEmu= Game ", MAIN, "Game", "--name", "Game"]
        );
        assert!(start(17, &["-cp", "a.jar", "Game"])[5].starts_with("--add-exports="));
        assert_eq!(start(17, &["-cp", "", "Game"]), ["-cp", "", "Game"]);

        let mut forge = ["-cp", "a.jar", "-p", "b.jar", "cpw.Launcher"]
            .map(str::to_owned)
            .to_vec();
        enter(&mut forge, "cpw.Launcher", "start.jar", 17);
        assert_eq!(forge[6], "--add-exports=cpw/cpw=ALL-UNNAMED");
    }
}
