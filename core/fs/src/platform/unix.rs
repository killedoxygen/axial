#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod installation;

use super::*;
use rustix::fs::{self as rfs, AtFlags, Dir, FileType, Mode, OFlags};
use std::ffi::CStr;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Component, PathBuf};
use std::sync::{Arc, RwLock};
#[cfg(test)]
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

pub(crate) type DirectoryHandle = OwnedFd;

pub(crate) fn available_bytes(handle: &impl std::os::fd::AsFd) -> Option<u64> {
    let disk = rfs::fstatvfs(handle).ok()?;
    disk.f_bavail.checked_mul(disk.f_frsize)
}

pub(crate) struct FileCleanupHandle(File);

pub(crate) struct DirectoryCleanupHandle(DirectoryHandle);

pub(crate) struct RootGuard {
    handle: DirectoryHandle,
    pub(crate) identity: Identity,
    bindings: Vec<RootBinding>,
}

struct RootBinding {
    parent: DirectoryHandle,
    name: OsString,
    identity: Identity,
    exact_name: bool,
    exact_revision: Arc<RwLock<Option<DirectoryStamp>>>,
}

pub(crate) struct ProcessImageAncestry {
    image: OwnedFd,
    identity: Identity,
    bindings: Vec<ProcessImageBinding>,
}

struct ProcessImageBinding {
    parent: DirectoryHandle,
    name: OsString,
    identity: Identity,
    kind: EntryKind,
}

pub(crate) struct AbsoluteDirectoryGuard {
    handle: DirectoryHandle,
    identity: Identity,
    bindings: Vec<AbsoluteDirectoryBinding>,
}

struct AbsoluteDirectoryBinding {
    parent: DirectoryHandle,
    name: OsString,
    identity: Identity,
    exact_name: bool,
    exact_revision: Arc<RwLock<Option<DirectoryStamp>>>,
}

pub(crate) struct LeaseHandle {
    handle: File,
    process: u32,
    identity: Identity,
    root: RootGuard,
    name: OsString,
    name_class_revision: RwLock<Option<DirectoryStamp>>,
}

impl Drop for LeaseHandle {
    fn drop(&mut self) {
        // A copy in a forked child must not unlock the parent.
        if self.process == std::process::id() {
            let _ = unsafe { libc::flock(self.handle.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) struct Identity {
    pub(crate) device: rfs::Dev,
    inode: u64,
}

pub(crate) fn identity_witness(identity: Identity) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"axial-fs-unix-identity-v1");
    digest.update((identity.device as u64).to_le_bytes());
    digest.update(identity.inode.to_le_bytes());
    digest.finalize().into()
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct FileStamp {
    modified_seconds: i64,
    modified_nanos: i64,
    changed_seconds: i64,
    changed_nanos: i64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct DirectoryStamp {
    modified_seconds: i64,
    modified_nanos: i64,
    changed_seconds: i64,
    changed_nanos: i64,
}

pub(crate) fn leaf_names_equal_native(_first: &OsStr, _second: &OsStr) -> bool {
    false
}

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn process_image_flags() -> OFlags {
    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
const EXACT_DIRECTORY_BINDING_VALIDATION_ATTEMPTS: usize = 4;
const LEASE_NAME_CLASS_VALIDATION_ATTEMPTS: usize = 4;

#[cfg(test)]
type ExactDirectoryBindingTestHook = Box<dyn FnMut(&OsStr)>;

#[cfg(test)]
thread_local! {
    static EXACT_DIRECTORY_BINDING_TEST_HOOK: RefCell<Option<ExactDirectoryBindingTestHook>> =
        RefCell::new(None);
}

#[cfg(test)]
pub(crate) struct ExactDirectoryBindingTestHookGuard {
    thread: std::thread::ThreadId,
    _not_send: std::marker::PhantomData<Rc<()>>,
}

#[cfg(test)]
impl Drop for ExactDirectoryBindingTestHookGuard {
    fn drop(&mut self) {
        assert_eq!(
            self.thread,
            std::thread::current().id(),
            "exact-binding test hook guard changed threads"
        );
        EXACT_DIRECTORY_BINDING_TEST_HOOK.with(|slot| {
            slot.replace(None);
        });
    }
}

#[cfg(test)]
pub(crate) fn install_exact_directory_binding_test_hook(
    hook: ExactDirectoryBindingTestHook,
) -> ExactDirectoryBindingTestHookGuard {
    EXACT_DIRECTORY_BINDING_TEST_HOOK.with(|slot| {
        assert!(
            slot.borrow().is_none(),
            "exact-binding test hook is already installed"
        );
        slot.replace(Some(hook));
    });
    ExactDirectoryBindingTestHookGuard {
        thread: std::thread::current().id(),
        _not_send: std::marker::PhantomData,
    }
}

#[cfg(test)]
fn run_exact_directory_binding_test_hook(name: &OsStr) {
    EXACT_DIRECTORY_BINDING_TEST_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(name);
        }
    });
}

#[cfg(test)]
thread_local! {
    static PUBLICATION_DIRECTORY_SYNC_TEST_OUTCOMES:
        RefCell<Option<VecDeque<Result<(), io::ErrorKind>>>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct PublicationDirectorySyncTestGuard {
    thread: std::thread::ThreadId,
    _not_send: std::marker::PhantomData<Rc<()>>,
}

#[cfg(test)]
impl Drop for PublicationDirectorySyncTestGuard {
    fn drop(&mut self) {
        assert_eq!(
            self.thread,
            std::thread::current().id(),
            "publication-directory-sync test guard changed threads"
        );
        PUBLICATION_DIRECTORY_SYNC_TEST_OUTCOMES.with(|slot| {
            slot.replace(None);
        });
    }
}

#[cfg(test)]
pub(crate) fn install_publication_directory_sync_test_outcomes(
    outcomes: impl IntoIterator<Item = Result<(), io::ErrorKind>>,
) -> PublicationDirectorySyncTestGuard {
    PUBLICATION_DIRECTORY_SYNC_TEST_OUTCOMES.with(|slot| {
        assert!(
            slot.borrow().is_none(),
            "publication-directory-sync test outcomes are already installed"
        );
        slot.replace(Some(outcomes.into_iter().collect()));
    });
    PublicationDirectorySyncTestGuard {
        thread: std::thread::current().id(),
        _not_send: std::marker::PhantomData,
    }
}

#[cfg(test)]
fn publication_directory_sync_test_outcome() -> Option<Result<(), io::ErrorKind>> {
    PUBLICATION_DIRECTORY_SYNC_TEST_OUTCOMES
        .with(|slot| slot.borrow_mut().as_mut().and_then(VecDeque::pop_front))
}

fn identity_from_stat(stat: rfs::Stat) -> Identity {
    Identity {
        device: stat.st_dev,
        inode: stat.st_ino,
    }
}

pub(crate) fn capture_process_image_ancestry(path: &Path) -> io::Result<ProcessImageAncestry> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "current executable path is not absolute",
        ));
    }
    let names = absolute_normal_components(path)?;
    let (image_name, directory_names) = names
        .split_last()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "executable has no leaf"))?;
    let mut current = rfs::open("/", directory_flags(), Mode::empty())?;
    let mut bindings = Vec::new();
    for name in directory_names {
        let child = rfs::openat(&current, name, directory_flags(), Mode::empty())?;
        let identity = directory_identity(&child)?;
        bindings.push(ProcessImageBinding {
            parent: current,
            name: name.clone(),
            identity,
            kind: EntryKind::Directory,
        });
        current = child;
    }
    let image = rfs::openat(&current, image_name, process_image_flags(), Mode::empty())?;
    let identity = process_image_identity(&image)?;
    bindings.push(ProcessImageBinding {
        parent: current,
        name: image_name.clone(),
        identity,
        kind: EntryKind::File,
    });
    let ancestry = ProcessImageAncestry {
        image,
        identity,
        bindings,
    };
    validate_process_image_ancestry(&ancestry)?;
    Ok(ancestry)
}

fn validate_process_image_ancestry(ancestry: &ProcessImageAncestry) -> io::Result<()> {
    if process_image_identity(&ancestry.image)? != ancestry.identity {
        return Err(binding_changed("process image changed identity"));
    }
    for binding in &ancestry.bindings {
        let expected_kind = binding.kind;
        match entry_observation(&binding.parent, &binding.name)? {
            Some((kind, identity)) if kind == expected_kind && identity == binding.identity => {}
            _ => return Err(binding_changed("process image ancestry changed binding")),
        }
    }
    Ok(())
}

fn process_image_identity(image: &OwnedFd) -> io::Result<Identity> {
    let stat = rfs::fstat(image)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "process image is not a regular file",
        ));
    }
    Ok(identity_from_stat(stat))
}

pub(crate) fn open_absolute_directory_guard(path: &Path) -> io::Result<AbsoluteDirectoryGuard> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "external directory is not absolute",
        ));
    }
    let names = absolute_normal_components(path)?;
    let mut current = rfs::open("/", directory_flags(), Mode::empty())?;
    let mut bindings = Vec::new();
    for name in names {
        let child = rfs::openat(&current, &name, directory_flags(), Mode::empty())?;
        let identity = directory_identity(&child)?;
        bindings.push(AbsoluteDirectoryBinding {
            parent: current,
            name,
            identity,
            exact_name: true,
            exact_revision: Arc::new(RwLock::new(None)),
        });
        current = child;
    }
    let identity = directory_identity(&current)?;
    let guard = AbsoluteDirectoryGuard {
        handle: current,
        identity,
        bindings,
    };
    validate_absolute_directory_guard(&guard)?;
    Ok(guard)
}

pub(crate) fn absolute_directory_handle(guard: &AbsoluteDirectoryGuard) -> &DirectoryHandle {
    &guard.handle
}

pub(crate) fn absolute_directory_identity(guard: &AbsoluteDirectoryGuard) -> Identity {
    guard.identity
}

pub(crate) fn absolute_directory_has_ancestor(
    guard: &AbsoluteDirectoryGuard,
    ancestor: Identity,
) -> bool {
    guard.identity == ancestor
        || guard
            .bindings
            .iter()
            .any(|binding| binding.identity == ancestor)
}

pub(crate) fn validate_absolute_directory_guard(
    guard: &AbsoluteDirectoryGuard,
) -> io::Result<Identity> {
    let identity = directory_identity(&guard.handle)?;
    if identity != guard.identity {
        return Err(binding_changed("external directory changed identity"));
    }
    for binding in &guard.bindings {
        let state = if binding.exact_name {
            exact_directory_binding_state(
                &binding.parent,
                &binding.name,
                binding.identity,
                &binding.exact_revision,
            )?
        } else {
            directory_binding_state(&binding.parent, &binding.name, binding.identity)?
        };
        if state != BindingState::Exact {
            return Err(binding_changed(
                "external directory ancestry changed binding",
            ));
        }
    }
    Ok(identity)
}

fn absolute_normal_components(path: &Path) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => names.push(name.to_os_string()),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "absolute path contains an unsupported component",
                ));
            }
        }
    }
    Ok(names)
}

pub(crate) fn open_or_create_root(path: &Path) -> io::Result<RootGuard> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "application root is not absolute",
        ));
    }
    let names = absolute_normal_components(path)?;
    let mut current = rfs::open("/", directory_flags(), Mode::empty())?;
    let mut bindings = Vec::new();
    for name in names {
        let child = match rfs::openat(&current, &name, directory_flags(), Mode::empty()) {
            Ok(child) => child,
            Err(rustix::io::Errno::NOENT) => create_root_directory(&current, &name)?,
            Err(error) => return Err(error.into()),
        };
        let identity = directory_identity(&child)?;
        bindings.push(RootBinding {
            parent: current,
            name,
            identity,
            exact_name: false,
            exact_revision: Arc::new(RwLock::new(None)),
        });
        current = child;
    }
    let Some(binding) = bindings.last() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "application root cannot be the filesystem root",
        ));
    };
    let guard = RootGuard {
        handle: current,
        identity: binding.identity,
        bindings,
    };
    validate_root(&guard)?;
    Ok(guard)
}

/// Only gives the directory its name once it is open, so that the handle can't
/// belong to one that somebody else put there.
fn create_root_directory(
    parent: &DirectoryHandle,
    target_name: &OsStr,
) -> io::Result<DirectoryHandle> {
    for _ in 0..32 {
        let name = crate::random_leaf(".axial-root-create-").0;
        match rfs::mkdirat(parent, &name, Mode::from_bits_truncate(0o700)) {
            Ok(()) => {
                let child = rfs::openat(parent, &name, directory_flags(), Mode::empty())?;
                rfs::renameat_with(
                    parent,
                    &name,
                    parent,
                    target_name,
                    rfs::RenameFlags::NOREPLACE,
                )?;
                return Ok(child);
            }
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not reserve a temporary root directory",
    ))
}

pub(crate) fn clone_directory_handle(directory: &DirectoryHandle) -> io::Result<DirectoryHandle> {
    Ok(rfs::openat(
        directory,
        ".",
        directory_flags(),
        Mode::empty(),
    )?)
}

fn retained_directory_is_removed(child: &DirectoryHandle, expected: Identity) -> io::Result<bool> {
    let stat = rfs::fstat(child)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory
        || identity_from_stat(stat) != expected
    {
        return Err(binding_changed("retained directory changed identity"));
    }
    #[cfg(target_os = "linux")]
    return Ok(stat.st_nlink == 0);
    // After rmdir, Darwin keeps a link count of two and an old F_GETPATH.
    #[cfg(target_os = "macos")]
    return Ok(retained_directory_path_identity(child)? != Some(expected));
}

#[cfg(target_os = "macos")]
fn retained_directory_path_identity(child: &DirectoryHandle) -> io::Result<Option<Identity>> {
    let mut path = [0_u8; libc::PATH_MAX as usize];
    loop {
        let result = unsafe {
            libc::fcntl(
                child.as_raw_fd(),
                libc::F_GETPATH,
                path.as_mut_ptr().cast::<libc::c_char>(),
            )
        };
        if result == 0 {
            break;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    let path = CStr::from_bytes_until_nul(&path)
        .map_err(|_| binding_changed("retained directory path was not terminated"))?;
    match rfs::stat(OsStr::from_bytes(path.to_bytes())) {
        Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Directory => {
            Ok(Some(identity_from_stat(stat)))
        }
        Ok(_) => Ok(None),
        Err(error) if io::Error::from(error).kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn clone_root(root: &RootGuard) -> io::Result<DirectoryHandle> {
    Ok(rfs::openat(
        &root.handle,
        ".",
        directory_flags(),
        Mode::empty(),
    )?)
}

fn retain_root_proof(root: &RootGuard) -> io::Result<RootGuard> {
    validate_root(root)?;
    let bindings = root
        .bindings
        .iter()
        .map(|binding| {
            Ok(RootBinding {
                parent: clone_directory_handle(&binding.parent)?,
                name: binding.name.clone(),
                identity: binding.identity,
                exact_name: binding.exact_name,
                exact_revision: Arc::clone(&binding.exact_revision),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let retained = RootGuard {
        handle: clone_directory_handle(&root.handle)?,
        identity: root.identity,
        bindings,
    };
    validate_root(&retained)?;
    Ok(retained)
}

pub(crate) fn validate_root(root: &RootGuard) -> io::Result<()> {
    validate_root_handle(root)?;
    for binding in &root.bindings {
        let state = if binding.exact_name {
            exact_directory_binding_state(
                &binding.parent,
                &binding.name,
                binding.identity,
                &binding.exact_revision,
            )?
        } else {
            directory_binding_state(&binding.parent, &binding.name, binding.identity)?
        };
        if state != BindingState::Exact {
            return Err(binding_changed("application root ancestry changed binding"));
        }
    }
    Ok(())
}

pub(crate) fn validate_root_handle(root: &RootGuard) -> io::Result<()> {
    if directory_identity(&root.handle)? == root.identity {
        Ok(())
    } else {
        Err(binding_changed("application root handle changed identity"))
    }
}

pub(super) fn remove_tree_directory(
    parent: &DirectoryHandle,
    name: &OsStr,
    retained: &DirectoryHandle,
    expected: Identity,
) -> io::Result<()> {
    if directory_binding_state(parent, name, expected)? != BindingState::Exact {
        return Err(binding_changed(
            "directory tree child changed before removal",
        ));
    }
    rfs::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    if !retained_directory_is_removed(retained, expected)? {
        return Err(binding_changed("directory tree removal was not exact"));
    }
    Ok(())
}

pub(super) fn remove_tree_leaf(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected_kind: EntryKind,
    expected_identity: Identity,
) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let retained = rfs::openat(
        parent,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let stat = rfs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let observed_kind = match FileType::from_raw_mode(stat.st_mode) {
        FileType::RegularFile => EntryKind::File,
        FileType::Directory => EntryKind::Directory,
        FileType::Symlink => EntryKind::Link,
        _ => EntryKind::Other,
    };
    if observed_kind != expected_kind
        || observed_kind == EntryKind::Directory
        || identity_from_stat(stat) != expected_identity
    {
        return Err(binding_changed(
            "directory tree entry changed before removal",
        ));
    }
    #[cfg(target_os = "linux")]
    if identity_from_stat(rfs::fstat(&retained)?) != expected_identity {
        return Err(binding_changed(
            "directory tree retained entry changed before removal",
        ));
    }
    // Linux can't delete a file by its handle without privileges, so another
    // program that swaps this name right now can't be excluded.
    rfs::unlinkat(parent, name, AtFlags::empty())?;
    #[cfg(target_os = "linux")]
    if identity_from_stat(rfs::fstat(&retained)?) != expected_identity {
        return Err(binding_changed(
            "directory tree retained entry changed after removal",
        ));
    }
    if entry_observation(parent, name)?.is_some() {
        return Err(binding_changed(
            "directory tree entry removal was not exact",
        ));
    }
    Ok(())
}

pub(crate) fn directory_identity(handle: &DirectoryHandle) -> io::Result<Identity> {
    let stat = rfs::fstat(handle)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "filesystem capability is not a directory",
        ));
    }
    Ok(identity_from_stat(stat))
}

pub(crate) fn directory_revision(handle: &DirectoryHandle) -> io::Result<DirectoryStamp> {
    let stat = rfs::fstat(handle)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "filesystem capability is not a directory",
        ));
    }
    let modified_nanos = i64::try_from(stat.st_mtime_nsec)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "mtime is out of range"))?;
    let changed_nanos = i64::try_from(stat.st_ctime_nsec)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "ctime is out of range"))?;
    Ok(DirectoryStamp {
        modified_seconds: stat.st_mtime,
        modified_nanos,
        changed_seconds: stat.st_ctime,
        changed_nanos,
    })
}

pub(crate) fn open_directory(
    parent: &DirectoryHandle,
    name: &OsStr,
) -> io::Result<(DirectoryHandle, Identity)> {
    let handle = rfs::openat(parent, name, directory_flags(), Mode::empty())?;
    let identity = directory_identity(&handle)?;
    Ok((handle, identity))
}

pub(crate) fn create_directory(
    parent: &DirectoryHandle,
    name: &OsStr,
) -> Result<DirectoryHandle, CreateDirectoryError> {
    rfs::mkdirat(parent, name, Mode::from_bits_truncate(0o700))
        .map_err(|error| CreateDirectoryError::NoEffect(error.into()))?;
    match rfs::openat(parent, name, directory_flags(), Mode::empty()) {
        Ok(handle) => Ok(handle),
        Err(error) => Err(CreateDirectoryError::CreatedUnclassified(error.into())),
    }
}

pub(crate) fn open_file(parent: &DirectoryHandle, name: &OsStr) -> io::Result<File> {
    open_file_with_identity(parent, name).map(|(file, _)| file)
}

pub(crate) fn open_file_with_identity(
    parent: &DirectoryHandle,
    name: &OsStr,
) -> io::Result<(File, Identity)> {
    let file = open_for_reading(parent, name)?;
    let identity = file_identity(&file)?;
    Ok((file, identity))
}

fn open_for_reading(parent: &DirectoryHandle, name: &OsStr) -> io::Result<File> {
    rfs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(Into::into)
}

pub(crate) fn create_file(parent: &DirectoryHandle, name: &OsStr) -> Result<File, CreateFileError> {
    let handle = rfs::openat(
        parent,
        name,
        OFlags::RDWR
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|error| CreateFileError::NoEffect(error.into()))?;
    if let Err(error) = require_regular_file(&handle) {
        return Err(CreateFileError::AppliedUnverified {
            error,
            retained: File::from(handle),
        });
    }
    Ok(File::from(handle))
}

pub(crate) fn clone_stage_cleanup(
    parent: &DirectoryHandle,
    name: &OsStr,
    stage: &File,
    expected: Identity,
) -> io::Result<FileCleanupHandle> {
    if file_identity(stage)? != expected
        || file_binding_state(parent, name, expected)? != BindingState::Exact
    {
        return Err(binding_changed("created stage changed before registration"));
    }
    Ok(FileCleanupHandle(stage.try_clone()?))
}

pub(crate) fn file_identity(file: &File) -> io::Result<Identity> {
    let stat = require_regular_file(file)?;
    Ok(identity_from_stat(stat))
}

pub(crate) fn file_receipt_fields(file: &File) -> io::Result<(u64, FileStamp)> {
    receipt_from_stat(require_regular_file(file)?)
}

fn receipt_from_stat(stat: rfs::Stat) -> io::Result<(u64, FileStamp)> {
    let size = u64::try_from(stat.st_size)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file size is negative"))?;
    let modified_nanos = i64::try_from(stat.st_mtime_nsec)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "mtime is out of range"))?;
    let changed_nanos = i64::try_from(stat.st_ctime_nsec)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "ctime is out of range"))?;
    Ok((
        size,
        FileStamp {
            modified_seconds: stat.st_mtime,
            modified_nanos,
            changed_seconds: stat.st_ctime,
            changed_nanos,
        },
    ))
}

pub(crate) fn file_content_stamp_matches(first: FileStamp, second: FileStamp) -> bool {
    first.modified_seconds == second.modified_seconds
        && first.modified_nanos == second.modified_nanos
}

pub(crate) fn file_modified_at_ns(stamp: FileStamp) -> io::Result<u64> {
    let modified_seconds = u64::try_from(stamp.modified_seconds)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "mtime precedes the Unix epoch"))?;
    let modified_nanos = u64::try_from(stamp.modified_nanos)
        .ok()
        .filter(|nanos| *nanos < 1_000_000_000)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "mtime nanos are invalid"))?;
    let modified_at_ns = modified_seconds
        .checked_mul(1_000_000_000)
        .and_then(|seconds| seconds.checked_add(modified_nanos))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "mtime overflowed"))?;
    Ok(modified_at_ns)
}

pub(crate) fn file_changed_at_ns(stamp: FileStamp) -> io::Result<u64> {
    let changed_seconds = u64::try_from(stamp.changed_seconds)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "ctime precedes the Unix epoch"))?;
    let changed_nanos = u64::try_from(stamp.changed_nanos)
        .ok()
        .filter(|nanos| *nanos < 1_000_000_000)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ctime nanos are invalid"))?;
    let changed_at_ns = changed_seconds
        .checked_mul(1_000_000_000)
        .and_then(|seconds| seconds.checked_add(changed_nanos))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ctime overflowed"))?;
    Ok(changed_at_ns)
}

pub(crate) fn read_at(file: &File, bytes: &mut [u8], offset: u64) -> io::Result<usize> {
    file.read_at(bytes, offset)
}

pub(crate) fn write_at(file: &File, bytes: &[u8], offset: u64) -> io::Result<usize> {
    file.write_at(bytes, offset)
}

pub(super) fn entry_observation(
    parent: &DirectoryHandle,
    name: &OsStr,
) -> io::Result<Option<(EntryKind, Identity)>> {
    match rfs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some((
            match FileType::from_raw_mode(stat.st_mode) {
                FileType::RegularFile => EntryKind::File,
                FileType::Directory => EntryKind::Directory,
                FileType::Symlink => EntryKind::Link,
                _ => EntryKind::Other,
            },
            identity_from_stat(stat),
        ))),
        Err(error) if error == rustix::io::Errno::NOENT => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn visit_entries<F>(
    parent: &DirectoryHandle,
    limit: usize,
    mut visitor: F,
) -> io::Result<VisitCompletion>
where
    F: FnMut(&OsStr, EntryKind) -> io::Result<ControlFlow<()>>,
{
    let mut directory = Dir::read_from(parent)?;
    let mut observed = 0_usize;
    loop {
        let Some(entry) = directory.next() else {
            return Ok(VisitCompletion::Complete);
        };
        let entry = entry?;
        let raw_name: &CStr = entry.file_name();
        if matches!(raw_name.to_bytes(), b"." | b"..") {
            continue;
        }
        if observed == limit {
            return Ok(VisitCompletion::LimitExceeded);
        }
        let borrowed_name = OsStr::from_bytes(raw_name.to_bytes());
        let kind = match entry.file_type() {
            FileType::RegularFile => EntryKind::File,
            FileType::Directory => EntryKind::Directory,
            FileType::Symlink => EntryKind::Link,
            FileType::Unknown => match entry_observation(parent, borrowed_name)? {
                Some((kind, _)) => kind,
                None => continue,
            },
            _ => EntryKind::Other,
        };
        if visitor(borrowed_name, kind)?.is_break() {
            return Ok(VisitCompletion::Stopped);
        }
        observed += 1;
    }
}

pub(crate) fn entries(parent: &DirectoryHandle, limit: usize) -> io::Result<DirectoryEntries> {
    let mut entries = Vec::new();
    let completion = visit_entries(parent, limit, |name, kind| {
        entries.push((name.to_os_string(), kind));
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(DirectoryEntries {
        entries,
        complete: completion == VisitCompletion::Complete,
    })
}

pub(crate) fn file_binding_state(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
) -> io::Result<BindingState> {
    match entry_observation(parent, name)? {
        None => Ok(BindingState::Absent),
        Some((EntryKind::File, identity)) if identity == expected => Ok(BindingState::Exact),
        Some(_) => Ok(BindingState::Occupied),
    }
}

/// Whether `name` is the only link to `expected`, a regular file.
pub(crate) fn exact_file_binding(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
) -> io::Result<bool> {
    match rfs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(
            FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                && stat.st_nlink == 1
                && identity_from_stat(stat) == expected,
        ),
        Err(error) if error == rustix::io::Errno::NOENT => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn directory_binding_state(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
) -> io::Result<BindingState> {
    match entry_observation(parent, name)? {
        None => Ok(BindingState::Absent),
        Some((EntryKind::Directory, identity)) if identity == expected => Ok(BindingState::Exact),
        Some(_) => Ok(BindingState::Occupied),
    }
}

fn exact_directory_name_observation(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
) -> io::Result<BindingState> {
    let mut directory = Dir::read_from(parent)?;
    let mut observed = 0usize;
    loop {
        let Some(entry) = directory.next() else {
            return Ok(BindingState::Occupied);
        };
        let entry = entry?;
        let raw_name: &CStr = entry.file_name();
        if matches!(raw_name.to_bytes(), b"." | b"..") {
            continue;
        }
        if observed == crate::MAX_DIRECTORY_LIST_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "exact directory binding parent exceeds its entry bound",
            ));
        }
        observed += 1;
        let observed_name = OsStr::from_bytes(raw_name.to_bytes());
        if observed_name != name {
            continue;
        }
        return match entry_observation(parent, observed_name)? {
            Some((EntryKind::Directory, identity)) if identity == expected => {
                Ok(BindingState::Exact)
            }
            _ => Ok(BindingState::Occupied),
        };
    }
}

fn exact_directory_binding_state(
    parent: &DirectoryHandle,
    name: &OsStr,
    expected: Identity,
    cached_revision: &RwLock<Option<DirectoryStamp>>,
) -> io::Result<BindingState> {
    let state = directory_binding_state(parent, name, expected)?;
    if state != BindingState::Exact {
        return Ok(state);
    }
    let observed_revision = directory_revision(parent)?;
    if cached_revision
        .read()
        .map_err(|_| io::Error::other("exact directory binding proof lock is poisoned"))?
        .as_ref()
        == Some(&observed_revision)
    {
        return Ok(BindingState::Exact);
    }
    let mut cached_revision = cached_revision
        .write()
        .map_err(|_| io::Error::other("exact directory binding proof lock is poisoned"))?;
    for attempt in 0..EXACT_DIRECTORY_BINDING_VALIDATION_ATTEMPTS {
        let state = directory_binding_state(parent, name, expected)?;
        if state != BindingState::Exact {
            return Ok(state);
        }
        let revision = directory_revision(parent)?;
        if cached_revision.as_ref() == Some(&revision) {
            return Ok(BindingState::Exact);
        }
        *cached_revision = None;
        let exact_state = exact_directory_name_observation(parent, name, expected)?;
        #[cfg(test)]
        run_exact_directory_binding_test_hook(name);
        let final_state = directory_binding_state(parent, name, expected)?;
        if final_state != BindingState::Exact {
            return Ok(final_state);
        }
        let final_revision = directory_revision(parent)?;
        if exact_state == BindingState::Exact {
            if final_revision == revision {
                *cached_revision = Some(revision);
                return Ok(BindingState::Exact);
            }
            let confirmed = exact_directory_name_observation(parent, name, expected)?;
            let confirmed_state = directory_binding_state(parent, name, expected)?;
            if confirmed_state != BindingState::Exact {
                return Ok(confirmed_state);
            }
            if confirmed == BindingState::Exact {
                return Ok(BindingState::Exact);
            }
            if directory_revision(parent)? != final_revision {
                if attempt + 1 == EXACT_DIRECTORY_BINDING_VALIDATION_ATTEMPTS {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "exact directory binding name remained unobservable during parent churn",
                    ));
                }
                continue;
            }
            return Ok(confirmed);
        }
        if final_revision != revision {
            if attempt + 1 == EXACT_DIRECTORY_BINDING_VALIDATION_ATTEMPTS {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "exact directory binding name remained unobservable during parent churn",
                ));
            }
            continue;
        }
        return Ok(exact_state);
    }
    unreachable!("exact directory binding retry loop has a non-zero bound")
}

pub(crate) fn sync_publication_file(file: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        full_fsync(file)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(rfs::fsync(file)?)
    }
}

pub(crate) fn rename_no_replace(
    attempt: &mut PublicationReceipt,
    attempt_id: u64,
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    source: &File,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    let source_identity = file_identity(source)?;
    if !matches!(attempt.state, PublicationReceiptState::Attempted) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "named publication requires an exact unconsumed attempt",
        ));
    }
    PublicationReceipt::validate_binding(
        attempt.binding(),
        attempt_id,
        source_identity,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )?;
    if file_binding_state(source_parent, source_name, source_identity)? != BindingState::Exact {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "staged file binding changed before promotion",
        ));
    }
    PublicationReceipt::validate_exact_revision(attempt.binding(), source)?;
    rfs::renameat_with(
        source_parent,
        source_name,
        destination_parent,
        destination_name,
        rfs::RenameFlags::NOREPLACE,
    )?;
    attempt.mark_parents_pending();
    PublicationReceipt::validate_content(attempt.binding(), source)?;
    Ok(())
}

pub(crate) fn settle_publication(
    receipt: &mut PublicationReceipt,
    attempt_id: u64,
    staged_file: &File,
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    let staged_identity = file_identity(staged_file)?;
    let (staged_size, staged_stamp) = file_receipt_fields(staged_file)?;
    settle_publication_observation(
        receipt,
        attempt_id,
        staged_identity,
        staged_size,
        staged_stamp,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )
}

pub(crate) fn settle_parked_publication(
    receipt: &mut PublicationReceipt,
    attempt_id: u64,
    staged_file: &FileCleanupHandle,
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    let staged_identity = parked_file_identity(staged_file)?;
    let (staged_size, staged_stamp) = parked_file_receipt_fields(staged_file)?;
    settle_publication_observation(
        receipt,
        attempt_id,
        staged_identity,
        staged_size,
        staged_stamp,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )
}

fn settle_publication_observation(
    receipt: &mut PublicationReceipt,
    attempt_id: u64,
    staged_identity: Identity,
    staged_size: u64,
    staged_stamp: FileStamp,
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    PublicationReceipt::validate_content_observation(receipt.binding(), staged_size, staged_stamp)?;
    PublicationReceipt::validate_binding(
        receipt.binding(),
        attempt_id,
        staged_identity,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )?;
    validate_applied_publication(
        staged_identity,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )?;
    if matches!(receipt.state, PublicationReceiptState::Poisoned) {
        return Err(io::Error::other(
            "named publication parent barrier previously failed",
        ));
    }
    if !matches!(receipt.state, PublicationReceiptState::Committed) {
        if let Err(error) = sync_directory(destination_parent) {
            receipt.mark_poisoned();
            return Err(error);
        }
        if directory_identity(source_parent)? != directory_identity(destination_parent)?
            && let Err(error) = sync_directory(source_parent)
        {
            receipt.mark_poisoned();
            return Err(error);
        }
    }
    PublicationReceipt::validate_binding(
        receipt.binding(),
        attempt_id,
        staged_identity,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )?;
    validate_applied_publication(
        staged_identity,
        source_parent,
        source_name,
        destination_parent,
        destination_name,
    )?;
    receipt.mark_committed();
    Ok(())
}

pub(crate) fn sync_publication_directory(directory: &DirectoryHandle) -> io::Result<()> {
    sync_directory_with(directory, Flush::Full)
}

fn sync_directory_with(directory: &DirectoryHandle, flush: Flush) -> io::Result<()> {
    loop {
        #[cfg(test)]
        if let Some(outcome) = publication_directory_sync_test_outcome() {
            match outcome {
                Ok(()) => return Ok(()),
                Err(io::ErrorKind::Interrupted) => continue,
                Err(kind) => {
                    return Err(io::Error::new(
                        kind,
                        "injected publication-directory barrier failure",
                    ));
                }
            }
        }
        let result = match flush {
            #[cfg(target_os = "macos")]
            Flush::Ordered => sync_before_flush(directory),
            #[cfg(target_os = "macos")]
            Flush::Full => full_fsync(directory),
            #[cfg(not(target_os = "macos"))]
            Flush::Full => rfs::fsync(directory).map_err(io::Error::from),
        };
        match result {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

#[cfg(target_os = "macos")]
fn full_fsync(handle: &impl AsRawFd) -> io::Result<()> {
    sync_fd(handle, libc::F_FULLFSYNC)
}

// Only orders this write ahead of later ones. A full sync on the same volume
// must follow before the group counts as safe.
#[cfg(target_os = "macos")]
pub(crate) fn sync_before_flush(handle: &impl AsRawFd) -> io::Result<()> {
    match sync_fd(handle, libc::F_BARRIERFSYNC) {
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::EINVAL | libc::ENOTSUP | libc::ENOTTY)
            ) =>
        {
            full_fsync(handle)
        }
        result => result,
    }
}

#[cfg(target_os = "macos")]
fn sync_fd(handle: &impl AsRawFd, command: libc::c_int) -> io::Result<()> {
    loop {
        let result = unsafe { libc::fcntl(handle.as_raw_fd(), command) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub(crate) fn move_file_no_replace(
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    source: &File,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    let source_identity = file_identity(source)?;
    if file_binding_state(source_parent, source_name, source_identity)? != BindingState::Exact {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file binding changed before move",
        ));
    }
    Ok(rfs::renameat_with(
        source_parent,
        source_name,
        destination_parent,
        destination_name,
        rfs::RenameFlags::NOREPLACE,
    )?)
}

pub(crate) fn rename_directory_no_replace(
    source_parent: &DirectoryHandle,
    source_name: &OsStr,
    source: &DirectoryHandle,
    expected: Identity,
    destination_parent: &DirectoryHandle,
    destination_name: &OsStr,
) -> io::Result<()> {
    if directory_identity(source)? != expected
        || directory_binding_state(source_parent, source_name, expected)? != BindingState::Exact
    {
        return Err(binding_changed("directory binding changed before move"));
    }
    Ok(rfs::renameat_with(
        source_parent,
        source_name,
        destination_parent,
        destination_name,
        rfs::RenameFlags::NOREPLACE,
    )?)
}

pub(crate) fn park_file_no_replace(
    parent: &DirectoryHandle,
    source_name: &OsStr,
    source: &File,
    expected: Identity,
    park_name: &OsStr,
    cleanup: &FileCleanupHandle,
    flush: Flush,
) -> Result<(), ParkFileError> {
    let admitted = file_identity(source)
        .and_then(|identity| {
            if identity == expected {
                file_binding_state(parent, source_name, expected)
            } else {
                Ok(BindingState::Occupied)
            }
        })
        .map_err(ParkFileError::NoEffect)?;
    if admitted != BindingState::Exact {
        return Err(ParkFileError::NoEffect(io::Error::new(
            io::ErrorKind::InvalidData,
            "file binding changed before parking",
        )));
    }
    if let Err(error) = rfs::renameat_with(
        parent,
        source_name,
        parent,
        park_name,
        rfs::RenameFlags::NOREPLACE,
    ) {
        let error = io::Error::from(error);
        if file_identity(source).ok() == Some(expected)
            && file_identity(&cleanup.0).ok() == Some(expected)
            && file_binding_state(parent, source_name, expected).ok() == Some(BindingState::Exact)
        {
            return Err(ParkFileError::NoEffect(error));
        }
        return Err(ParkFileError::AppliedUnverified(error));
    }
    let settled = sync_directory_with(parent, flush).and_then(|()| {
        if file_binding_state(parent, source_name, expected)? == BindingState::Absent
            && file_binding_state(parent, park_name, expected)? == BindingState::Exact
        {
            Ok(())
        } else {
            Err(binding_changed("file parking topology was not exact"))
        }
    });
    if let Err(error) = settled {
        return Err(ParkFileError::AppliedUnverified(error));
    }
    if file_identity(&cleanup.0).ok() != Some(expected) {
        return Err(ParkFileError::AppliedUnverified(binding_changed(
            "retained file cleanup authority changed after parking",
        )));
    }
    Ok(())
}

pub(crate) fn open_parked_file(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    expected: Identity,
) -> io::Result<FileCleanupHandle> {
    let parked = open_file(parent, park_name)?;
    if file_identity(&parked)? != expected {
        return Err(binding_changed("parked file changed before admission"));
    }
    Ok(FileCleanupHandle(parked))
}

pub(crate) fn parked_file_receipt_fields(
    parked: &FileCleanupHandle,
) -> io::Result<(u64, FileStamp)> {
    file_receipt_fields(&parked.0)
}

pub(crate) fn parked_file_identity(parked: &FileCleanupHandle) -> io::Result<Identity> {
    file_identity(&parked.0)
}

pub(crate) fn read_parked_at(
    parked: &FileCleanupHandle,
    bytes: &mut [u8],
    offset: u64,
) -> io::Result<usize> {
    read_at(&parked.0, bytes, offset)
}

pub(crate) fn remove_parked_file(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    parked: &mut FileCleanupHandle,
    expected: Identity,
) -> io::Result<()> {
    if file_identity(&parked.0)? != expected
        || file_binding_state(parent, park_name, expected)? != BindingState::Exact
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "parked file changed before removal",
        ));
    }
    rfs::unlinkat(parent, park_name, AtFlags::empty())?;
    sync_directory(parent)?;
    let (identity, links) = retained_file_identity(&parked.0)?;
    if identity != expected
        || links != 0
        || file_binding_state(parent, park_name, expected)? != BindingState::Absent
    {
        return Err(binding_changed("parked file removal was not exact"));
    }
    Ok(())
}

pub(crate) fn settle_removed_file(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    parked: &FileCleanupHandle,
    expected: Identity,
) -> io::Result<()> {
    sync_directory(parent)?;
    let (identity, links) = retained_file_identity(&parked.0)?;
    if identity != expected
        || links != 0
        || file_binding_state(parent, park_name, expected)? != BindingState::Absent
    {
        return Err(binding_changed("parked file removal remains unsettled"));
    }
    Ok(())
}

pub(crate) fn restore_parked_file(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    parked: &mut FileCleanupHandle,
    expected: Identity,
    original_name: &OsStr,
) -> io::Result<File> {
    if file_identity(&parked.0)? != expected
        || file_binding_state(parent, park_name, expected)? != BindingState::Exact
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "parked file changed before restoration",
        ));
    }
    rfs::renameat_with(
        parent,
        park_name,
        parent,
        original_name,
        rfs::RenameFlags::NOREPLACE,
    )?;
    sync_directory(parent)?;
    if file_binding_state(parent, park_name, expected)? != BindingState::Absent
        || file_binding_state(parent, original_name, expected)? != BindingState::Exact
    {
        return Err(binding_changed("restored file topology was not exact"));
    }
    open_file(parent, original_name)
}

pub(crate) fn park_directory_no_replace(
    parent: &DirectoryHandle,
    source_name: &OsStr,
    source: &DirectoryHandle,
    expected: Identity,
    park_name: &OsStr,
    cleanup: &DirectoryCleanupHandle,
) -> Result<(), ParkDirectoryError> {
    let admitted = directory_identity(source)
        .and_then(|identity| {
            if identity == expected {
                directory_binding_state(parent, source_name, expected)
            } else {
                Ok(BindingState::Occupied)
            }
        })
        .map_err(ParkDirectoryError::NoEffect)?;
    if admitted != BindingState::Exact {
        return Err(ParkDirectoryError::NoEffect(binding_changed(
            "directory changed before parking",
        )));
    }
    if let Err(error) = rfs::renameat_with(
        parent,
        source_name,
        parent,
        park_name,
        rfs::RenameFlags::NOREPLACE,
    ) {
        let error = io::Error::from(error);
        if directory_identity(source).ok() == Some(expected)
            && directory_identity(&cleanup.0).ok() == Some(expected)
            && directory_binding_state(parent, source_name, expected).ok()
                == Some(BindingState::Exact)
        {
            return Err(ParkDirectoryError::NoEffect(error));
        }
        return Err(ParkDirectoryError::AppliedUnverified(error));
    }
    let settled = sync_directory(parent).and_then(|()| {
        if directory_binding_state(parent, source_name, expected)? == BindingState::Absent
            && directory_binding_state(parent, park_name, expected)? == BindingState::Exact
        {
            Ok(())
        } else {
            Err(binding_changed("directory parking topology was not exact"))
        }
    });
    if let Err(error) = settled {
        return Err(ParkDirectoryError::AppliedUnverified(error));
    }
    if directory_identity(&cleanup.0).ok() != Some(expected) {
        return Err(ParkDirectoryError::AppliedUnverified(binding_changed(
            "retained directory cleanup authority changed after parking",
        )));
    }
    Ok(())
}

pub(crate) fn open_parked_directory(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    expected: Identity,
) -> io::Result<DirectoryCleanupHandle> {
    let (parked, identity) = open_directory(parent, park_name)?;
    if identity != expected {
        return Err(binding_changed("parked directory changed before admission"));
    }
    Ok(DirectoryCleanupHandle(parked))
}

pub(crate) fn remove_parked_directory(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    parked: &mut DirectoryCleanupHandle,
    expected: Identity,
) -> io::Result<()> {
    if directory_identity(&parked.0)? != expected
        || directory_binding_state(parent, park_name, expected)? != BindingState::Exact
        || !entries(&parked.0, 1)?.entries.is_empty()
    {
        return Err(binding_changed(
            "parked directory changed or was not empty before removal",
        ));
    }
    rfs::unlinkat(parent, park_name, AtFlags::REMOVEDIR)?;
    sync_directory(parent)?;
    if directory_binding_state(parent, park_name, expected)? != BindingState::Absent
        || !retained_directory_is_removed(&parked.0, expected)?
    {
        return Err(binding_changed("parked directory removal was not exact"));
    }
    Ok(())
}

pub(crate) fn remove_parked_directory_tree(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    parked: &mut DirectoryCleanupHandle,
    expected: Identity,
) -> io::Result<()> {
    if directory_identity(&parked.0)? != expected
        || directory_binding_state(parent, park_name, expected)? != BindingState::Exact
    {
        return Err(binding_changed(
            "parked directory tree changed before removal",
        ));
    }
    clear_directory_children(&parked.0)?;
    if directory_identity(&parked.0)? != expected
        || directory_binding_state(parent, park_name, expected)? != BindingState::Exact
    {
        return Err(binding_changed(
            "parked directory tree changed during removal",
        ));
    }
    remove_parked_directory(parent, park_name, parked, expected)
}

pub(crate) fn settle_removed_directory(
    parent: &DirectoryHandle,
    park_name: &OsStr,
    parked: &DirectoryCleanupHandle,
    expected: Identity,
) -> io::Result<()> {
    sync_directory(parent)?;
    if directory_binding_state(parent, park_name, expected)? != BindingState::Absent
        || !retained_directory_is_removed(&parked.0, expected)?
    {
        return Err(binding_changed(
            "parked directory removal remains unsettled",
        ));
    }
    Ok(())
}

pub(crate) fn sync_directory(directory: &DirectoryHandle) -> io::Result<()> {
    sync_publication_directory(directory)
}

pub(crate) fn try_acquire_lease(root: &RootGuard, name: &OsStr) -> io::Result<LeaseHandle> {
    validate_root(root)?;
    let name_class_revision = RwLock::new(validate_lease_name_class(root, name, false)?);
    let (handle, created) = match rfs::openat(
        &root.handle,
        name,
        OFlags::RDWR
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    ) {
        Ok(handle) => (File::from(handle), true),
        Err(rustix::io::Errno::EXIST) => {
            let handle = rfs::openat(
                &root.handle,
                name,
                OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            (File::from(handle), false)
        }
        Err(error) => return Err(error.into()),
    };
    let identity = file_identity(&handle)?;
    lock_lease(&handle)?;
    validate_lease_binding(root, name, &handle, identity, &name_class_revision)?;
    if created {
        sync_publication_directory(&root.handle)?;
        validate_lease_binding(root, name, &handle, identity, &name_class_revision)?;
    }
    Ok(LeaseHandle {
        handle,
        process: std::process::id(),
        identity,
        root: retain_root_proof(root)?,
        name: name.to_os_string(),
        name_class_revision,
    })
}

fn lock_lease(handle: &File) -> io::Result<()> {
    let result = unsafe { libc::flock(handle.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.raw_os_error(),
        Some(libc::EACCES) | Some(libc::EAGAIN)
    ) {
        Err(io::Error::new(io::ErrorKind::WouldBlock, error))
    } else {
        Err(error)
    }
}

fn validate_lease_binding(
    root: &RootGuard,
    name: &OsStr,
    handle: &File,
    expected: Identity,
    name_class_revision: &RwLock<Option<DirectoryStamp>>,
) -> io::Result<()> {
    validate_root(root)?;
    let identity = file_identity(handle)?;
    if identity != expected
        || file_binding_state(&root.handle, name, expected)? != BindingState::Exact
    {
        return Err(binding_changed("application root lease binding changed"));
    }
    validate_cached_lease_name_class(root, name, expected, name_class_revision)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum LeaseNameClassState {
    Absent,
    Exact,
    Invalid,
}

fn observe_lease_name_class(root: &RootGuard, name: &OsStr) -> io::Result<LeaseNameClassState> {
    let mut matching = 0_usize;
    let mut exact = false;
    let completion = visit_entries(
        &root.handle,
        crate::MAX_DIRECTORY_LIST_ENTRIES,
        |candidate, kind| {
            if leaf_names_equal(candidate, name) {
                matching += 1;
                exact = matching == 1 && candidate == name && kind == EntryKind::File;
            }
            Ok(ControlFlow::Continue(()))
        },
    )?;
    if completion != VisitCompletion::Complete {
        return Err(binding_changed(
            "application root lease enumeration exceeded its bound",
        ));
    }
    Ok(match matching {
        0 => LeaseNameClassState::Absent,
        1 if exact => LeaseNameClassState::Exact,
        _ => LeaseNameClassState::Invalid,
    })
}

fn validate_lease_name_class(
    root: &RootGuard,
    name: &OsStr,
    require_exact: bool,
) -> io::Result<Option<DirectoryStamp>> {
    for attempt in 0..LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
        let revision = directory_revision(&root.handle)?;
        let state = observe_lease_name_class(root, name)?;
        if directory_revision(&root.handle)? != revision {
            if attempt + 1 == LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "application root lease name remained unstable during root churn",
                ));
            }
            continue;
        }
        return match state {
            LeaseNameClassState::Exact => Ok(Some(revision)),
            LeaseNameClassState::Absent if !require_exact => Ok(None),
            LeaseNameClassState::Absent | LeaseNameClassState::Invalid => Err(binding_changed(
                "application root lease has an aliased or noncanonical name",
            )),
        };
    }
    unreachable!("lease name-class retry loop has a non-zero bound")
}

fn validate_cached_lease_name_class(
    root: &RootGuard,
    name: &OsStr,
    expected: Identity,
    cached_revision: &RwLock<Option<DirectoryStamp>>,
) -> io::Result<()> {
    let observed_revision = directory_revision(&root.handle)?;
    if cached_revision
        .read()
        .map_err(|_| io::Error::other("lease name-class proof lock is poisoned"))?
        .as_ref()
        == Some(&observed_revision)
    {
        return Ok(());
    }
    let mut cached_revision = cached_revision
        .write()
        .map_err(|_| io::Error::other("lease name-class proof lock is poisoned"))?;
    for attempt in 0..LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
        if file_binding_state(&root.handle, name, expected)? != BindingState::Exact {
            return Err(binding_changed("application root lease binding changed"));
        }
        let revision = directory_revision(&root.handle)?;
        if cached_revision.as_ref() == Some(&revision) {
            return Ok(());
        }
        *cached_revision = None;
        let state = observe_lease_name_class(root, name)?;
        if file_binding_state(&root.handle, name, expected)? != BindingState::Exact {
            return Err(binding_changed("application root lease binding changed"));
        }
        if directory_revision(&root.handle)? != revision {
            if attempt + 1 == LEASE_NAME_CLASS_VALIDATION_ATTEMPTS {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "application root lease name remained unstable during root churn",
                ));
            }
            continue;
        }
        if state != LeaseNameClassState::Exact {
            return Err(binding_changed(
                "application root lease has an aliased or noncanonical name",
            ));
        }
        *cached_revision = Some(revision);
        return Ok(());
    }
    unreachable!("lease name-class retry loop has a non-zero bound")
}

pub(crate) fn validate_lease(lease: &LeaseHandle) -> io::Result<()> {
    validate_lease_binding(
        &lease.root,
        &lease.name,
        &lease.handle,
        lease.identity,
        &lease.name_class_revision,
    )
}

fn require_regular_file(handle: &impl std::os::fd::AsFd) -> io::Result<rfs::Stat> {
    let stat = rfs::fstat(handle)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "filesystem capability is not an exact single-link regular file",
        ));
    }
    Ok(stat)
}

fn retained_file_identity(handle: &impl std::os::fd::AsFd) -> io::Result<(Identity, u64)> {
    let stat = rfs::fstat(handle)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "retained cleanup capability is not a regular file",
        ));
    }
    let links = normalize_link_count(stat.st_nlink);
    Ok((identity_from_stat(stat), links))
}

fn normalize_link_count<T: Into<u64>>(links: T) -> u64 {
    links.into()
}
