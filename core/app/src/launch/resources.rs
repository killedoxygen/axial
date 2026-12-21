use super::reports::LaunchProofResourceBudget;
use std::path::Path;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, get_current_pid};

const MEMORY_HEADROOM_MB: u64 = 2048;
const DISK_HEADROOM_MB: u64 = 2048;
const MIB: u64 = 1024 * 1024;

pub(super) use crate::system::{HostResources, capture_host};

/// How a launch's maximum heap was decided.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum HeapSource {
    Explicit,
    Automatic,
    /// Host memory could not be sampled; the conventional default was used.
    AutomaticHostUnknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct HeapDecision {
    pub max_mb: i32,
    pub source: HeapSource,
}

/// The heap an Automatic choice aims for when the host has room.
const AUTOMATIC_HEAP_TARGET_MB: u64 = 4096;
/// Automatic when host memory could not be sampled.
const AUTOMATIC_HEAP_UNKNOWN_HOST_MB: i32 = 2048;
/// Memory the operating system, the launcher and each game's off-heap use
/// (metaspace, code cache, direct buffers, natives) keep from automatic heaps.
const AUTOMATIC_HEADROOM_MB: u64 = 1536;
const HEAP_GRANULE_MB: u64 = 256;

/// MetaspaceSize changes a collection threshold without committing memory.
/// Keep a free-memory cushion for transient objects and account for all
/// maximum heaps, including this launch, against the effective limit once.
pub(super) fn has_startup_headroom(host: &HostResources, reserved_mb: u64) -> bool {
    host.available_mb
        .is_some_and(|free| free >= MEMORY_HEADROOM_MB)
        && host
            .capacity_mb
            .is_some_and(|limit| limit.saturating_sub(reserved_mb) >= MEMORY_HEADROOM_MB)
}

/// Decides the maximum heap. Automatic sizes from the effective memory limit
/// less headroom and the heaps other running games reserved, never more than
/// half the host or the target. It does not read available memory, which
/// already excludes those games' resident pages, so nothing is counted twice.
pub(super) fn decide_heap(
    choice: crate::settings::HeapChoice,
    capacity_mb: Option<u64>,
    reserved_by_others_mb: u64,
) -> HeapDecision {
    let floor = crate::settings::HEAP_MIN_MB as u64;
    match (choice, capacity_mb) {
        (crate::settings::HeapChoice::Explicit(max_mb), _) => HeapDecision {
            max_mb,
            source: HeapSource::Explicit,
        },
        (crate::settings::HeapChoice::Automatic, None) => HeapDecision {
            max_mb: AUTOMATIC_HEAP_UNKNOWN_HOST_MB,
            source: HeapSource::AutomaticHostUnknown,
        },
        (crate::settings::HeapChoice::Automatic, Some(total)) => {
            let room = total
                .saturating_sub(AUTOMATIC_HEADROOM_MB)
                .saturating_sub(reserved_by_others_mb);
            let heap = AUTOMATIC_HEAP_TARGET_MB.min(total / 2).min(room);
            let heap = (heap / HEAP_GRANULE_MB * HEAP_GRANULE_MB).max(floor);
            HeapDecision {
                max_mb: i32::try_from(heap).unwrap_or(crate::settings::HEAP_MIN_MB),
                source: HeapSource::Automatic,
            }
        }
    }
}

/// Decides this launch's heap against every other running game's reservation
/// and records it in the process activity ledger in one step. The lease is
/// held for the session's life; concurrent starts never size against the
/// same unreserved memory.
pub(super) fn reserve_heap(
    work: &axial_resource::PhysicalWorkOwner,
    choice: crate::settings::HeapChoice,
    host: &HostResources,
) -> Result<(axial_resource::ActivityLease, HeapDecision), super::coordinator::LaunchError> {
    let mut decision = None;
    let lease = work.begin_activity(
        |ledger| {
            let decided = decide_heap(choice, host.capacity_mb, ledger.reserved_mib);
            decision = Some(decided);
            Ok(decided.max_mb.max(0) as u64)
        },
        super::coordinator::LaunchError::AtCapacity,
    )?;
    Ok((lease, decision.expect("decided under the ledger lock")))
}

fn disk_available_mb(paths: [&Path; 2]) -> Option<u64> {
    paths
        .into_iter()
        .filter_map(|path| available_disk_bytes(&path.canonicalize().ok()?))
        .min()
        .map(|bytes| bytes / MIB)
}

/// First-use volume queries can block for hundreds of milliseconds on macOS.
pub(super) async fn sample_disk(paths: [std::path::PathBuf; 2]) -> Option<u64> {
    tokio::task::spawn_blocking(move || {
        disk_available_mb(paths.each_ref().map(|path| path.as_path()))
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
pub(super) fn capture(
    host: &HostResources,
    sessions: (usize, u64),
    installs: usize,
    memory_mb: i32,
    paths: [&Path; 2],
) -> LaunchProofResourceBudget {
    capture_with_disk(
        host,
        sessions,
        installs,
        memory_mb,
        disk_available_mb(paths),
    )
}

pub(super) fn capture_with_disk(
    host: &HostResources,
    (active_session_count, active_memory_allocation_mb): (usize, u64),
    active_install_count: usize,
    requested_memory_mb: i32,
    launch_disk_available_mb: Option<u64>,
) -> LaunchProofResourceBudget {
    let positive = |value| (value > 0).then_some(value);
    let requested_memory_mb = (requested_memory_mb > 0).then_some(requested_memory_mb);
    let remaining = host
        .capacity_mb
        .zip(requested_memory_mb)
        .map(|(total, requested)| {
            (i128::from(total) - i128::from(active_memory_allocation_mb) - i128::from(requested))
                .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
        });
    let mut process = System::new();
    let launcher_process_memory_mb = get_current_pid().ok().and_then(|pid| {
        process.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory().without_tasks(),
        );
        process
            .process(pid)
            .and_then(|process| positive(process.memory() / MIB))
    });
    let loads = sample_loads();
    LaunchProofResourceBudget {
        host_total_memory_mb: host.total_mb,
        host_available_memory_mb: host.available_mb,
        host_used_memory_mb: host.used_mb,
        host_cpu_threads: host.cpu_threads,
        host_cpu_load_1m_x100: loads[0],
        host_cpu_load_5m_x100: loads[1],
        host_cpu_load_15m_x100: loads[2],
        launcher_process_memory_mb,
        active_session_count,
        active_install_count,
        active_memory_allocation_mb,
        requested_memory_mb,
        estimated_remaining_memory_mb: remaining,
        memory_headroom_mb: MEMORY_HEADROOM_MB,
        memory_pressure: remaining.is_some_and(|remaining| remaining < MEMORY_HEADROOM_MB as i64),
        cpu_pressure: cpu_pressure(host.cpu_threads, active_session_count, loads),
        install_pressure: active_install_count > 0,
        launch_disk_available_mb,
        launch_disk_headroom_mb: DISK_HEADROOM_MB,
        disk_pressure: launch_disk_available_mb
            .is_some_and(|available| available < DISK_HEADROOM_MB),
    }
}

#[cfg(windows)]
fn available_disk_bytes(path: &Path) -> Option<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // The canonical directory is NUL-terminated. Keep the volume-wide free space metric.
    let sampled = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), null_mut(), null_mut(), &mut free) };
    (sampled != 0).then_some(free)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn available_disk_bytes(path: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(path).ok()?;
    disk.f_bavail.checked_mul(disk.f_frsize)
}

#[cfg(target_os = "macos")]
fn available_disk_bytes(path: &Path) -> Option<u64> {
    use core_foundation::{
        array::CFArray,
        base::{CFType, TCFType},
        dictionary::CFDictionary,
        number::CFNumber,
        string::{CFString, CFStringRef},
        url::{CFURL, CFURLCopyResourcePropertiesForKeys, kCFURLVolumeAvailableCapacityKey},
    };
    unsafe extern "C" {
        static kCFURLVolumeAvailableCapacityForImportantUsageKey: CFStringRef;
    }

    let url = CFURL::from_path(path, true)?;
    // These process-lifetime framework constants are retained by their wrappers.
    let important =
        unsafe { CFString::wrap_under_get_rule(kCFURLVolumeAvailableCapacityForImportantUsageKey) };
    let available = unsafe { CFString::wrap_under_get_rule(kCFURLVolumeAvailableCapacityKey) };
    let keys = CFArray::from_CFTypes(&[important.clone(), available.clone()]);
    // The Copy result is owned; a null result carries no capacity observation.
    let properties = unsafe {
        CFURLCopyResourcePropertiesForKeys(
            url.as_concrete_TypeRef(),
            keys.as_concrete_TypeRef(),
            std::ptr::null_mut(),
        )
    };
    if properties.is_null() {
        return None;
    }
    let properties: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(properties) };
    let bytes = |key: &CFString| {
        let value = properties.find(key)?.downcast::<CFNumber>()?.to_i64()?;
        u64::try_from(value).ok()
    };
    let preferred = bytes(&important);
    preferred
        .filter(|value| *value > 0)
        .or_else(|| bytes(&available))
        .or(preferred)
}

fn sample_loads() -> [Option<u64>; 3] {
    #[cfg(unix)]
    let loads = {
        let mut values = [0.0; 3];
        // The native function writes at most the supplied three elements.
        let observed = unsafe { libc::getloadavg(values.as_mut_ptr(), 3) };
        observed_loads(values, observed)
    };
    #[cfg(not(unix))]
    let loads = [None; 3];
    loads
}

// This budget covers bounded file work. Starting a JVM still requires
// separate headroom for its heap, native buffers and deferred collections.
pub(super) fn preparation_headroom(host: &HostResources) -> Option<bool> {
    let limit = host.capacity_mb?;
    let reserve = (limit / 8).clamp(512, 1536);
    Some(limit >= 2048 && host.available_mb? >= reserve)
}

pub(crate) fn host_pressure() -> axial_resource::HostPressure {
    let host = capture_host();
    #[cfg(windows)]
    let busy = windows_cpu_busy();
    #[cfg(not(windows))]
    let busy = cpu_pressure(host.cpu_threads, 0, sample_loads());
    #[cfg(target_os = "macos")]
    let memory_normal = normal_memory_pressure();
    #[cfg(not(target_os = "macos"))]
    let memory_normal = None;
    classify_pressure(&host, busy, memory_normal)
}

// Compression can drive the available-byte estimate to zero even while
// macOS reports normal pressure. Never substitute this hint for a byte count.
#[cfg(target_os = "macos")]
fn normal_memory_pressure() -> Option<bool> {
    let mut level = 0u32;
    let mut size = size_of_val(&level);
    // XNU returns a dispatch pressure level as a 32-bit integer.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            std::ptr::from_mut(&mut level).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (result == 0 && size == size_of_val(&level)).then_some(level == 1)
}

fn classify_pressure(
    host: &HostResources,
    busy: bool,
    memory_normal: Option<bool>,
) -> axial_resource::HostPressure {
    use axial_resource::HostPressure;
    if busy || memory_normal == Some(false) {
        HostPressure::High
    } else if preparation_headroom(host) != Some(false) {
        HostPressure::Normal
    } else if memory_normal == Some(true)
        && matches!(host.capacity_mb, Some(4096..))
        && matches!(host.cpu_threads, Some(4..))
    {
        HostPressure::LowReserve
    } else if matches!(host.available_mb, Some(1024..))
        && matches!(host.capacity_mb, Some(2048..))
        && matches!(host.cpu_threads, Some(4..))
    {
        HostPressure::LimitedMemory
    } else {
        HostPressure::High
    }
}

#[cfg(windows)]
fn windows_cpu_busy() -> bool {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};
    static LAST: std::sync::Mutex<Option<(u64, u64)>> = std::sync::Mutex::new(None);
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    // All outputs are writable for the call. Kernel time includes idle time.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return false;
    }
    let idle = ticks(idle);
    let total = ticks(kernel).saturating_add(ticks(user));
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((old_idle, old_total)) = last.replace((idle, total)) else {
        return false;
    };
    idle >= old_idle && (idle - old_idle).saturating_mul(10) < total.saturating_sub(old_total)
}

fn cpu_pressure(threads: Option<usize>, sessions: usize, loads: [Option<u64>; 3]) -> bool {
    let Some(threads) = threads.filter(|threads| *threads > 0) else {
        return false;
    };
    let (session_limit, load_percent) = if threads <= 4 {
        (1, 75)
    } else if threads <= 8 {
        (2, 85)
    } else {
        (4, 95)
    };
    sessions >= session_limit
        || loads.into_iter().flatten().next().is_some_and(|load| {
            load >= u64::try_from(threads)
                .unwrap_or(u64::MAX / 100)
                .saturating_mul(load_percent)
        })
}

#[cfg(any(unix, test))]
fn observed_loads(values: [f64; 3], count: i32) -> [Option<u64>; 3] {
    std::array::from_fn(|index| {
        ((0..=3).contains(&count) && index < count as usize)
            .then(|| load_x100(values[index]))
            .flatten()
    })
}

#[cfg(any(unix, test))]
fn load_x100(value: f64) -> Option<u64> {
    (value.is_finite() && value >= 0.0)
        .then(|| (value * 100.0).round().clamp(0.0, u64::MAX as f64) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires the isolated native capacity probe"]
    fn native_capacity_observation_retains_failure_zero_and_reclaimable_space() {
        let mode = std::env::var("AXIAL_CAPACITY_PROBE").expect("native probe mode required");
        let expected = match mode.as_str() {
            "missing" | "negative" | "wrong_type" | "failure" => None,
            "zero" | "important_zero_only" => Some(0),
            "important" => Some(4096),
            "fallback" | "missing_important" => Some(2048),
            _ => panic!("unknown native probe mode"),
        };
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let budget = capture(&capture_host(), (0, 0), 0, 2048, [root.path(), root.path()]);
        assert_eq!(budget.launch_disk_available_mb, expected);
        assert_eq!(
            budget.disk_pressure,
            expected.is_some_and(|value| value < 2048)
        );
        let payload = serde_json::to_value(budget).unwrap();
        assert_eq!(
            payload.get("launch_disk_available_mb"),
            expected.map(serde_json::Value::from).as_ref()
        );
    }

    #[cfg(target_os = "linux")]
    fn run_observation_child(test: &str, marker: &str) {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env(marker, "1")
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    child.wait().expect("observation child must be reaped");
                    panic!("{test} child timed out or could not be observed");
                }
            }
        };
        assert!(status.success(), "{test} child failed: {status}");
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn disk_observation_failure_is_not_reported_as_available_capacity() {
        use std::os::unix::ffi::OsStrExt;

        const CHILD: &str = "AXIAL_DISK_DENIAL_FIXTURE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_observation_child(
                "launch::resources::tests::disk_observation_failure_is_not_reported_as_available_capacity",
                CHILD,
            );
            return;
        }

        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = std::ffi::CString::new(root.path().as_os_str().as_bytes()).unwrap();
        let native_sample = || {
            let mut observation = std::mem::MaybeUninit::<libc::statvfs>::uninit();
            // The canonical fixture path and output storage outlive this native call.
            let result = unsafe { libc::statvfs(path.as_ptr(), observation.as_mut_ptr()) };
            if result == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error().raw_os_error())
            }
        };
        native_sample().expect("fixture filesystem must be observable before denial");
        let host = capture_host();
        let before = capture(&host, (0, 0), 0, 2048, [root.path(), root.path()]);
        assert!(
            before.launch_disk_available_mb.is_some(),
            "fixture filesystem must have a reported disk sample before denial"
        );

        let instruction = |code: u32, jt, jf, k| libc::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        };
        let mut filter = [
            instruction(
                libc::BPF_LD | libc::BPF_W | libc::BPF_ABS,
                0,
                0,
                std::mem::offset_of!(libc::seccomp_data, nr) as u32,
            ),
            instruction(
                libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
                2,
                0,
                libc::SYS_statfs as u32,
            ),
            instruction(
                libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
                1,
                0,
                libc::SYS_fstatfs as u32,
            ),
            instruction(libc::BPF_RET | libc::BPF_K, 0, 0, libc::SECCOMP_RET_ALLOW),
            instruction(
                libc::BPF_RET | libc::BPF_K,
                0,
                0,
                libc::SECCOMP_RET_ERRNO | libc::EIO as u32,
            ),
        ];
        let program = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        // No TSYNC: only this isolated helper thread is restricted until it exits.
        assert_eq!(
            unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) },
            0,
            "disk-denial fixture could not disable privilege gains"
        );
        assert_eq!(
            unsafe {
                libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &program as *const libc::sock_fprog,
                    0,
                    0,
                )
            },
            0,
            "disk-denial fixture requires an available seccomp filter"
        );
        let denied_before = native_sample();
        let budget = capture(&host, (0, 0), 0, 2048, [root.path(), root.path()]);
        let denied_after = native_sample();
        root.close().unwrap();
        assert_eq!(denied_before, Err(Some(libc::EIO)));
        assert_eq!(denied_after, Err(Some(libc::EIO)));
        assert_eq!(
            budget.launch_disk_available_mb, None,
            "confirmed native disk-observation failure must not become a capacity sample"
        );
        assert!(!budget.disk_pressure);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn descriptor_exhaustion_retains_native_load_availability() {
        const CHILD: &str = "AXIAL_LOAD_DENIAL_FIXTURE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            run_observation_child(
                "launch::resources::tests::descriptor_exhaustion_retains_native_load_availability",
                CHILD,
            );
            return;
        }

        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let host = capture_host();
        let loads = |budget: &LaunchProofResourceBudget| {
            [
                budget.host_cpu_load_1m_x100,
                budget.host_cpu_load_5m_x100,
                budget.host_cpu_load_15m_x100,
            ]
        };
        let before = capture(&host, (0, 0), 0, 2048, [root.path(), root.path()]);
        assert!(loads(&before).into_iter().all(|load| load.is_some()));
        assert!(!std::fs::read_to_string("/proc/loadavg").unwrap().is_empty());
        let mut original = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut original) },
            0
        );
        let denied = libc::rlimit {
            rlim_cur: 0,
            rlim_max: original.rlim_max,
        };
        // Only this isolated child's soft limit changes, after sampler initialization.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &denied) }, 0);
        let observation = std::panic::catch_unwind(|| {
            let open_error = std::fs::File::open("/proc/loadavg")
                .err()
                .and_then(|error| error.raw_os_error());
            let mut values = [0.0; 3];
            let observed = unsafe { libc::getloadavg(values.as_mut_ptr(), 3) };
            let budget = (open_error == Some(libc::EMFILE))
                .then(|| capture(&host, (0, 0), 0, 2048, [root.path(), root.path()]));
            (open_error, observed, budget)
        });
        assert_eq!(
            unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &original) },
            0
        );
        let (open_error, observed, budget) =
            observation.expect("resource capture panicked during denial");
        assert_eq!(open_error, Some(libc::EMFILE));
        let budget = budget.expect("capture requires the confirmed load-read denial");
        assert_eq!(
            loads(&budget).map(|load| load.is_some()),
            std::array::from_fn(|index| index < observed.max(0) as usize),
            "file-read failure alone does not establish native sampler unavailability"
        );
        let after = capture(&host, (0, 0), 0, 2048, [root.path(), root.path()]);
        assert!(loads(&after).into_iter().all(|load| load.is_some()));
    }

    #[test]
    fn native_load_count_preserves_zero_and_omits_unobserved_slots() {
        for (count, expected) in [
            (-1, [None; 3]),
            (0, [None; 3]),
            (1, [Some(0), None, None]),
            (2, [Some(0), Some(123), None]),
            (3, [Some(0), Some(123), Some(250)]),
            (4, [None; 3]),
        ] {
            assert_eq!(observed_loads([0.0, 1.234, 2.5], count), expected);
        }
        assert_eq!(
            observed_loads([f64::NAN, f64::INFINITY, -1.0], 3),
            [None; 3]
        );
    }

    #[test]
    fn automatic_memory_uses_inherited_limits_without_changing_host_observations() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = dir.path();
        let group = root.join("parent/child");
        std::fs::create_dir_all(&group).unwrap();
        let read = || crate::system::group_limit_mb("1:cpu:/another\n0::/parent/child\n", root);
        let limit = group.join("memory.max");
        std::fs::write(&limit, "max\n").unwrap();
        assert_eq!(read(), None);
        std::fs::write(root.join("parent/memory.max"), (3072 * MIB).to_string()).unwrap();
        assert_eq!(read(), Some(3072));
        std::fs::write(&limit, (6144 * MIB).to_string()).unwrap();
        let host = HostResources::sample(8192, 0, 8192, read());
        assert_eq!(host.capacity_mb, Some(3072));
        let heap = decide_heap(crate::settings::HeapChoice::Automatic, host.capacity_mb, 0);
        assert_eq!(heap.max_mb, 1536);
        let budget = capture(&host, (0, 0), 0, heap.max_mb, [root; 2]);
        assert_eq!(budget.host_total_memory_mb, Some(8192));
        assert_eq!(budget.estimated_remaining_memory_mb, Some(1536));
        assert_eq!(budget.host_available_memory_mb, Some(0));
        assert_eq!(
            serde_json::to_value(&budget).unwrap()["host_available_memory_mb"],
            0
        );
        std::fs::write(&limit, "0").unwrap();
        assert_eq!(read(), Some(0));
        assert_eq!(
            crate::system::group_limit_mb("0::/../parent/child", &root.join("parent")),
            None
        );
    }

    #[test]
    fn automatic_heaps_size_from_total_less_headroom_and_other_reservations() {
        use crate::settings::HeapChoice::{Automatic, Explicit};
        for (total, reserved, expected) in [
            (24_576, 0, 4096),
            (24_576, 18_432, 4096),
            (24_576, 20_480, 2560),
            (24_576, 24_000, 512),
            (6_144, 0, 3072),
            (6_144, 2_048, 2560),
            (1_536, 0, 512),
            (1_024, 0, 512),
        ] {
            let decided = decide_heap(Automatic, Some(total), reserved);
            assert_eq!(decided.source, HeapSource::Automatic);
            assert_eq!(decided.max_mb, expected, "{total} {reserved}");
        }
        assert_eq!(
            decide_heap(Automatic, None, 0),
            HeapDecision {
                max_mb: 2048,
                source: HeapSource::AutomaticHostUnknown
            }
        );
        assert_eq!(
            decide_heap(Explicit(16_384), Some(4096), 8192),
            HeapDecision {
                max_mb: 16_384,
                source: HeapSource::Explicit
            }
        );
    }

    #[test]
    fn startup_headroom_requires_both_free_memory_and_unreserved_capacity() {
        let room = |total, free, limit, reserved| {
            has_startup_headroom(&HostResources::sample(total, free, 0, limit), reserved)
        };
        assert!(room(16384, 2048, Some(10240), 8192));
        assert!(!room(16384, 2047, None, 4096));
        assert!(!room(16384, 0, None, 4096));
        assert!(!room(16384, 12288, Some(10239), 8192));
        assert!(!room(16384, 12288, None, 16384));
        assert!(!room(0, 0, Some(16384), 4096));
    }

    #[test]
    fn concurrent_automatic_reservations_never_size_against_the_same_memory() {
        let host = HostResources::sample(9728, 0, 0, None);
        let work = axial_resource::PhysicalWorkOwner::isolated_for_test();
        let automatic = crate::settings::HeapChoice::Automatic;
        let (first, a) = reserve_heap(&work, automatic, &host).unwrap();
        let (second, b) = reserve_heap(&work, automatic, &host).unwrap();
        assert_eq!((a.max_mb, b.max_mb), (4096, 4096));
        let (third, c) = reserve_heap(&work, automatic, &host).unwrap();
        assert_eq!(
            c.max_mb, 512,
            "the third start sees both earlier reservations"
        );
        assert_eq!(work.activity().reserved_mib, 4096 + 4096 + 512);
        drop(third);
        drop((first, second));
    }

    #[test]
    fn resource_snapshot_preserves_overcommit_and_unknown_observations() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let host = HostResources::sample(4096, 1024, 3072, Some(8192));
        let budget = capture(&host, (2, 2048), 1, 4096, [root.path(), root.path()]);
        assert!(budget.launch_disk_available_mb.is_some());
        assert_eq!(budget.host_total_memory_mb, Some(4096));
        assert_eq!(budget.host_available_memory_mb, Some(1024));
        assert_eq!(budget.host_used_memory_mb, Some(3072));
        assert_eq!(budget.host_cpu_threads, None);
        assert_eq!(budget.estimated_remaining_memory_mb, Some(-2048));
        assert_eq!(budget.active_session_count, 2);
        assert_eq!(budget.active_memory_allocation_mb, 2048);
        assert!(budget.memory_pressure && budget.install_pressure && !budget.cpu_pressure);
        let missing = root.path().join("missing");
        let host = HostResources::sample(0, 1024, 1024, None);
        let mut budget = capture(&host, (0, 0), 0, 0, [&missing, &missing]);
        assert_eq!(budget.host_total_memory_mb, None);
        assert_eq!(budget.host_available_memory_mb, None);
        assert_eq!(budget.host_used_memory_mb, None);
        assert_eq!(budget.requested_memory_mb, None);
        assert_eq!(budget.estimated_remaining_memory_mb, None);
        assert_eq!(budget.launch_disk_available_mb, None);
        assert!(
            !budget.memory_pressure
                && !budget.cpu_pressure
                && !budget.install_pressure
                && !budget.disk_pressure
        );
        [
            budget.host_cpu_load_1m_x100,
            budget.host_cpu_load_5m_x100,
            budget.host_cpu_load_15m_x100,
        ] = observed_loads([0.0, 1.0, 2.0], 1);
        let payload = serde_json::to_value(budget).unwrap();
        assert_eq!(payload["host_cpu_load_1m_x100"], 0);
        assert!(payload.get("host_cpu_load_5m_x100").is_none());
        assert!(payload.get("host_cpu_load_15m_x100").is_none());
    }

    #[test]
    fn preparation_scales_to_available_memory_without_relaxing_heap_headroom() {
        let small = HostResources::sample(4096, 768, 3328, None);
        assert_eq!(preparation_headroom(&small), Some(true));
        assert!(!has_startup_headroom(&small, 0));
        let limited = HostResources::sample(32768, 16384, 16384, Some(1024));
        assert_eq!(preparation_headroom(&limited), Some(false));
        let empty = HostResources::sample(8192, 0, 8192, None);
        assert_eq!(preparation_headroom(&empty), Some(false));
        let unknown = HostResources::sample(0, 0, 0, None);
        assert_eq!(preparation_headroom(&unknown), None);
    }

    #[test]
    fn limited_memory_defers_preparation_but_keeps_bounded_reads_available() {
        use axial_resource::HostPressure;
        let mut host = HostResources::sample(24576, 1473, 0, None);
        host.cpu_threads = Some(10);
        assert_eq!(preparation_headroom(&host), Some(false));
        assert_eq!(
            classify_pressure(&host, false, None),
            HostPressure::LimitedMemory
        );
        assert_eq!(classify_pressure(&host, true, None), HostPressure::High);
        host.cpu_threads = Some(2);
        assert_eq!(classify_pressure(&host, false, None), HostPressure::High);
        host.cpu_threads = Some(10);
        host.available_mb = Some(1023);
        assert_eq!(classify_pressure(&host, false, None), HostPressure::High);
        host.available_mb = Some(0);
        assert_eq!(preparation_headroom(&host), Some(false));
        assert_eq!(
            classify_pressure(&host, false, Some(true)),
            HostPressure::LowReserve
        );
        assert_eq!(
            classify_pressure(&host, true, Some(true)),
            HostPressure::High
        );
        assert_eq!(classify_pressure(&host, false, None), HostPressure::High);
        host.available_mb = Some(1536);
        assert_eq!(
            classify_pressure(&host, false, Some(false)),
            HostPressure::High
        );
        assert_eq!(classify_pressure(&host, false, None), HostPressure::Normal);
    }

    #[test]
    fn cpu_pressure_retains_thread_tiers_and_first_observed_load() {
        for (threads, sessions, threshold) in [(4, 1, 300), (8, 2, 680), (16, 4, 1520)] {
            assert!(!cpu_pressure(Some(threads), sessions - 1, [None; 3]));
            assert!(cpu_pressure(Some(threads), sessions, [None; 3]));
            assert!(!cpu_pressure(
                Some(threads),
                0,
                [Some(threshold - 1), Some(threshold), None]
            ));
            assert!(cpu_pressure(
                Some(threads),
                0,
                [None, Some(threshold), None]
            ));
        }
        assert!(!cpu_pressure(None, 10, [Some(1000); 3]));
        assert!(!cpu_pressure(Some(0), 10, [Some(1000); 3]));
    }
}
