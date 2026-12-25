//! A delivery is the archive of a game without a loader, with the changes that
//! the compiler made. Play only looks whether every file is still the same and
//! puts the archive on the command. The original is always complete. A loader
//! gets the same changes with its [linked](super::linking) classes.

mod build;
mod discover;
mod receipts;

use super::{compiler::Output, libraries::REVALIDATION};
use crate::{
    install::{artifacts::InstalledVersionReceipt, vanilla::NativeUse},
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
    /// The game failed with its delivery, so nothing is prepared for it.
    pub(super) refused: bool,
    changed: bool,
    has_loader: bool,
}

impl Offer {
    pub(super) async fn lookup(
        storage: &Arc<MetadataStore>,
        instance: &Instance,
        installed: &InstalledVersionReceipt,
        root: &Path,
        env: &Environment,
        op: &ManagedLibraryOperation,
    ) -> Option<Self> {
        if !super::compiler::is_present() {
            return None;
        }
        if instance.loader_key != "vanilla" {
            return Some(Self {
                has_loader: true,
                ..Self::default()
            });
        }
        let build = Build::discover(storage, instance, installed, root, env, op).ok()?;
        // The other checks of the same Play may hold every worker for a moment.
        let work = process_physical_work().admit(REVALIDATION).await.ok()?;
        tokio::task::spawn_blocking(move || {
            work.run_inline(|workers| Self::of(build, workers).ok())
        })
        .await
        .ok()?
    }

    fn of(build: Build, workers: &PhysicalWorkParallelism) -> io::Result<Self> {
        if build.failure.get()?.is_some() {
            return Ok(Self {
                refused: true,
                ..Self::default()
            });
        }
        let answer = build.slot.get()?;
        let has_answer = answer.is_some();
        let ready = match answer {
            Some(Answer::Receipt(receipt)) => build.reopen(receipt, workers).ok().map(Arc::new),
            _ => None,
        };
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

    /// Only an original launch looks for its native libraries itself.
    pub(super) fn natives(&self) -> NativeUse {
        if self.ready.is_some() || self.has_loader {
            NativeUse::Optimized
        } else {
            NativeUse::Launch
        }
    }

    /// Why a launch goes on without a delivery.
    pub(super) fn missing(&self) -> &'static str {
        match &self.build {
            None if self.refused => "failed",
            None if self.has_loader => "preparing",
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
    classpath: Vec<String>,
    inputs: Revisions,
    artifact: Output,
}

/// A delivery that fits one command.
pub(crate) struct Selection {
    failure: Slot,
    operation: ManagedLibraryOperation,
    inputs: Revisions,
    artifact: ManagedLibraryFile,
    original: String,
    classpath: usize,
    jvm_args: usize,
    class_path: String,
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
        let mut paths: Vec<&str> = self.classpath.iter().map(String::as_str).collect();
        paths.pop()?;
        if paths.is_empty() {
            return None;
        }
        paths.push(&path);
        let class_path = paths.join(PATH_SEPARATOR);
        let published = op.use_published([self.artifact.name("jar")]).ok()?;
        op.observe_validated(|| {
            unchanged(op, &self.inputs).ok()?;
            Some(Selection {
                failure: self.failure.clone(),
                operation: op.clone(),
                inputs: self.inputs.clone(),
                artifact: self.artifact.open(op, "jar").ok()?,
                original: original.clone(),
                classpath: index,
                jvm_args: args.len(),
                class_path,
                _published: published,
            })
        })
        .ok()?
    }
}

impl Selection {
    /// The game failed with it, so it starts the plain way from now on.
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
    pub(super) is_delivered: bool,
    pub(super) args: Cow<'a, [String]>,
}

/// Called once in the admitted spawn section. Never modify or retry the stock command.
pub(super) fn select<'a>(candidate: Option<&'a Selection>, stock: &'a [String]) -> Execution<'a> {
    planned(candidate.filter(|selection| selection.valid()), stock)
}

/// What `select` runs while its inputs stay unchanged.
pub(super) fn planned<'a>(candidate: Option<&'a Selection>, stock: &'a [String]) -> Execution<'a> {
    let original = Execution {
        is_delivered: false,
        args: Cow::Borrowed(stock),
    };
    let Some(selection) = candidate
        .filter(|s| stock.len() >= s.jvm_args && stock.get(s.classpath) == Some(&s.original))
    else {
        return original;
    };
    let extra = selection.class_path.len();
    if stock.iter().map(String::len).sum::<usize>() + extra > 2 << 20 {
        return original;
    }
    let mut args = stock.to_vec();
    args[selection.classpath].clone_from(&selection.class_path);
    Execution {
        is_delivered: true,
        args: Cow::Owned(args),
    }
}

#[cfg(test)]
mod tests;
