//! Host memory facts and the retained manual allocation recommendations.

use serde::Serialize;
use std::path::Path;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use ts_rs::TS;

const MIB: u64 = 1024 * 1024;

pub(crate) struct HostResources {
    pub(crate) total_mb: Option<u64>,
    pub(crate) available_mb: Option<u64>,
    pub(crate) used_mb: Option<u64>,
    pub(crate) cpu_threads: Option<usize>,
    pub(crate) capacity_mb: Option<u64>,
}

impl HostResources {
    pub(crate) fn sample(total: u64, available: u64, used: u64, limit: Option<u64>) -> Self {
        // A missing total invalidates the sample. Zero available memory is real.
        let total_mb = (total > 0).then_some(total);
        Self {
            total_mb,
            available_mb: total_mb.map(|_| available),
            used_mb: total_mb.map(|_| used),
            capacity_mb: total_mb.into_iter().chain(limit).min(),
            cpu_threads: None,
        }
    }
}

/// Whether a process that this user can see works in `folder`.
pub(crate) fn process_works_in(folder: &Path) -> bool {
    let Ok(folder) = std::fs::canonicalize(folder) else {
        return false;
    };
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_cwd(UpdateKind::Always),
    );
    system
        .processes()
        .values()
        .filter_map(|process| process.cwd())
        .any(|cwd| {
            cwd.file_name() == folder.file_name()
                && std::fs::canonicalize(cwd).is_ok_and(|cwd| cwd == folder)
        })
}

pub(crate) fn capture_host() -> HostResources {
    let mut host = System::new();
    host.refresh_memory();
    #[cfg(target_os = "linux")]
    let limit = std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|groups| group_limit_mb(&groups, Path::new("/sys/fs/cgroup")));
    #[cfg(not(target_os = "linux"))]
    let limit = None;
    let mut sample = HostResources::sample(
        host.total_memory() / MIB,
        host.available_memory() / MIB,
        host.used_memory() / MIB,
        limit,
    );
    sample.cpu_threads = std::thread::available_parallelism().ok().map(usize::from);
    sample
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn group_limit_mb(membership: &str, root: &Path) -> Option<u64> {
    let relative = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))?;
    let group = Path::new(relative);
    if !group
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    // cgroup v2 enforces the tightest memory.max, including enclosing slices.
    group
        .ancestors()
        .take(64)
        .filter_map(|path| {
            let value = std::fs::read_to_string(root.join(path).join("memory.max")).ok()?;
            value.trim().parse::<u64>().ok()
        })
        .min()
        .map(|bytes| bytes / MIB)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct SystemResourceResponse {
    pub total_memory_mb: u64,
    pub recommended_min_mb: u64,
    pub recommended_max_mb: u64,
    pub max_allocatable_gb: u64,
}

/// A synchronous host query; HTTP callers run it on a blocking worker.
pub fn system_resource_status() -> SystemResourceResponse {
    recommendations(capture_host())
}

fn recommendations(host: HostResources) -> SystemResourceResponse {
    let capacity = host.capacity_mb.unwrap_or(0);
    let available = capacity.saturating_sub(2048);
    let (recommended_min_mb, recommended_max_mb) = if available == 0 {
        (0, 0)
    } else {
        let max = (capacity / 2).clamp(4096, 8192).min(available);
        let mut min = (capacity / 4).clamp(2048, 4096).min(available).min(max);
        if min < 1024 {
            min = max.min(1024);
        }
        (min, max)
    };
    SystemResourceResponse {
        total_memory_mb: host.total_mb.unwrap_or(0),
        recommended_min_mb,
        recommended_max_mb,
        max_allocatable_gb: capacity / 1024,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_total_memory_mb(total: u64) -> SystemResourceResponse {
        recommendations(HostResources::sample(total, 0, total, None))
    }

    #[test]
    fn retained_recommendations_reserve_two_gibibytes_and_respect_small_hosts() {
        let limited = recommendations(HostResources::sample(65536, 0, 65536, Some(3072)));
        assert_eq!(limited.total_memory_mb, 65536);
        assert_eq!(limited.max_allocatable_gb, 3);
        assert_eq!(limited.recommended_max_mb, 1024);
        for (total, min, max) in [
            (1, 0, 0),
            (2048, 0, 0),
            (2560, 512, 512),
            (3072, 1024, 1024),
            (4096, 2048, 2048),
            (8192, 2048, 4096),
            (16384, 4096, 8192),
            (65536, 4096, 8192),
        ] {
            assert_eq!(
                from_total_memory_mb(total),
                SystemResourceResponse {
                    total_memory_mb: total,
                    recommended_min_mb: min,
                    recommended_max_mb: max,
                    max_allocatable_gb: total / 1024,
                }
            );
        }
        assert_eq!(
            serde_json::to_value(from_total_memory_mb(8192)).unwrap(),
            serde_json::json!({"total_memory_mb":8192,"recommended_min_mb":2048,
                "recommended_max_mb":4096,"max_allocatable_gb":8})
        );
    }
}
