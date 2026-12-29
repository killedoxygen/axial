//! The one owner of contained process trees, spawned here or taken back from an
//! earlier run.
//!
//! Unix children lead a fresh process group; Windows children start suspended
//! inside a kill-on-close Job. A successful leader wait is never proof that the
//! tree settled, and a group ID is never signalled after it has been seen gone.

use serde::{Deserialize, Serialize};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

/// Gives a program the player's own environment. An AppImage puts its folders
/// into `LD_LIBRARY_PATH`, `PATH` and others for Axial's window, and whatever
/// comes from outside must not load libraries from there.
pub fn leave_own_libraries_out(command: &mut std::process::Command) {
    let Some(own) = std::env::var_os("APPDIR")
        .filter(|own| cfg!(target_os = "linux") && Path::new(own).is_absolute())
    else {
        return;
    };
    for (name, value) in std::env::vars_os() {
        match without_folder(&value, Path::new(&own)) {
            None => continue,
            Some(rest) if rest.is_empty() => command.env_remove(name),
            Some(rest) => command.env(name, rest),
        };
    }
}

/// What a list of paths is without those in `folder`; nothing if it has none.
fn without_folder(paths: &OsStr, folder: &Path) -> Option<OsString> {
    if !std::env::split_paths(paths).any(|path| path.starts_with(folder)) {
        return None;
    }
    // An empty part would stand for the folder that the program starts in.
    std::env::join_paths(
        std::env::split_paths(paths)
            .filter(|path| !path.as_os_str().is_empty() && !path.starts_with(folder)),
    )
    .ok()
}

/// A VM without input, and without the options that others can give it through variables.
pub fn java(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    leave_own_libraries_out(command.as_std_mut());
    for key in [
        "JAVA_TOOL_OPTIONS",
        "_JAVA_OPTIONS",
        "JDK_JAVA_OPTIONS",
        "CLASSPATH",
    ] {
        command.env_remove(key);
    }
    command
}

const SETTLE_POLL: Duration = Duration::from_millis(10);
/// The system tells only the parent when a process ends.
const FORMER_POLL: Duration = Duration::from_millis(250);

/// One exact process. An id alone soon belongs to another one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessIdentity {
    pid: u32,
    /// When it started, in the words of the system.
    started: String,
}

pub struct OwnedProcess {
    leader: Leader,
    tree: Tree,
    outlives: bool,
}

enum Leader {
    Child(Child),
    Former(Former),
    Ended(Option<ExitStatus>),
}

pub struct ProcessOutput {
    /// Only if the command asked for it.
    pub stdin: Option<ChildStdin>,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

/// A spawn error may still own a contained process whose settlement must be
/// retried. The caller retains it, with its admission leases, until it settles.
pub enum SpawnError {
    BeforeSpawn(io::Error),
    Unsettled(OwnedProcess, io::Error),
}

impl OwnedProcess {
    /// Starts a process that prints into pipes.
    pub fn spawn(mut command: Command) -> Result<(Self, ProcessOutput), SpawnError> {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut process = Self::start(command)?;
        let Leader::Child(child) = &mut process.leader else {
            unreachable!("a started process is a child");
        };
        // Both pipes were configured above and cannot be missing.
        let output = ProcessOutput {
            stdin: child.stdin.take(),
            stdout: child.stdout.take().expect("spawned stdout pipe"),
            stderr: child.stderr.take().expect("spawned stderr pipe"),
        };
        Ok((process, output))
    }

    /// Starts a process that prints to where the command says.
    pub fn start(mut command: Command) -> Result<Self, SpawnError> {
        let tree = Tree::prepare(&mut command).map_err(SpawnError::BeforeSpawn)?;
        let child = command.spawn().map_err(SpawnError::BeforeSpawn)?;
        let mut process = Self {
            leader: Leader::Child(child),
            tree,
            outlives: false,
        };
        let Leader::Child(child) = &process.leader else {
            unreachable!("a started process is a child");
        };
        if let Err(error) = process.tree.attach(child) {
            let _ = process.terminate();
            return Err(SpawnError::Unsettled(process, error));
        }
        Ok(process)
    }

    /// Takes back a process that outlived its owner, if it still runs. On
    /// Windows only the process itself comes back, without what it started.
    pub fn take_back(identity: &ProcessIdentity) -> Option<Self> {
        let (former, tree) = Former::find(identity)?;
        Some(Self {
            leader: Leader::Former(former),
            tree,
            outlives: true,
        })
    }

    /// Lets the process go on when its owner is gone without having ended it,
    /// for a game that still has to save.
    pub fn outlive_owner(&mut self) {
        self.outlives = true;
        // If the system refuses, the process runs all the same and ends with its owner.
        #[cfg(windows)]
        let _ = self.tree.limit(0);
    }

    pub fn pid(&self) -> Option<u32> {
        match &self.leader {
            Leader::Child(child) => child.id(),
            Leader::Former(former) => Some(former.pid()),
            Leader::Ended(_) => None,
        }
    }

    pub fn has_ended(&mut self) -> io::Result<bool> {
        let status = match &mut self.leader {
            Leader::Child(child) => child.try_wait()?.map(Some),
            Leader::Former(former) => former.try_wait(&mut self.tree)?,
            Leader::Ended(_) => return Ok(true),
        };
        if let Some(status) = status {
            self.leader = Leader::Ended(status);
        }
        Ok(status.is_some())
    }

    /// How the leader ended. Unix tells that only to the parent, so it stays
    /// unknown for a process that was taken back.
    pub fn status(&self) -> Option<ExitStatus> {
        match self.leader {
            Leader::Ended(status) => status,
            _ => None,
        }
    }

    /// Observes the leader's exit. Cancel-safe.
    pub async fn wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Leader::Child(child) = &mut self.leader {
            let status = child.wait().await?;
            self.leader = Leader::Ended(Some(status));
        }
        // A look that failed says nothing about the process.
        while !matches!(self.has_ended(), Ok(true)) {
            tokio::time::sleep(FORMER_POLL).await;
        }
        Ok(self.status())
    }

    pub fn terminate(&mut self) -> io::Result<()> {
        // Reaping the leader first keeps Darwin's EPERM for a zombie-only group
        // from being mistaken for a live tree.
        self.has_ended()?;
        let tree = self.tree.terminate();
        // An unattached Windows child is still suspended and has no descendants;
        // kill it directly and never resume it uncontained.
        let leader = match &mut self.leader {
            Leader::Child(child) => child.start_kill(),
            Leader::Former(former) => former.terminate(),
            Leader::Ended(_) => Ok(()),
        };
        if let Err(error) = leader
            && error.kind() != io::ErrorKind::InvalidInput
            && !self.has_ended()?
        {
            return Err(error);
        }
        // The tree may have exited between the leader wait and the signal; only
        // a subsequent exact settlement resolves the failure.
        match tree {
            Err(error) if !self.has_ended()? || !self.tree.settled().unwrap_or(false) => Err(error),
            _ => Ok(()),
        }
    }

    pub fn tree_settled(&mut self) -> io::Result<bool> {
        if !self.has_ended()? {
            return Ok(false);
        }
        self.tree.settled()
    }

    /// Kills the whole tree and reaps it, retrying transient failures without
    /// releasing containment. Callers bound this with their own deadline.
    pub async fn settle(&mut self) {
        loop {
            let _ = self.terminate();
            if matches!(self.tree_settled(), Ok(true)) {
                return;
            }
            tokio::time::sleep(SETTLE_POLL).await;
        }
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        // Unexpected owner destruction still kills the known group or job, but
        // is never reported as settlement.
        if !self.outlives {
            let _ = self.terminate();
        }
    }
}

#[cfg(unix)]
struct Former(ProcessIdentity);

#[cfg(unix)]
impl Former {
    fn find(identity: &ProcessIdentity) -> Option<(Self, Tree)> {
        let running = ProcessIdentity::of(identity.pid).ok()??;
        let group = rustix::process::Pid::from_raw(i32::try_from(identity.pid).ok()?)?;
        (running == *identity && rustix::process::getpgid(Some(group)) == Ok(group)).then(|| {
            let tree = Tree { group: Some(group) };
            (Self(running), tree)
        })
    }

    fn pid(&self) -> u32 {
        self.0.pid
    }

    fn try_wait(&self, tree: &mut Tree) -> io::Result<Option<Option<ExitStatus>>> {
        let running = ProcessIdentity::of(self.0.pid)?;
        if running.as_ref() == Some(&self.0) {
            return Ok(None);
        }
        if running.is_some() {
            // An id gets a new owner only when nothing is left of the old group.
            tree.group = None;
        }
        Ok(Some(None))
    }

    fn terminate(&self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
struct Former {
    pid: u32,
    process: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl Former {
    fn find(identity: &ProcessIdentity) -> Option<(Self, Tree)> {
        use windows_sys::Win32::System::Threading::PROCESS_TERMINATE;
        let process = open_process(identity.pid, PROCESS_TERMINATE).ok()??;
        // The handle keeps the id from being given away again.
        let running = started(&process).is_ok_and(|started| started == identity.started);
        let tree = Tree {
            job: None,
            attached: false,
        };
        let pid = identity.pid;
        (running && !has_exited(&process)).then_some((Self { pid, process }, tree))
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn try_wait(&self, _: &mut Tree) -> io::Result<Option<Option<ExitStatus>>> {
        use std::os::windows::{io::AsRawHandle as _, process::ExitStatusExt as _};
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;
        if !has_exited(&self.process) {
            return Ok(None);
        }
        let mut code = 0;
        let read = unsafe { GetExitCodeProcess(self.process.as_raw_handle().cast(), &mut code) };
        Ok(Some((read != 0).then(|| ExitStatus::from_raw(code))))
    }

    fn terminate(&self) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::System::Threading::TerminateProcess;
        if unsafe { TerminateProcess(self.process.as_raw_handle().cast(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// `None` if no process has this id.
#[cfg(windows)]
fn open_process(pid: u32, access: u32) -> io::Result<Option<std::os::windows::io::OwnedHandle>> {
    use std::os::windows::io::FromRawHandle as _;
    use windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };
    let access = access | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(code) if code == ERROR_INVALID_PARAMETER as i32 => Ok(None),
            _ => Err(error),
        };
    }
    Ok(Some(unsafe {
        std::os::windows::io::OwnedHandle::from_raw_handle(raw.cast())
    }))
}

/// A process that ended keeps its id as long as somebody has a handle.
#[cfg(windows)]
fn has_exited(process: &std::os::windows::io::OwnedHandle) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    unsafe { WaitForSingleObject(process.as_raw_handle().cast(), 0) == WAIT_OBJECT_0 }
}

#[cfg(windows)]
fn started(process: &std::os::windows::io::OwnedHandle) -> io::Result<String> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetProcessTimes;
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    let process = process.as_raw_handle().cast();
    if unsafe { GetProcessTimes(process, created, exited, kernel, user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let created = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    Ok(created.to_string())
}

impl ProcessIdentity {
    /// `None` if no process of this user runs under this id.
    #[cfg(windows)]
    pub fn of(pid: u32) -> io::Result<Option<Self>> {
        let Some(process) = open_process(pid, 0)? else {
            return Ok(None);
        };
        let started = started(&process)?;
        Ok((!has_exited(&process)).then_some(Self { pid, started }))
    }

    /// `None` if no process of this user runs under this id.
    #[cfg(target_os = "macos")]
    pub fn of(pid: u32) -> io::Result<Option<Self>> {
        let Ok(id) = libc::pid_t::try_from(pid) else {
            return Ok(None);
        };
        Ok(bsd_info(id, false)?.map(|info| Self {
            pid,
            started: format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec),
        }))
    }

    /// `None` if no process runs under this id.
    #[cfg(target_os = "linux")]
    pub fn of(pid: u32) -> io::Result<Option<Self>> {
        let Ok(id) = i32::try_from(pid) else {
            return Ok(None);
        };
        // The start is counted from the last boot.
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        Ok(linux_stat(id)?
            .filter(|stat| stat.state != b'Z')
            .map(|stat| Self {
                pid,
                started: format!("{}/{}", boot.trim(), stat.started),
            }))
    }

    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    pub fn of(_: u32) -> io::Result<Option<Self>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(unix)]
struct Tree {
    /// Cleared once the group is seen gone so a recycled ID is never signalled.
    group: Option<rustix::process::Pid>,
}

#[cfg(unix)]
impl Tree {
    fn prepare(command: &mut Command) -> io::Result<Self> {
        command.process_group(0);
        Ok(Self { group: None })
    }

    fn attach(&mut self, child: &Child) -> io::Result<()> {
        let group = child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| io::Error::other("process identity unavailable"))?;
        self.group = Some(group);
        Ok(())
    }

    fn terminate(&mut self) -> io::Result<()> {
        let Some(group) = self.group else {
            return Ok(());
        };
        match rustix::process::kill_process_group(group, rustix::process::Signal::KILL) {
            Ok(()) => Ok(()),
            Err(rustix::io::Errno::SRCH) => {
                self.group = None;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    fn settled(&mut self) -> io::Result<bool> {
        let Some(group) = self.group else {
            return Ok(true);
        };
        // Never kill a live descendant just to check settlement. Confirm a
        // zombie-only group twice around SIGKILL in case a member forked.
        for confirm in [false, true] {
            match rustix::process::test_kill_process_group(group) {
                Err(rustix::io::Errno::SRCH) => break,
                Ok(()) if confirm => self.terminate()?,
                // Darwin reports EPERM for a group holding only zombies.
                Ok(()) | Err(rustix::io::Errno::PERM) => {}
                Err(error) => return Err(error.into()),
            }
            if self.group.is_some() && !group_has_only_zombies(group)? {
                return Ok(false);
            }
        }
        self.group = None;
        Ok(true)
    }
}

/// `None` if this user has no such process.
#[cfg(target_os = "macos")]
fn bsd_info(pid: libc::pid_t, zombies: bool) -> io::Result<Option<libc::proc_bsdinfo>> {
    let info_bytes = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            // XNU searches zombies only when this argument is nonzero.
            u64::from(zombies),
            info.as_mut_ptr().cast(),
            info_bytes,
        )
    };
    if read == 0 {
        return Ok(None);
    }
    if read != info_bytes {
        return Err(io::Error::other("process inspection was truncated"));
    }
    Ok(Some(unsafe { info.assume_init() }))
}

#[cfg(target_os = "macos")]
fn group_has_only_zombies(group: rustix::process::Pid) -> io::Result<bool> {
    const MAX_MEMBERS: usize = 4096;
    let group = group.as_raw_nonzero().get();
    // Darwin's null-buffer sizing call reports the system-wide process count,
    // not the group's size, so bound the listing directly.
    let mut pids = vec![0 as libc::pid_t; MAX_MEMBERS + 1];
    let buffer_bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as i32;
    let listed = unsafe { libc::proc_listpgrppids(group, pids.as_mut_ptr().cast(), buffer_bytes) };
    let listed = usize::try_from(listed)
        .ok()
        .filter(|listed| *listed < pids.len())
        .ok_or_else(|| io::Error::other("process group listing is unbounded"))?;
    let mut observed = false;
    for pid in pids[..listed].iter().copied().filter(|pid| *pid > 0) {
        let Some(info) = bsd_info(pid, true)? else {
            match rustix::process::Pid::from_raw(pid).map(rustix::process::test_kill_process) {
                None | Some(Err(rustix::io::Errno::SRCH)) => continue,
                Some(Ok(()) | Err(rustix::io::Errno::PERM)) => return Ok(false),
                Some(Err(error)) => return Err(error.into()),
            }
        };
        if info.pbi_pgid == group as u32 {
            if info.pbi_status != libc::SZOMB {
                return Ok(false);
            }
            observed = true;
        }
    }
    Ok(observed)
}

#[cfg(target_os = "linux")]
fn group_has_only_zombies(group: rustix::process::Pid) -> io::Result<bool> {
    let group = group.as_raw_nonzero().get();
    let proc = std::fs::File::open("/proc")?;
    if rustix::fs::fstatfs(&proc)?.f_type != rustix::fs::PROC_SUPER_MAGIC {
        return Err(io::Error::other("/proc is not procfs"));
    }
    let mut observed = false;
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
            .filter(|pid| *pid > 0)
        else {
            continue;
        };
        let Some(stat) = linux_stat(pid)? else {
            continue;
        };
        if stat.group == group {
            if stat.state != b'Z' || stat.threads != 1 {
                return Ok(false);
            }
            observed = true;
        }
    }
    Ok(observed)
}

#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq)]
struct LinuxStat {
    state: u8,
    group: i32,
    threads: u64,
    /// Clock ticks after the boot.
    started: u64,
}

/// `None` if there is no such process.
#[cfg(target_os = "linux")]
fn linux_stat(pid: i32) -> io::Result<Option<LinuxStat>> {
    use std::io::Read as _;
    const MAX_STAT_BYTES: u64 = 4096;
    let mut stat = Vec::new();
    match std::fs::File::open(format!("/proc/{pid}/stat"))
        .and_then(|file| file.take(MAX_STAT_BYTES + 1).read_to_end(&mut stat))
    {
        Ok(_) => {}
        // Reading a process that has just ended fails with ESRCH.
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    }
    (stat.len() as u64 <= MAX_STAT_BYTES)
        .then(|| parse_linux_stat(&stat, pid))
        .flatten()
        .map(Some)
        .ok_or_else(|| io::Error::other("process status is malformed"))
}

#[cfg(target_os = "linux")]
fn parse_linux_stat(stat: &[u8], expected_pid: i32) -> Option<LinuxStat> {
    fn decimal<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
        std::str::from_utf8(bytes).ok()?.parse().ok()
    }
    let pid_end = stat.iter().position(|byte| *byte == b' ')?;
    if stat.get(pid_end + 1) != Some(&b'(') || decimal(&stat[..pid_end]) != Some(expected_pid) {
        return None;
    }
    // The command name may contain anything, including ") ".
    let fields_start = stat.windows(2).rposition(|window| window == b") ")? + 2;
    if fields_start <= pid_end + 2 {
        return None;
    }
    let mut fields = stat[fields_start..]
        .split(u8::is_ascii_whitespace)
        .filter(|field| !field.is_empty());
    let [state] = fields.next()? else {
        return None;
    };
    Some(LinuxStat {
        state: *state,
        group: decimal(fields.nth(1)?)?,
        threads: decimal(fields.nth(14)?)?,
        started: decimal(fields.nth(1)?)?,
    })
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn group_has_only_zombies(_: rustix::process::Pid) -> io::Result<bool> {
    Ok(false)
}

#[cfg(windows)]
struct Tree {
    /// Cleared once nothing runs in it. Nobody can open the job of an earlier run again.
    job: Option<std::os::windows::io::OwnedHandle>,
    attached: bool,
}

#[cfg(windows)]
impl Tree {
    fn prepare(command: &mut Command) -> io::Result<Self> {
        use std::os::windows::io::FromRawHandle as _;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};

        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw.cast()) };
        let tree = Self {
            job: Some(job),
            attached: false,
        };
        tree.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
        Ok(tree)
    }

    fn limit(&self, flags: u32) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        let Some(job) = self.raw_job() else {
            return Ok(());
        };
        let configured = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn raw_job(&self) -> Option<windows_sys::Win32::Foundation::HANDLE> {
        use std::os::windows::io::AsRawHandle as _;
        self.job.as_ref().map(|job| job.as_raw_handle().cast())
    }

    fn attach(&mut self, child: &Child) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let (job, process) = self
            .raw_job()
            .zip(child.raw_handle())
            .ok_or_else(|| io::Error::other("process identity unavailable"))?;
        if unsafe { AssignProcessToJobObject(job, process.cast()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        self.attached = true;
        // Assignment precedes the first instruction, so no child escapes the job.
        if unsafe { ntapi::ntpsapi::NtResumeProcess(process.cast()) } < 0 {
            return Err(io::Error::other("contained process could not resume"));
        }
        Ok(())
    }

    fn terminate(&mut self) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        let Some(job) = self.raw_job().filter(|_| self.attached) else {
            return Ok(());
        };
        if unsafe { TerminateJobObject(job, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn settled(&mut self) -> io::Result<bool> {
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
            QueryInformationJobObject,
        };
        let Some(job) = self.raw_job().filter(|_| self.attached) else {
            return Ok(true);
        };
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let read = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        if accounting.ActiveProcesses != 0 {
            return Ok(false);
        }
        self.job = None;
        Ok(true)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn a_program_from_outside_gets_only_what_the_player_had_set() {
        let rest = |paths: &str| {
            without_folder(OsStr::new(paths), Path::new("/tmp/.mount_axial"))
                .map(|rest| rest.into_string().unwrap())
        };
        assert_eq!(
            rest("/tmp/.mount_axial/usr/lib/:/tmp/.mount_axial/lib:/opt/mine:"),
            Some("/opt/mine".into())
        );
        assert_eq!(rest("/tmp/.mount_axial//usr/lib:"), Some(String::new()));
        assert_eq!(rest("/usr/bin::/tmp/.mount_axial-other"), None);
    }

    async fn spawn_ready(script: &str) -> (OwnedProcess, ProcessOutput) {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        let Ok((process, mut output)) = OwnedProcess::spawn(command) else {
            panic!("fixture spawn");
        };
        let mut ready = [0; 6];
        tokio::time::timeout(Duration::from_secs(5), output.stdout.read_exact(&mut ready))
            .await
            .expect("ready timeout")
            .expect("ready line");
        assert_eq!(&ready, b"ready\n");
        (process, output)
    }

    async fn settle(process: &mut OwnedProcess) {
        tokio::time::timeout(Duration::from_secs(10), process.settle())
            .await
            .expect("tree must settle");
    }

    #[tokio::test]
    async fn group_termination_drains_descendant_owned_output() {
        let (mut process, mut output) = spawn_ready("sleep 60 & printf 'ready\\n'; wait").await;
        settle(&mut process).await;
        let mut remainder = Vec::new();
        tokio::time::timeout(
            Duration::from_secs(1),
            output.stdout.read_to_end(&mut remainder),
        )
        .await
        .expect("stdout drained")
        .expect("stdout EOF");
        assert!(process.has_ended().unwrap() && process.status().is_some());
        assert!(process.tree_settled().unwrap());
    }

    #[tokio::test]
    async fn a_process_that_outlived_its_owner_is_taken_back_and_no_other_one() {
        let (mut process, _output) = spawn_ready("sleep 60 & printf 'ready\\n'; wait").await;
        let identity = ProcessIdentity::of(process.pid().unwrap())
            .unwrap()
            .unwrap();
        process.outlive_owner();
        drop(process);

        let mut other = identity.clone();
        other.started.push('0');
        assert!(OwnedProcess::take_back(&other).is_none());

        drop(OwnedProcess::take_back(&identity).expect("it still runs"));
        let mut process = OwnedProcess::take_back(&identity).expect("it goes on without an owner");
        assert!(!process.tree_settled().unwrap());
        settle(&mut process).await;
        assert_eq!(process.status(), None);
        assert_eq!(ProcessIdentity::of(identity.pid).unwrap(), None);
        assert!(OwnedProcess::take_back(&identity).is_none());
    }

    #[tokio::test]
    async fn leader_exit_does_not_settle_a_live_descendant() {
        let (mut process, _output) = spawn_ready("sleep 60 & printf 'ready\\n'").await;
        tokio::time::timeout(Duration::from_secs(5), process.wait())
            .await
            .unwrap()
            .unwrap();
        for _ in 0..2 {
            assert!(!process.tree_settled().unwrap());
        }
        settle(&mut process).await;
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_stat_parsing_survives_adversarial_process_names() {
        let zombie = b"42 (processor) worker\n\xff) Z 1 42 42 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 7";
        let parsed = LinuxStat {
            state: b'Z',
            group: 42,
            threads: 1,
            started: 7,
        };
        assert_eq!(parse_linux_stat(zombie, 42), Some(parsed));
        assert_eq!(parse_linux_stat(zombie, 43), None);
        assert_eq!(parse_linux_stat(b"malformed", 42), None);
    }
}
