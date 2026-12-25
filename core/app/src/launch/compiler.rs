//! The compiler that Axial carries, and what Axial keeps of its output.

use super::mods::ModSet;
use crate::install::artifacts::InstalledVersionReceipt;
use axial_minecraft::{
    launch::java_path_argument,
    managed_path::{ManagedLibraryFile, ManagedLibraryOperation},
    portable_path::PortableRelativePath,
    process,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io, path::Path};
use tokio::process::Command;

pub(super) const JAR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compiler.jar"));
const DIGEST: &str = include_str!("../../../../runtime/compiler.sha256");

/// Ordinary development builds carry none.
pub(super) fn is_present() -> bool {
    !JAR.is_empty()
}

pub(super) fn digest() -> &'static str {
    DIGEST.trim()
}

/// Puts the compiler, and the entry point that it carries, where Java finds them.
pub(super) fn publish(op: &ManagedLibraryOperation) -> io::Result<()> {
    op.publish_compiled(JAR, "jar")?;
    super::start::publish(op)
}

/// Where `publish` left the compiler.
pub(super) fn path(library: &Path) -> io::Result<String> {
    java_path(&library.join("compiled").join(format!("{}.jar", digest())))
}

/// The compiler, still without what it has to do.
pub(super) fn command(
    java: &Path,
    library: &Path,
    memory_mb: u64,
    properties: &[String],
) -> io::Result<Command> {
    let mut command = process::java(java);
    command
        .arg(format!("-Xmx{memory_mb}m"))
        .args(properties)
        .arg("-jar")
        .arg(path(library)?);
    Ok(command)
}

/// The archive that the compiler printed behind its length and its digest.
pub(super) fn printed(frame: &[u8]) -> io::Result<&[u8]> {
    let split = || {
        let (size, rest) = frame.split_first_chunk::<4>()?;
        let (sha256, jar) = rest.split_first_chunk::<32>()?;
        let whole =
            jar.len() == u32::from_be_bytes(*size) as usize && Sha256::digest(jar)[..] == *sha256;
        whole.then_some(jar)
    };
    split().ok_or_else(|| io::Error::other("the compiler printed no whole archive"))
}

/// Java cannot use every path that this system can open.
pub(super) fn java_path(path: &Path) -> io::Result<String> {
    java_path_argument(path).map_err(io::Error::other)
}

/// The folder of the Java that this program belongs to.
pub(super) fn java_home(program: &Path) -> io::Result<String> {
    let home = program.parent().and_then(Path::parent);
    java_path(home.ok_or(io::ErrorKind::NotFound)?)
}

/// Begins the key of a result that this compiler makes for exactly these files.
pub(super) fn key(
    result: &str,
    installed: &InstalledVersionReceipt,
    mods: Option<&ModSet>,
) -> Sha256 {
    let mut key = Sha256::new();
    for part in [result, digest(), &installed.version().id] {
        key.update(part);
        key.update([0]);
    }
    key.update(installed.code_digest());
    key.update(mods.map_or([0; 32], ModSet::digest));
    key
}

/// A published file, named by its digest.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Output {
    pub(super) sha256: String,
    pub(super) size: u64,
    /// The file as Axial published it. Any other one was written by someone else.
    pub(super) revision: String,
}

impl Output {
    pub(super) fn of(sha256: String, file: &ManagedLibraryFile) -> io::Result<Self> {
        Ok(Self {
            sha256,
            size: file.size(),
            revision: revision(file)?,
        })
    }

    pub(super) fn name(&self, extension: &str) -> String {
        format!("{}.{extension}", self.sha256)
    }

    pub(super) fn open(
        &self,
        op: &ManagedLibraryOperation,
        extension: &str,
    ) -> io::Result<ManagedLibraryFile> {
        let file = open(op, &self.name(extension))?.ok_or(io::ErrorKind::NotFound)?;
        if revision(&file)? != self.revision {
            return Err(io::Error::other("a published file changed"));
        }
        Ok(file)
    }

    pub(super) fn path(&self, library: &Path, extension: &str) -> io::Result<String> {
        java_path(&library.join("compiled").join(self.name(extension)))
    }
}

pub(super) fn open(
    op: &ManagedLibraryOperation,
    name: &str,
) -> io::Result<Option<ManagedLibraryFile>> {
    let path = PortableRelativePath::new_exact(&format!("compiled/{name}"))
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    op.observe_file(&path)
}

/// Names this exact file. Equal bytes in another file have another name.
pub(super) fn revision(file: &ManagedLibraryFile) -> io::Result<String> {
    file.revision_observation().witness().map(hex::encode)
}
