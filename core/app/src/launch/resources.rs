const MEMORY_HEADROOM_MB: u64 = 2048;

use super::prepare::Memory;
pub(super) use crate::system::{HostResources, capture_host};
use std::sync::Arc;

/// The heap an Automatic choice aims for when the host has room.
const AUTOMATIC_HEAP_TARGET_MB: u64 = 4096;
/// The same for a large pack, more than 100 mods. Some ran out of memory with 4 GB.
const LARGE_PACK_HEAP_TARGET_MB: u64 = 6144;
/// Automatic when host memory could not be sampled.
const AUTOMATIC_HEAP_UNKNOWN_HOST_MB: i32 = 2048;
/// Memory the operating system, the launcher and each game's off-heap use
/// (metaspace, code cache, direct buffers, natives) keep from automatic heaps.
const AUTOMATIC_HEADROOM_MB: u64 = 1536;
const HEAP_GRANULE_MB: u64 = 256;
/// What has to be left beside the heaps and the files of a prepared start on a disk with moving
/// parts. The game itself needs nearly as much there: 39 mods about 1,750 MB a minute after they
/// entered a world, and 2,200 after ten. With less, the system moves parts of the game to the
/// disk, which brings them back while somebody plays. The cause is the fast start itself: 39 mods
/// stood still as long with our files already in memory and not counted. Only 12 mods with
/// 2,400 MB did better without them. This only shows in long flights over new land. With 4 GB,
/// 12 and 39 mods stood still for longer than after an ordinary start, and with 2,201 MB left,
/// 39 mods never did for more than 4 seconds. Windows was not measured. That it leaves a game
/// 2,400 MB of 4 GB is an estimate.
const PREPARED_ROOM_MB: u64 = 2_000;

/// A computer with 4 GB reports less than this, one with 6 GB about 5,900.
const SMALL_HOST_MB: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Room {
    Enough,
    /// The computer has 4 GB.
    Little,
    /// It has 4 GB, and the game has to give back what it does not need.
    Careful,
}

/// How a game has to treat the memory of this computer. Who sets the memory or options of Java
/// decides alone whether it is careful. On Windows a fast start did not make a game stand still
/// for longer, and with 12 mods being careful only made its pictures slower. A Mac was not
/// measured.
pub(super) fn room(settings: &crate::settings::EffectiveLaunchSettings) -> Room {
    let careful = cfg!(target_os = "linux")
        && settings.heap == crate::settings::HeapChoice::Automatic
        && settings.extra_jvm_args.trim().is_empty();
    match is_small_host(capture_host().capacity_mb) {
        false => Room::Enough,
        true if careful => Room::Careful,
        true => Room::Little,
    }
}

fn is_small_host(capacity_mb: Option<u64>) -> bool {
    capacity_mb.is_some_and(|limit| limit < SMALL_HOST_MB)
}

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

/// Decides the maximum heap in MiB. Automatic sizes from the effective memory limit
/// less headroom and the heaps other running games reserved, never more than
/// half the host or the target. It does not read available memory, which
/// already excludes those games' resident pages, so nothing is counted twice.
pub(super) fn decide_heap(
    choice: crate::settings::HeapChoice,
    capacity_mb: Option<u64>,
    reserved_by_others_mb: u64,
    mods: usize,
) -> i32 {
    let floor = crate::settings::HEAP_MIN_MB as u64;
    match (choice, capacity_mb) {
        (crate::settings::HeapChoice::Explicit(max_mb), _) => max_mb,
        (crate::settings::HeapChoice::Automatic, None) => AUTOMATIC_HEAP_UNKNOWN_HOST_MB,
        (crate::settings::HeapChoice::Automatic, Some(total)) => {
            let room = total
                .saturating_sub(AUTOMATIC_HEADROOM_MB)
                .saturating_sub(reserved_by_others_mb);
            let target = if mods > 100 {
                LARGE_PACK_HEAP_TARGET_MB
            } else {
                AUTOMATIC_HEAP_TARGET_MB
            };
            let heap = target.min(total / 2).min(room);
            let heap = (heap / HEAP_GRANULE_MB * HEAP_GRANULE_MB).max(floor);
            i32::try_from(heap).unwrap_or(crate::settings::HEAP_MIN_MB)
        }
    }
}

pub(super) fn crowds_out(host: &HostResources, reserved_mb: u64, files: u64) -> bool {
    host.capacity_mb
        .is_some_and(|limit| limit.saturating_sub(reserved_mb + (files >> 20)) < PREPARED_ROOM_MB)
}

/// Decides this launch's heap against every other running game's reservation
/// and records it in the process activity ledger in one step. The lease is
/// held for the session's life; concurrent starts never size against the
/// same unreserved memory.
pub(super) fn reserve_heap(
    work: &axial_resource::PhysicalWorkOwner,
    choice: crate::settings::HeapChoice,
    host: &HostResources,
    mods: usize,
) -> Memory {
    let mut heap = 0;
    let lease = work.begin_activity(|ledger| {
        heap = decide_heap(choice, host.capacity_mb, ledger.reserved_mib, mods);
        heap.max(0) as u64
    });
    Memory {
        activity: Arc::new(lease),
        heap,
    }
}

/// The load of the last minute.
#[cfg(not(windows))]
fn load() -> Option<f64> {
    let mut values = [0.0];
    // The native function writes at most the one supplied element.
    let observed = unsafe { libc::getloadavg(values.as_mut_ptr(), 1) };
    (observed == 1).then_some(values[0])
}

// This budget covers bounded file work. Starting a JVM still requires
// separate headroom for its heap, native buffers and deferred collections.
pub(super) fn preparation_headroom(host: &HostResources) -> Option<bool> {
    let limit = host.capacity_mb?;
    let reserve = (limit / 8).clamp(512, 1536);
    Some(limit >= 2048 && host.available_mb? >= reserve)
}

/// Whether the games leave no memory to what is prepared while nobody waits for it.
pub(super) fn is_tight(host: &HostResources, reserved_mb: u64) -> bool {
    host.capacity_mb
        .is_some_and(|limit| limit.saturating_sub(reserved_mb) < MEMORY_HEADROOM_MB)
        || preparation_headroom(host) == Some(false)
}

pub(crate) fn host_pressure() -> axial_resource::HostPressure {
    let host = capture_host();
    #[cfg(windows)]
    let busy = windows_cpu_busy();
    #[cfg(not(windows))]
    let busy = is_busy(host.cpu_threads, load());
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

#[cfg(any(not(windows), test))]
fn is_busy(threads: Option<usize>, load: Option<f64>) -> bool {
    let share = match threads {
        None | Some(0) => return false,
        Some(..=4) => 0.75,
        Some(..=8) => 0.85,
        Some(_) => 0.95,
    };
    threads
        .zip(load)
        .is_some_and(|(threads, load)| load >= threads as f64 * share)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        std::fs::write(root.join("parent/memory.max"), (3072_u64 << 20).to_string()).unwrap();
        assert_eq!(read(), Some(3072));
        std::fs::write(&limit, (6144_u64 << 20).to_string()).unwrap();
        let host = HostResources::sample(8192, 0, read());
        assert_eq!(host.capacity_mb, Some(3072));
        let heap = decide_heap(
            crate::settings::HeapChoice::Automatic,
            host.capacity_mb,
            0,
            0,
        );
        assert_eq!(heap, 1536);
        assert_eq!(host.available_mb, Some(0));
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
            let decided = decide_heap(Automatic, Some(total), reserved, 100);
            assert_eq!(decided, expected, "{total} {reserved}");
        }
        assert_eq!(decide_heap(Automatic, None, 0, 101), 2048);
        assert_eq!(decide_heap(Explicit(16_384), Some(4096), 8192, 101), 16_384);
    }

    #[test]
    fn only_a_computer_with_four_gigabytes_is_small() {
        for (total, expected) in [(3_700, true), (4_096, true), (5_700, false), (7_900, false)] {
            assert_eq!(is_small_host(Some(total)), expected, "{total}");
        }
        assert!(!is_small_host(None));
    }

    #[test]
    fn prepared_files_crowd_out_a_game_with_little_memory() {
        for (total, reserved, files, expected) in [
            // 4 GB: vanilla, then 12, 39, 143 and 280 mods.
            (3_900, 1_792, 285, true),
            (3_900, 1_792, 590, true),
            (3_900, 1_792, 883, true),
            (3_900, 1_792, 945, true),
            (3_900, 1_792, 1_669, true),
            // 6 GB: the same.
            (5_900, 2_816, 285, false),
            (5_900, 2_816, 590, false),
            (5_900, 2_816, 883, false),
            (5_900, 2_816, 945, false),
            (5_900, 2_816, 1_669, true),
            // 8 GB: 280 mods, and 12 beside another game.
            (7_900, 3_840, 1_669, false),
            (7_900, 6_144, 590, true),
            (15_900, 6_144, 1_669, false),
        ] {
            let host = HostResources::sample(total, 0, None);
            let crowded = crowds_out(&host, reserved, files << 20);
            assert_eq!(crowded, expected, "{total} {reserved} {files}");
        }
    }

    #[test]
    fn a_large_pack_gets_more_memory_but_never_more_than_half() {
        use crate::settings::HeapChoice::Automatic;
        for (total, reserved, expected) in [
            (24_576, 0, 6144),
            (12_288, 0, 6144),
            (8_192, 0, 4096),
            (24_576, 20_480, 2560),
        ] {
            let decided = decide_heap(Automatic, Some(total), reserved, 101);
            assert_eq!(decided, expected, "{total} {reserved}");
        }
    }

    #[test]
    fn startup_headroom_requires_both_free_memory_and_unreserved_capacity() {
        let room = |total, free, limit, reserved| {
            has_startup_headroom(&HostResources::sample(total, free, limit), reserved)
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
        let host = HostResources::sample(9728, 0, None);
        let work = axial_resource::PhysicalWorkOwner::isolated_for_test();
        let automatic = crate::settings::HeapChoice::Automatic;
        let first = reserve_heap(&work, automatic, &host, 0);
        let second = reserve_heap(&work, automatic, &host, 0);
        assert_eq!((first.heap, second.heap), (4096, 4096));
        let third = reserve_heap(&work, automatic, &host, 0);
        assert_eq!(third.heap, 512, "it sees both earlier reservations");
        assert_eq!(work.activity().reserved_mib, 4096 + 4096 + 512);
    }

    #[test]
    fn preparation_scales_to_available_memory_without_relaxing_heap_headroom() {
        let small = HostResources::sample(4096, 768, None);
        assert_eq!(preparation_headroom(&small), Some(true));
        assert!(!has_startup_headroom(&small, 0));
        let limited = HostResources::sample(32768, 16384, Some(1024));
        assert_eq!(preparation_headroom(&limited), Some(false));
        let empty = HostResources::sample(8192, 0, None);
        assert_eq!(preparation_headroom(&empty), Some(false));
        let unknown = HostResources::sample(0, 0, None);
        assert_eq!(preparation_headroom(&unknown), None);
        let host = HostResources::sample(8192, 4096, None);
        for (host, reserved, expected) in [
            (&host, 6144, false),
            (&host, 6145, true),
            (&empty, 0, true),
            (&unknown, 6145, false),
        ] {
            assert_eq!(is_tight(host, reserved), expected);
        }
    }

    #[test]
    fn limited_memory_defers_preparation_but_keeps_bounded_reads_available() {
        use axial_resource::HostPressure;
        let mut host = HostResources::sample(24576, 1473, None);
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
    fn a_small_computer_is_busy_sooner() {
        for (threads, load) in [(4, 3.0), (8, 6.8), (16, 15.2)] {
            assert!(!is_busy(Some(threads), Some(load - 0.1)));
            assert!(is_busy(Some(threads), Some(load)));
            assert!(!is_busy(Some(threads), None));
        }
        assert!(!is_busy(None, Some(10.0)) && !is_busy(Some(0), Some(10.0)));
    }
}
