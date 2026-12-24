//! A delivery is one archive of classes that the compiler made for exactly this
//! game and its loader, whatever its mods. Play only looks whether every file is
//! still the same and puts the archive on the command. The original is always
//! complete.

mod build;
mod discover;
mod receipts;

use super::{compiler::Output, libraries::REVALIDATION, mods::ModSet};
use crate::{
    install::artifacts::InstalledVersionReceipt,
    instances::model::{Instance, InstanceId},
    storage::MetadataStore,
};
use axial_minecraft::{
    launch::PATH_SEPARATOR,
    managed_path::{
        ManagedInputRevision, ManagedLibraryFile, ManagedLibraryOperation, PublishedUse,
    },
    rules::Environment,
};
use axial_resource::{PhysicalWorkParallelism, process_physical_work};
use build::Build;
pub(crate) use receipts::MIGRATION;
pub(super) use receipts::{Answer, Slot, forget, forget_unclaimed, needed};
use std::{borrow::Cow, io, path::Path, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    Neoforge,
}

impl Backend {
    fn name(self) -> &'static str {
        match self {
            Self::Vanilla => "vanilla",
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::Neoforge => "neoforge",
        }
    }
}

fn refused() -> io::Error {
    io::Error::other("runtime inputs could not be verified")
}

type Revisions = Arc<[ManagedInputRevision]>;

fn unchanged(op: &ManagedLibraryOperation, inputs: &Revisions) -> io::Result<()> {
    op.observe_validated(|| {
        let mut batch = op.file_batch();
        inputs
            .iter()
            .try_for_each(|input| batch.validate_input(input))
    })?
}

/// What a launch can have. Without a delivery it runs its original classes.
#[derive(Default)]
pub(super) struct Offer {
    pub(super) ready: Option<Arc<Prepared>>,
    /// Makes the delivery that is missing.
    pub(super) build: Option<Box<Build>>,
    /// A game with these mods failed with its delivery, so nothing is prepared for it.
    pub(super) refused: bool,
    /// What it failed with. A private copy of the game can still use it.
    pub(super) spare: Option<Arc<Prepared>>,
    changed: bool,
}

impl Offer {
    pub(super) async fn lookup(
        storage: &Arc<MetadataStore>,
        instance: &Instance,
        mods: Option<ModSet>,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
        op: &ManagedLibraryOperation,
    ) -> Option<Self> {
        if !super::compiler::is_present() {
            return None;
        }
        // Without the mods nobody knows whether they failed with it.
        if mods.is_none() && instance.loader_key != "vanilla" {
            return None;
        }
        let build = Build::discover(storage, instance, mods, installed, root, env, op).ok()?;
        // The other checks of the same Play may hold every worker for a moment.
        let work = process_physical_work().admit(REVALIDATION).await.ok()?;
        tokio::task::spawn_blocking(move || {
            work.run_inline(|workers| Self::of(build, workers).ok())
        })
        .await
        .ok()?
    }

    fn of(build: Build, workers: &PhysicalWorkParallelism) -> io::Result<Self> {
        let answer = build.slot.get()?;
        let has_answer = answer.is_some();
        let ready = match answer {
            Some(Answer::Receipt(receipt)) => build.reopen(receipt, workers).ok().map(Arc::new),
            _ => None,
        };
        if build.failure.get()?.is_some() {
            return Ok(Self {
                refused: true,
                spare: ready,
                ..Self::default()
            });
        }
        if ready.is_some() {
            return Ok(Self {
                ready,
                ..Self::default()
            });
        }
        Ok(Self {
            build: Some(Box::new(build)),
            changed: has_answer,
            ..Self::default()
        })
    }

    /// Why a launch goes on without a delivery.
    pub(super) fn missing(&self) -> &'static str {
        match &self.build {
            None if self.refused => "failed",
            None => "incompatible",
            Some(_) if self.changed => "changed",
            Some(_) => "preparing",
        }
    }
}

/// A finished delivery. It holds no file open, so Play admits each one again.
pub(crate) struct Prepared {
    slot: Slot,
    failure: Slot,
    backend: Backend,
    classpath: Vec<String>,
    inputs: Revisions,
    artifact: Output,
}

/// A delivery that fits one command.
pub(crate) struct Selection {
    failure: Slot,
    backend: Backend,
    operation: ManagedLibraryOperation,
    inputs: Revisions,
    artifact: ManagedLibraryFile,
    original: String,
    classpath: usize,
    jvm_args: usize,
    class_path: String,
    properties: Vec<String>,
    /// The game reads this file for as long as it runs.
    _published: PublishedUse,
}

impl Prepared {
    /// Keeps the files of this delivery for as long as the instance uses it.
    pub(super) fn claim(&self, instance: &InstanceId) -> io::Result<()> {
        self.slot.claim(instance)
    }

    pub(super) fn admit(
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
        if !original
            .split(PATH_SEPARATOR)
            .eq(self.classpath.iter().map(String::as_str))
        {
            return None;
        }
        let path = self.artifact.path(root, "jar").ok()?;
        if path.contains(PATH_SEPARATOR) || path.contains(['\n', '\r', '"']) || path.contains("${")
        {
            return None;
        }
        let mut properties = Vec::new();
        let mut paths: Vec<&str> = self.classpath.iter().map(String::as_str).collect();
        match self.backend {
            Backend::Vanilla => {
                paths.pop()?;
                if paths.is_empty() {
                    return None;
                }
                paths.push(&path);
            }
            Backend::Fabric => properties.push(format!("-Dfabric.addMods={path}")),
            Backend::Quilt => properties.push(format!("-Dloader.addMods={path}")),
            Backend::Forge | Backend::Neoforge => paths.push(&path),
        }
        let class_path = paths.join(PATH_SEPARATOR);
        let published = op.use_published([self.artifact.name("jar")]).ok()?;
        op.observe_validated(|| {
            unchanged(op, &self.inputs).ok()?;
            Some(Selection {
                failure: self.failure.clone(),
                backend: self.backend,
                operation: op.clone(),
                inputs: self.inputs.clone(),
                artifact: self.artifact.open(op, "jar").ok()?,
                original: original.clone(),
                classpath: index,
                jvm_args: args.len(),
                class_path,
                properties,
                _published: published,
            })
        })
        .ok()?
    }
}

impl Selection {
    pub(super) fn vanilla(&self) -> bool {
        self.backend == Backend::Vanilla
    }

    pub(super) fn with_properties(mut self, properties: Vec<String>) -> Self {
        self.properties.extend(properties);
        self
    }

    /// The game failed with it, so it starts the plain way until its mods change.
    pub(super) fn refuse(&self) -> io::Result<()> {
        self.failure.put(Answer::No)
    }

    fn valid(&self) -> bool {
        self.operation
            .observe_validated(|| {
                unchanged(&self.operation, &self.inputs).is_ok()
                    && self.artifact.revalidate().is_ok()
            })
            .unwrap_or(false)
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Execution<'a> {
    pub(super) backend: &'static str,
    pub(super) args: Cow<'a, [String]>,
}

/// Called once in the admitted spawn section. Never modify or retry the stock command.
pub(super) fn select<'a>(candidate: Option<&'a Selection>, stock: &'a [String]) -> Execution<'a> {
    planned(candidate.filter(|selection| selection.valid()), stock)
}

/// What `select` runs while its inputs stay unchanged.
pub(super) fn planned<'a>(candidate: Option<&'a Selection>, stock: &'a [String]) -> Execution<'a> {
    let original = Execution {
        backend: "original",
        args: Cow::Borrowed(stock),
    };
    let Some(selection) = candidate
        .filter(|s| stock.len() >= s.jvm_args && stock.get(s.classpath) == Some(&s.original))
    else {
        return original;
    };
    let extra = selection.properties.iter().map(String::len).sum::<usize>()
        + selection
            .class_path
            .len()
            .saturating_sub(selection.original.len());
    if stock.len() + selection.properties.len() > 16_384
        || stock.iter().map(String::len).sum::<usize>() + extra > 2 << 20
    {
        return original;
    }
    let mut args = stock.to_vec();
    args[selection.classpath].clone_from(&selection.class_path);
    args.splice(0..0, selection.properties.iter().cloned());
    Execution {
        backend: selection.backend.name(),
        args: Cow::Owned(args),
    }
}

#[cfg(test)]
mod tests;
