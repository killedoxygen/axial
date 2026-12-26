//! Azul Zulu 8, the Java 8 on every computer. Mojang's own is older than the update that some
//! games need, and does not exist for Apple Silicon. The compiler of this one also survives
//! native methods with many arguments, which stop the one in Corretto 8.

use super::manifest::{MAX_FILE, RuntimeList};
use crate::files::GameFolder;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

pub(super) const COMPONENT: &str = "jre-legacy";

pub(super) struct Archive {
    pub url: String,
    pub size: u64,
    pub sha256: &'static str,
}

/// The archive for this computer.
pub(super) fn archive() -> Option<Archive> {
    let package = package(std::env::consts::OS, std::env::consts::ARCH)?;
    Some(Archive {
        url: format!("{RELEASE}{}", package.file),
        size: package.size,
        sha256: package.sha256,
    })
}

/// One build of [`RELEASE`] with its exact size and hash, so that no service decides which
/// Java a player gets.
#[derive(Clone, Copy)]
struct Package {
    file: &'static str,
    size: u64,
    sha256: &'static str,
}

const RELEASE: &str = "https://cdn.azul.com/zulu/bin/zulu8.98.0.201-ca-jre8.0.514-";

/// Windows on Arm translates the x64 build; Azul has no Java 8 for it.
fn package(os: &str, arch: &str) -> Option<Package> {
    let (file, size, sha256) = match (os, arch) {
        ("macos", "aarch64") => (
            "macosx_aarch64.tar.gz",
            40_179_331,
            "1731820c55382fdf2cc49e99b90817b98035e3936f8a785670263820e0ea3fa3",
        ),
        ("macos", "x86_64") => (
            "macosx_x64.tar.gz",
            40_812_758,
            "f5dd49108904aa8735646156404c64b69428c5e4859664af15399f90b9362613",
        ),
        ("linux", "x86_64") => (
            "linux_x64.tar.gz",
            41_989_981,
            "44f6fcb843c544c0537fdfbc0a065ce563198e2e911c12babb740e5555a9c54a",
        ),
        ("linux", "aarch64") => (
            "linux_aarch64.tar.gz",
            42_140_371,
            "6741542fe97079f9ccc030f018cd0c8f8a0af681507ea9821c28dfd83064c1aa",
        ),
        ("windows", "x86_64" | "aarch64") => (
            "win_x64.zip",
            40_170_253,
            "680069ab8e2f2a69f505314942d4e018f5a32161b96ba0281f473248512cf32d",
        ),
        ("windows", "x86") => (
            "win_i686.zip",
            38_401_982,
            "ee98339ce75ba1f7c02d1cfc389c8e79b326e9dfdcd430ec16e6771ce72bddbe",
        ),
        _ => return None,
    };
    Some(Package { file, size, sha256 })
}

impl Archive {
    /// Writes the files of an archive whose hash was right.
    pub fn unpack(&self, archive: &Path, folder: &GameFolder) -> io::Result<RuntimeList> {
        let archive = BufReader::new(File::open(archive)?);
        let mut list = RuntimeList::default();
        let mut add = |path: &str, from: &mut dyn Read, is_program: bool| {
            let mut bytes = Vec::new();
            if from.take(MAX_FILE + 1).read_to_end(&mut bytes)? as u64 > MAX_FILE {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            folder.put(path, &bytes, is_program)?;
            list.add_file(path, &bytes, is_program, &self.url);
            io::Result::Ok(())
        };
        if self.url.ends_with(".zip") {
            let mut zip = zip::ZipArchive::new(archive).map_err(io::Error::other)?;
            for index in 0..zip.len() {
                let mut entry = zip.by_index(index).map_err(io::Error::other)?;
                let name = entry.name().map_err(io::Error::other)?.replace('\\', "/");
                if let Some(path) = place(&name).filter(|_| entry.is_file()) {
                    let is_program = entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
                    add(&path, &mut entry, is_program)?;
                }
            }
            return Ok(list);
        }
        let mut links = Vec::new();
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for entry in tar.entries()? {
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            let Some(path) = place(&entry.path()?.to_string_lossy()) else {
                continue;
            };
            if kind.is_file() {
                let is_program = entry.header().mode()? & 0o111 != 0;
                add(&path, &mut entry, is_program)?;
            } else if let Some(target) = entry.link_name()?.filter(|_| kind.is_symlink()) {
                links.push((path, target.to_string_lossy().into_owned()));
            }
        }
        for (path, target) in links {
            list.add_link(&path, target);
        }
        Ok(list)
    }
}

/// Where a file of the archive goes. All of them are in one folder, which has no use here.
fn place(name: &str) -> Option<String> {
    let (_, path) = name.trim_end_matches('/').split_once('/')?;
    let bundle = if cfg!(target_os = "macos") {
        "jre.bundle/"
    } else {
        ""
    };
    Some(format!("{bundle}{path}"))
}
