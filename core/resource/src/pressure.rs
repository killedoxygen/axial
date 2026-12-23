use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostPressure {
    Normal,
    /// Optional work lacks headroom, but the OS reports normal memory pressure.
    LowReserve,
    LimitedMemory,
    High,
}

/// Hints expire even when all workers are idle. Never revoke a permit or make
/// required work wait for a positive health signal.
#[derive(Default)]
pub(super) struct Pressure {
    origin: OnceLock<Instant>,
    pub probe: OnceLock<fn() -> HostPressure>,
    reserve_until: AtomicU64,
    limited_until: AtomicU64,
    next_sample: AtomicU64,
    quiet_until: AtomicU64,
    slow_until: AtomicU64,
    #[cfg(feature = "test-support")]
    pub ignored: std::sync::atomic::AtomicBool,
}

impl Pressure {
    fn millis(&self) -> u64 {
        self.origin.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    /// What the host reports right now.
    pub fn host(&self) -> HostPressure {
        match self.probe.get() {
            Some(probe) if !self.ignored() => probe(),
            _ => HostPressure::Normal,
        }
    }

    #[cfg(feature = "test-support")]
    fn ignored(&self) -> bool {
        self.ignored.load(Relaxed)
    }

    #[cfg(not(feature = "test-support"))]
    fn ignored(&self) -> bool {
        false
    }

    pub fn constrained(&self) -> bool {
        self.level() != HostPressure::Normal
    }

    pub fn level(&self) -> HostPressure {
        if self.ignored() {
            return HostPressure::Normal;
        }
        let now = self.millis();
        if self
            .quiet_until
            .load(Relaxed)
            .max(self.slow_until.load(Relaxed))
            > now
        {
            HostPressure::High
        } else if self.limited_until.load(Relaxed) > now {
            HostPressure::LimitedMemory
        } else if self.reserve_until.load(Relaxed) > now {
            HostPressure::LowReserve
        } else {
            HostPressure::Normal
        }
    }

    pub fn storage_slow(&self) -> bool {
        !self.ignored() && self.slow_until.load(Relaxed) > self.millis()
    }

    pub fn dispatched(&self, latency: Duration) {
        if latency >= Duration::from_millis(32) {
            self.quiet_until.fetch_max(self.millis() + 2_000, Relaxed);
        }
        self.sample_host();
    }

    pub fn sample_host(&self) {
        let now = self.millis();
        let next = self.next_sample.load(Relaxed);
        if now >= next
            && self
                .next_sample
                .compare_exchange(next, now + 1_000, Relaxed, Relaxed)
                .is_ok()
        {
            let until = match self.host() {
                HostPressure::Normal => return,
                HostPressure::LowReserve => &self.reserve_until,
                HostPressure::LimitedMemory => &self.limited_until,
                HostPressure::High => &self.quiet_until,
            };
            until.fetch_max(now + 2_000, Relaxed);
        }
    }

    pub fn io(&self, bytes: u64, elapsed: Duration) {
        // Allow seek time plus 16 MiB/s. Only count time spent in local I/O.
        if elapsed.as_micros() > 8_000 + u128::from(bytes) * 1_000_000 / (16 << 20) {
            self.slow_until.fetch_max(self.millis() + 1_000, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_stalls_expire_and_long_fast_reads_are_healthy() {
        let pressure = Pressure::default();
        pressure.io(64 << 20, Duration::from_secs(2));
        assert!(!pressure.constrained());
        pressure.io(4096, Duration::from_millis(30));
        assert!(pressure.constrained());
        assert!(pressure.storage_slow());
        pressure.slow_until.store(0, Relaxed);
        assert!(!pressure.constrained());
        pressure.dispatched(Duration::from_millis(40));
        assert!(pressure.constrained());
    }
}
