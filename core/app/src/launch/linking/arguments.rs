//! What a command says about the classes of its game.

use super::refused;
use axial_minecraft::launch::PATH_SEPARATOR;
use sha2::{Digest, Sha256};
use std::{ffi::OsStr, io, path::Path};

/// The libraries that load the classes of a game with mods, by their folder. A
/// launch uses the first one that it has. LaunchWrapper is not among them: with
/// mods up to 1.12.2, nobody could show yet that a linked game needs no more
/// work in a world than the original one.
pub(super) const LOADERS: [&str; 7] = [
    "net/fabricmc/fabric-loader",
    "org/quiltmc/quilt-loader",
    "net/minecraftforge/securemodules",
    "cpw/mods/securejarhandler",
    "net/neoforged/fancymodloader/securejarhandler",
    "net/neoforged/fancymodloader/loader",
    "cpw/mods/modlauncher",
];

/// The libraries that start such a loader. They ask for the name of each archive.
const STARTERS: [&str; 2] = [
    "cpw/mods/bootstraplauncher",
    "net/neoforged/fancymodloader/bootstraplauncher",
];

/// The arguments that can change a class. VM options cannot. Neither can what
/// the launcher and the account are called, nor the names of `folders` that
/// belong to this one launch.
pub(super) fn arguments(args: &[String], main: &str, folders: &[String]) -> [u8; 32] {
    const UNRELATED: [&str; 3] = ["-X", "-Dminecraft.launcher.", "-Dminecraft.api."];
    let mut digest = Sha256::new();
    for arg in args.iter().take_while(|arg| *arg != main) {
        if UNRELATED.iter().any(|prefix| arg.starts_with(prefix)) {
            continue;
        }
        digest.update(
            folders
                .iter()
                .fold(arg.clone(), |arg, path| arg.replace(path, "")),
        );
        digest.update([0]);
    }
    digest.finalize().into()
}

/// The arguments that decide how the VM lays out its objects. It ignores every
/// class image, even its own, that was made with another layout.
pub(super) fn layout(args: &[String]) -> Vec<String> {
    const OPTIONS: [&str; 5] = [
        "UseZGC",
        "UseCompressedOops",
        "UseCompressedClassPointers",
        "UseCompactObjectHeaders",
        "ObjectAlignmentInBytes",
    ];
    /// Short addresses do not reach further.
    const COMPRESSED_MB: u64 = 32 << 10;
    let heap = args
        .iter()
        .rev()
        .find_map(|arg| arg.strip_prefix("-Xmx")?.strip_suffix('M')?.parse().ok());
    let wide = heap.is_some_and(|heap: u64| heap >= COMPRESSED_MB);
    wide.then(|| "-XX:-UseCompressedOops".to_owned())
        .into_iter()
        .chain(
            args.iter()
                .filter(|arg| {
                    arg.strip_prefix("-XX:").is_some_and(|option| {
                        let name = option.trim_start_matches(['+', '-']);
                        OPTIONS.contains(&name.split('=').next().unwrap_or(name))
                    })
                })
                .cloned(),
        )
        .collect()
}

pub(super) fn class_path(args: &[String]) -> Option<usize> {
    args.iter()
        .position(|arg| matches!(arg.as_str(), "-cp" | "-classpath" | "--class-path"))
        .map(|flag| flag + 1)
        .filter(|value| *value < args.len())
}

/// Each module path with the index of its argument and the length of its flag.
pub(super) fn module_paths(args: &[String]) -> impl Iterator<Item = (usize, usize)> {
    const FLAG: &str = "--module-path=";
    args.iter().enumerate().filter_map(|(i, arg)| {
        if arg.starts_with(FLAG) {
            Some((i, FLAG.len()))
        } else if i > 0 && matches!(args[i - 1].as_str(), "-p" | "--module-path") {
            Some((i, 0))
        } else {
            None
        }
    })
}

pub(super) fn archives(args: &[String]) -> Vec<String> {
    class_path(args)
        .map(|value| args[value].as_str())
        .into_iter()
        .chain(module_paths(args).map(|(i, flag)| &args[i][flag..]))
        .flat_map(|paths| paths.split(PATH_SEPARATOR).map(str::to_owned))
        .collect()
}

/// Puts the patched loader where the original stands. A module must not also be on the class path.
pub(super) fn replace(args: &mut [String], original: &str, patched: &str) -> io::Result<()> {
    // Some loaders spell the paths of their modules with other separators than the launcher.
    let is_original = |path: &str| Path::new(path) == Path::new(original);
    let paths: Vec<_> = module_paths(args).collect();
    let mut module = false;
    for (i, flag) in paths {
        let (prefix, value) = args[i].split_at(flag);
        if value.split(PATH_SEPARATOR).any(is_original) {
            let value: Vec<_> = value
                .split(PATH_SEPARATOR)
                .map(|path| if is_original(path) { patched } else { path })
                .collect();
            args[i] = format!("{prefix}{}", value.join(PATH_SEPARATOR));
            module = true;
        }
    }
    let value = class_path(args).ok_or_else(refused)?;
    let mut found = module;
    let paths: Vec<_> = args[value]
        .split(PATH_SEPARATOR)
        .filter_map(|path| {
            if !is_original(path) {
                return Some(path);
            }
            found = true;
            (!module).then_some(patched)
        })
        .collect();
    args[value] = paths.join(PATH_SEPARATOR);
    found.then_some(()).ok_or_else(refused)
}

/// The folder of a library inside `libraries`.
fn folder(path: &str, libraries: &str) -> Option<String> {
    let path = Path::new(path).strip_prefix(libraries).ok()?;
    let names: Vec<_> = path.iter().filter_map(OsStr::to_str).collect();
    Some(names[..names.len().checked_sub(2)?].join("/"))
}

/// The archive with the class loader of the game and which of the known ones it
/// is. Two archives of one kind leave no answer.
pub(super) fn loader(
    archives: &[String],
    libraries: &str,
) -> io::Result<Option<(&'static str, String)>> {
    let kind = |path: &String| {
        let folder = folder(path, libraries)?;
        LOADERS.iter().position(|loader| *loader == folder)
    };
    let found: Vec<_> = archives
        .iter()
        .filter_map(|path| kind(path).map(|kind| (kind, path)))
        .collect();
    let Some((first, path)) = found.iter().min_by_key(|(kind, _)| kind) else {
        return Ok(None);
    };
    // A launcher of modules names one archive twice, and not always with the same separators.
    if found
        .iter()
        .any(|(kind, other)| kind == first && Path::new(other) != Path::new(path))
    {
        return Err(io::Error::other(
            "two archives load the classes of the game",
        ));
    }
    Ok(Some((LOADERS[*first], (*path).clone())))
}

/// The archive that starts the loader, if that is another one.
pub(super) fn starter(archives: &[String], libraries: &str) -> Option<String> {
    let starts = |path: &&String| {
        folder(path, libraries).is_some_and(|folder| STARTERS.contains(&folder.as_str()))
    };
    archives.iter().find(starts).cloned()
}

/// The loader that leaves the libraries of the game to the class path.
pub(super) const SHARED_LIBRARIES: &str = "cpw/mods/modlauncher";

/// The start of a class path that serves the loader itself. Most loaders define
/// every later class, and the VM compares each of those with each entry here.
pub(super) fn own_classes(class_path: &str, patched: &str) -> String {
    let paths: Vec<_> = class_path.split(PATH_SEPARATOR).collect();
    let last = paths.iter().position(|path| *path == patched);
    paths[..=last.unwrap_or(0)].join(PATH_SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn join(paths: &[&str]) -> String {
        paths.join(PATH_SEPARATOR)
    }

    #[test]
    fn a_patched_loader_stands_where_the_original_stood() {
        let cp = join(&["a.jar", "loader.jar", "b.jar"]);
        let mut args = strings(&["-Xmx4G", "-cp", &cp, "Main"]);
        replace(&mut args, "loader.jar", "patched.jar").unwrap();
        let expected = join(&["a.jar", "patched.jar", "b.jar"]);
        assert_eq!(args, strings(&["-Xmx4G", "-cp", &expected, "Main"]));
        assert_eq!(
            own_classes(&expected, "patched.jar"),
            join(&["a.jar", "patched.jar"])
        );
        assert_eq!(own_classes(&expected, "module.jar"), "a.jar");
        assert!(replace(&mut args, "loader.jar", "patched.jar").is_err());

        // The class path of a module launcher repeats its modules.
        let modules = join(&["loader.jar", "asm.jar"]);
        for flag in [
            vec!["-p".to_owned(), modules.clone()],
            vec![format!("--module-path={modules}")],
        ] {
            let mut args = strings(&["-cp", &cp]);
            args.extend(flag);
            args.push("Main".into());
            replace(&mut args, "loader.jar", "patched.jar").unwrap();
            assert_eq!(args[1], join(&["a.jar", "b.jar"]));
            assert!(args[args.len() - 2].ends_with(&join(&["patched.jar", "asm.jar"])));
        }
    }

    /// One path in the spelling of the launcher and in that of a loader's own arguments.
    const SPELLINGS: [&str; 2] = if cfg!(windows) {
        [
            r"C:\library\cpw\mods\securejarhandler\2\s.jar",
            "C:/library/cpw/mods/securejarhandler/2/s.jar",
        ]
    } else {
        [
            "/library/cpw/mods/securejarhandler/2/s.jar",
            "/library//cpw/mods/securejarhandler/2/s.jar",
        ]
    };

    #[test]
    fn a_module_can_have_another_spelling_than_its_class_path_entry() {
        let library = if cfg!(windows) {
            r"C:\library"
        } else {
            "/library"
        };
        for (class_path, module) in [(0, 1), (1, 0)] {
            let mut args = strings(&[
                "-cp",
                SPELLINGS[class_path],
                "-p",
                SPELLINGS[module],
                "Main",
            ]);
            let (kind, path) = loader(&archives(&args), library).unwrap().unwrap();
            assert_eq!(kind, "cpw/mods/securejarhandler");
            replace(&mut args, &path, "patched.jar").unwrap();
            assert_eq!(args, strings(&["-cp", "", "-p", "patched.jar", "Main"]));
        }
    }

    #[test]
    fn one_archive_loads_the_classes_of_a_game() {
        let of = |paths: &[&str]| {
            let paths: Vec<_> = paths
                .iter()
                .map(|path| format!("/library/{path}"))
                .collect();
            loader(&paths, "/library")
        };
        let modules =
            "net/neoforged/fancymodloader/securejarhandler/9.0.18/securejarhandler-9.0.18.jar";
        let launcher = "net/neoforged/fancymodloader/loader/9.0.18/loader-9.0.18.jar";
        // This one still carries the class that an older generation loaded the game with.
        let (kind, path) = of(&[launcher, "org/ow2/asm/asm/9/asm-9.jar", modules])
            .unwrap()
            .unwrap();
        assert_eq!(kind, "net/neoforged/fancymodloader/securejarhandler");
        assert!(path.ends_with(modules));
        let old = "cpw/mods/modlauncher/8.1.3/modlauncher-8.1.3.jar";
        assert_eq!(of(&[old, old]).unwrap().unwrap().0, SHARED_LIBRARIES);
        assert!(of(&[old, "cpw/mods/modlauncher/9.1.3/modlauncher-9.1.3.jar"]).is_err());
        assert!(of(&["org/ow2/asm/asm/9/asm-9.jar"]).unwrap().is_none());
        assert!(
            of(&["net/minecraft/launchwrapper/1.12/launchwrapper-1.12.jar"])
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_image_follows_the_object_layout_of_its_launch() {
        let short = strings(&["-XX:+UseG1GC", "-Xmx32767M", "-XX:MetaspaceSize=64M"]);
        assert!(layout(&short).is_empty());
        let wide = ["-XX:-UseCompressedOops"];
        assert_eq!(layout(&strings(&["-Xmx32768M"])), wide);
        let chosen = ["-XX:+UseZGC", "-XX:ObjectAlignmentInBytes=16"];
        let args = strings(&["-Xmx4096M", chosen[0], "-XX:+ZGenerational", chosen[1]]);
        assert_eq!(layout(&args), chosen);
    }

    #[test]
    fn only_arguments_that_can_change_a_class_identify_a_launch() {
        let of =
            |args: &[&str], folders: &[&str]| arguments(&strings(args), "Main", &strings(folders));
        let folders = ["/n/1", "/game"];
        let first = of(
            &[
                "-Xmx4G",
                "-Djna.tmpdir=/n/1",
                "-Dtarget=/game",
                "-cp",
                "a",
                "Main",
                "--width",
                "9",
            ],
            &folders,
        );
        assert_eq!(
            first,
            of(
                &[
                    "-Xmx2G",
                    "-Xss1M",
                    "-Djna.tmpdir=/n/2",
                    "-Dtarget=/copy",
                    "-Dminecraft.api.env=custom",
                    "-cp",
                    "a",
                    "Main"
                ],
                &["/n/2", "/copy"],
            )
        );
        assert_ne!(
            first,
            of(
                &["-Djna.tmpdir=/n/1", "-Dtarget=/other", "-cp", "a", "Main"],
                &folders
            )
        );
    }
}
