//! Optional delivery. Preparation returns a content pin, never a command or a
//! cache-controlled instruction to execute. The original plan is always complete.

use axial_minecraft::{
    launch::java_path_argument,
    managed_path::{ManagedLibraryFile, ManagedLibraryOperation},
    portable_path::PortableRelativePath,
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

mod compiler;
pub mod preparation;
pub use compiler::Build;

const MAX_JAR: u64 = 96 << 20;
const MAX_RECORD: u64 = 4 << 20;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Backend {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    Neoforge,
}

impl Backend {
    fn key(self) -> &'static str {
        match self {
            Self::Vanilla => "vanilla",
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::Neoforge => "neoforge",
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Input {
    path: PathBuf,
    sha256: String,
}

fn refused() -> io::Error {
    io::Error::other("runtime inputs could not be verified")
}

impl Input {
    fn relative(&self, root: &Path) -> io::Result<PortableRelativePath> {
        let path = self.path.strip_prefix(root).map_err(|_| refused())?;
        PortableRelativePath::from_path(path).map_err(|_| refused())
    }

    fn open(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        limit: u64,
    ) -> io::Result<ManagedLibraryFile> {
        let relative = self.relative(root)?;
        let file = op.observe_file(&relative)?.ok_or_else(refused)?;
        if hex::encode(file.sha256_bounded(limit)?) != self.sha256 {
            return Err(refused());
        }
        Ok(file)
    }
}

type Revisions = Arc<[(PortableRelativePath, axial_fs::FileRevisionObservation)]>;

fn unchanged(op: &ManagedLibraryOperation, inputs: &Revisions) -> io::Result<()> {
    op.file_batch()
        .validate_revisions(inputs.iter().map(|(path, revision)| (path, revision)))
}

/// No generation lease is held between preparation and Play. Admission reacquires
/// each exact input from the selected library, including the compiler and maps.
pub struct Prepared {
    version: String,
    backend: Backend,
    java: u32,
    classpath: Vec<String>,
    inputs: Revisions,
    cache: bool,
    record: Input,
    artifact: Input,
}

pub struct Selection {
    backend: Backend,
    operation: ManagedLibraryOperation,
    inputs: Revisions,
    record: ManagedLibraryFile,
    artifact: ManagedLibraryFile,
    snapshot: Option<[u8; 20]>,
    digest: [u8; 32],
    original: String,
    classpath: usize,
    value: String,
}

impl Prepared {
    pub fn receipt(&self) -> &str {
        &self.record.sha256
    }

    pub fn admit(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        args: &[String],
    ) -> Option<Selection> {
        op.validate_read_projection(root).ok()?;
        let mut classpaths = args
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s.as_str(), "-cp" | "-classpath" | "--class-path"));
        let index = classpaths.next()?.0 + 1;
        if classpaths.next().is_some()
            || args.iter().any(|arg| {
                arg.starts_with('@')
                    || arg.starts_with("--class-path=")
                    || arg.starts_with("-javaagent:")
                    || arg.starts_with("-Dfabric.addMods")
                    || arg.starts_with("-Dloader.addMods")
            })
        {
            return None;
        }
        let original = args.get(index)?;
        let separator = if cfg!(windows) { ';' } else { ':' };
        if !original
            .split(separator)
            .eq(self.classpath.iter().map(String::as_str))
        {
            return None;
        }
        let path = java_path_argument(&self.artifact.path).ok()?;
        if path.contains([separator, '\n', '\r', '"']) || path.contains("${") {
            return None;
        }
        let value = match self.backend {
            Backend::Vanilla => {
                let (prefix, _) = original.rsplit_once(separator)?;
                format!("{prefix}{separator}{path}")
            }
            Backend::Fabric => format!("-Dfabric.addMods={path}"),
            Backend::Quilt => format!("-Dloader.addMods={path}"),
            Backend::Forge | Backend::Neoforge => format!("{original}{separator}{path}"),
        };
        unchanged(op, &self.inputs).ok()?;
        Some(Selection {
            backend: self.backend,
            operation: op.clone(),
            inputs: self.inputs.clone(),
            original: original.clone(),
            snapshot: if self.cache {
                Some(
                    hex::decode(self.record.sha256.get(..40)?)
                        .ok()?
                        .try_into()
                        .ok()?,
                )
            } else {
                None
            },
            record: self.record.open(op, root, MAX_RECORD).ok()?,
            artifact: self.artifact.open(op, root, MAX_JAR).ok()?,
            digest: hex::decode(&self.artifact.sha256).ok()?.try_into().ok()?,
            classpath: index,
            value,
        })
    }

    pub fn matches(&self, enabled: bool, loader: &str, version: &str, major: u32) -> bool {
        enabled && loader == self.backend.key() && self.version == version && self.java == major
    }
}

impl Selection {
    fn valid(&self) -> bool {
        unchanged(&self.operation, &self.inputs).is_ok()
            && self.record.revalidate().is_ok()
            && self
                .artifact
                .sha256_bounded(MAX_JAR)
                .is_ok_and(|hash| hash == self.digest)
    }
}

/// Called once in the admitted spawn section. Never modify or retry the stock command.
pub fn select<'a>(
    candidate: Option<&Selection>,
    stock: &'a [String],
) -> (&'static str, Cow<'a, [String]>) {
    let Some(selection) =
        candidate.filter(|s| stock.get(s.classpath) == Some(&s.original) && s.valid())
    else {
        return ("original", Cow::Borrowed(stock));
    };
    let add_property = matches!(selection.backend, Backend::Fabric | Backend::Quilt);
    let extra = selection.value.len().saturating_sub(if add_property {
        0
    } else {
        selection.original.len()
    });
    if stock.len() + usize::from(add_property) > 16_384
        || stock.iter().map(String::len).sum::<usize>() + extra > 2 << 20
    {
        return ("original", Cow::Borrowed(stock));
    }
    let mut args = stock.to_vec();
    match selection.backend {
        Backend::Fabric | Backend::Quilt => args.insert(0, selection.value.clone()),
        _ => args[selection.classpath] = selection.value.clone(),
    }
    (selection.backend.key(), Cow::Owned(args))
}
