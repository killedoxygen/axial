//! Optional delivery. Preparation returns a content pin, never a command or a
//! cache-controlled instruction to execute. The original plan is always complete.

use axial_fs::FileRevisionObservation;
use axial_minecraft::{
    launch::java_path_argument,
    managed_path::{ManagedInputRevision, ManagedLibraryFile, ManagedLibraryOperation},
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
pub(crate) use compiler::enrollment;
use enrollment::ModSet;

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

    fn reopen(
        &self,
        op: &ManagedLibraryOperation,
        root: &Path,
        expected: &FileRevisionObservation,
    ) -> Option<ManagedLibraryFile> {
        let file = op.observe_file(&self.relative(root).ok()?).ok()??;
        (file.revision_observation() == *expected).then_some(file)
    }
}

type Revisions = Arc<[ManagedInputRevision]>;

// Keep sibling checks together and borrow only idle foreground workers.
// Each range closes its own validation window before returning evidence.
fn inspect<T: Send>(
    op: &ManagedLibraryOperation,
    len: usize,
    job: impl Fn(std::ops::Range<usize>) -> io::Result<T> + Sync,
) -> io::Result<Vec<T>> {
    #[cfg(test)]
    let owner = axial_resource::PhysicalWorkOwner::isolated_for_test();
    #[cfg(not(test))]
    let owner = axial_resource::process_physical_work();
    owner
        .try_run_inline_parallel(super::libraries::REVALIDATION, |workers| {
            workers
                .run_ranges(len, len.div_ceil(12).min(6), |range| {
                    op.observe_validated(|| job(range))?
                })
                .into_iter()
                .collect()
        })
        .map_err(|_| refused())?
}

fn unchanged(op: &ManagedLibraryOperation, inputs: &Revisions) -> io::Result<()> {
    op.observe_validated(|| {
        let mut batch = op.file_batch();
        inputs
            .iter()
            .try_for_each(|input| batch.validate_input(input))
    })?
}

/// No generation lease is held between preparation and Play. Admission reacquires
/// each exact input from the selected library, including the compiler and maps.
pub struct Prepared {
    mods: Option<ModSet>,
    version: String,
    backend: Backend,
    java: u32,
    classpath: Vec<String>,
    inputs: Revisions,
    cache: bool,
    record: Input,
    artifact: Input,
    record_revision: FileRevisionObservation,
    artifact_revision: FileRevisionObservation,
}

pub struct Selection {
    mods: Option<ModSet>,
    backend: Backend,
    operation: ManagedLibraryOperation,
    inputs: Revisions,
    record: ManagedLibraryFile,
    artifact: ManagedLibraryFile,
    snapshot: Option<[u8; 20]>,
    original: String,
    classpath: usize,
    value: String,
    properties: Vec<String>,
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
        op.observe_validated(|| {
            unchanged(op, &self.inputs).ok()?;
            Some(Selection {
                mods: self.mods.clone(),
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
                record: self.record.reopen(op, root, &self.record_revision)?,
                artifact: self.artifact.reopen(op, root, &self.artifact_revision)?,
                classpath: index,
                value,
                properties: Vec::new(),
            })
        })
        .ok()?
    }

    pub fn matches(&self, enabled: bool, loader: &str, version: &str, major: u32) -> bool {
        enabled && loader == self.backend.key() && self.version == version && self.java == major
    }
}

impl Selection {
    pub(super) fn with_properties(mut self, properties: Vec<String>) -> Self {
        self.properties = properties;
        self
    }

    fn valid(&self) -> bool {
        self.mods.as_ref().is_none_or(ModSet::valid)
            && self
                .operation
                .observe_validated(|| {
                    unchanged(&self.operation, &self.inputs).is_ok()
                        && self.record.revalidate().is_ok()
                        && self.artifact.revalidate().is_ok()
                })
                .unwrap_or(false)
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
    if stock.len() + usize::from(add_property) + selection.properties.len() > 16_384
        || stock.iter().map(String::len).sum::<usize>()
            + extra
            + selection.properties.iter().map(String::len).sum::<usize>()
            > 2 << 20
    {
        return ("original", Cow::Borrowed(stock));
    }
    let mut args = stock.to_vec();
    match selection.backend {
        Backend::Fabric | Backend::Quilt => args.insert(0, selection.value.clone()),
        _ => args[selection.classpath] = selection.value.clone(),
    }
    args.splice(0..0, selection.properties.iter().cloned());
    (selection.backend.key(), Cow::Owned(args))
}
