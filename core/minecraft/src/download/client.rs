use axial_resource::{PhysicalWorkClass, process_physical_work};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, SemaphorePermit};

// Bound queued work independently of the shared network window. Libraries also
// retain a jar for validation, so keep fewer of them in the pipeline.
pub(super) const MAX_REQUESTS: usize = 64;
pub(super) const LIBRARY_JOBS: usize = 16;
const INITIAL_REQUESTS: usize = 24;
const INTERVAL: Duration = Duration::from_millis(125);

/// Each attempt owns one permit. Backoff and local publication happen outside it.
pub(super) async fn download<T, E>(
    request: impl std::future::Future<Output = Result<T, E>>,
    bytes: impl FnOnce(&T) -> u64,
    retryable: impl FnOnce(&E) -> bool,
) -> Result<T, E> {
    static LINK: LazyLock<Link> = LazyLock::new(Link::new);
    let work = process_physical_work();
    let limit = || {
        if work.has_running_activity()
            || work.under_pressure()
            || work
                .snapshot(PhysicalWorkClass::Foreground)
                .available_scratch_bytes
                < work.scratch_limit_bytes() / 8
        {
            work.worker_limit().clamp(2, 8)
        } else {
            MAX_REQUESTS
        }
    };
    let permit = LINK.acquire(limit()).await;
    let started = Instant::now();
    let result = request.await;
    LINK.complete(
        permit,
        result.as_ref().map(bytes).map_err(retryable),
        started,
        Instant::now(),
        limit(),
    );
    result
}

struct Link {
    slots: Semaphore,
    window: Mutex<Window>,
}

struct Window {
    issued: usize,
    target: usize,
    last_failure: Instant,
    since: Instant,
    sample: Sample,
    previous: Option<Rates>,
    pending_cut: bool,
}

#[derive(Default)]
struct Sample {
    bytes: u64,
    transfers: u32,
    small: u32,
    latency: Duration,
}

struct Rates {
    bytes: f64,
    transfers: f64,
    latency: Option<Duration>,
}

impl Link {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            slots: Semaphore::new(INITIAL_REQUESTS),
            window: Mutex::new(Window {
                issued: INITIAL_REQUESTS,
                target: INITIAL_REQUESTS,
                last_failure: now,
                since: now,
                sample: Sample::default(),
                previous: None,
                pending_cut: false,
            }),
        }
    }

    fn window(&self) -> MutexGuard<'_, Window> {
        self.window
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn acquire(&self, limit: usize) -> SemaphorePermit<'_> {
        {
            let mut window = self.window();
            if limit < MAX_REQUESTS {
                window.restrict(limit, Instant::now());
            }
            // Cancellation can return slots without a completion sample.
            if window.issued > window.target {
                window.issued -= self.slots.forget_permits(window.issued - window.target);
            }
        }
        self.slots
            .acquire()
            .await
            .expect("download window stays open")
    }

    fn complete(
        &self,
        permit: SemaphorePermit<'_>,
        result: Result<u64, bool>,
        started: Instant,
        now: Instant,
        limit: usize,
    ) {
        let mut window = self.window();
        if result == Err(true) && started >= window.last_failure {
            // In-flight failures from the same burst should cut the window only once.
            window.last_failure = now;
            let reduced = (window.target / 2).max(2);
            window.restrict(reduced.min(limit), now);
        } else if limit < MAX_REQUESTS {
            window.restrict(limit, now);
        } else if let Ok(bytes @ 1..) = result
            && started >= window.last_failure
            && window.issued == window.target
        {
            window.observe(bytes, started, now, self.slots.available_permits() == 0);
        }
        // Retire only returning permits. Never revoke an in-flight transfer.
        if window.issued > window.target {
            permit.forget();
            window.issued -= 1;
        } else if window.issued < window.target {
            self.slots.add_permits(window.target - window.issued);
            window.issued = window.target;
        }
    }
}

impl Window {
    fn restrict(&mut self, limit: usize, now: Instant) {
        self.target = self.target.min(limit);
        self.reset(now);
    }

    fn reset(&mut self, now: Instant) {
        self.since = now;
        self.sample = Sample::default();
        self.previous = None;
        self.pending_cut = false;
    }

    fn observe(&mut self, bytes: u64, started: Instant, now: Instant, saturated: bool) {
        if started.saturating_duration_since(self.since) > Duration::from_secs(2) {
            self.reset(started);
        }
        let sample = &mut self.sample;
        sample.bytes = sample.bytes.saturating_add(bytes);
        sample.transfers += 1;
        // A large jar's transfer time is a poor estimate of request latency.
        if bytes <= 64 * 1024 {
            sample.small += 1;
            sample.latency += now.saturating_duration_since(started);
        }
        let elapsed = now.saturating_duration_since(self.since);
        if elapsed < INTERVAL || sample.transfers < 4 {
            return;
        }
        if !saturated {
            self.reset(now);
            return;
        }
        let rates = Rates {
            bytes: sample.bytes as f64 / elapsed.as_secs_f64(),
            transfers: sample.transfers as f64 / elapsed.as_secs_f64(),
            latency: (sample.small >= 4).then(|| sample.latency / sample.small),
        };
        self.since = now;
        self.sample = Sample::default();
        let mut grow = true;
        if let Some(old) = &self.previous {
            // Different sizes can move bytes and completions in opposite directions.
            let gain = (rates.bytes / old.bytes).max(rates.transfers / old.transfers);
            let delayed = rates
                .latency
                .zip(old.latency)
                .is_some_and(|(new, old)| new > old + (old / 3).max(Duration::from_millis(3)));
            if gain < 0.75 || (delayed && gain < 1.1) {
                // Check one more interval against the same baseline before cutting.
                if !self.pending_cut {
                    self.pending_cut = true;
                    return;
                }
                self.target = (self.target * 3 / 4).max(2);
            }
            grow = gain >= 1.05 && !delayed;
        }
        self.previous = Some(rates);
        self.pending_cut = false;
        if grow {
            self.target = (self.target + self.target.div_ceil(2)).min(MAX_REQUESTS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keep every slot occupied for one sampling interval with a controlled service time.
    fn traffic(link: &Link, count: u64, bytes: u64, millis: u64) -> usize {
        let end = link.window().since + INTERVAL;
        let others = link.slots.available_permits() as u32 - 1;
        let _load = link.slots.try_acquire_many(others).unwrap();
        for offset in (0..count).rev() {
            let now = end - Duration::from_micros(offset);
            let permit = link.slots.try_acquire().unwrap();
            let started = now - Duration::from_millis(millis);
            link.complete(permit, Ok(bytes), started, now, MAX_REQUESTS);
        }
        link.window().target
    }

    #[test]
    fn growth_needs_demand_and_measured_progress() {
        let link = Link::new();
        let start = link.window().since;
        for _ in 0..4 {
            let slot = link.slots.try_acquire().unwrap();
            link.complete(slot, Ok(1024), start, start + INTERVAL, MAX_REQUESTS);
        }
        assert_eq!(link.slots.available_permits(), INITIAL_REQUESTS);
        assert_eq!(traffic(&link, 8, 0, 10), INITIAL_REQUESTS);
        assert_eq!(traffic(&link, 8, 4096, 10), 36);
        assert_eq!(traffic(&link, 8, 1024, 10), 36);
        assert_eq!(traffic(&link, 12, 1024, 10), 54);
        assert_eq!(traffic(&link, 18, 1024, 10), MAX_REQUESTS);
        assert_eq!(traffic(&link, 30, 1024, 10), MAX_REQUESTS);
    }

    #[test]
    fn transient_delays_are_ignored_but_sustained_congestion_backs_off() {
        for (count, latency) in [(8, 40), (4, 10)] {
            let link = Link::new();
            assert_eq!(traffic(&link, 8, 4096, 10), 36);
            assert_eq!(traffic(&link, count, 4096, latency), 36);
            assert_eq!(traffic(&link, 8, 4096, 10), 36);
            assert_eq!(traffic(&link, count, 4096, latency), 36);
            assert_eq!(traffic(&link, count, 4096, latency), 27);
        }
    }

    #[tokio::test]
    async fn pressure_and_retry_bursts_drain_without_revoking_active_requests() {
        let link = Link::new();
        let start = Instant::now();
        let mut slots: Vec<_> = (0..INITIAL_REQUESTS)
            .map(|_| link.slots.try_acquire().unwrap())
            .collect();
        for permit in slots.drain(8..) {
            link.complete(permit, Ok(100), start, start, 8);
        }
        assert!(link.slots.try_acquire().is_err());
        for permit in slots {
            link.complete(permit, Err(true), start, start + INTERVAL, MAX_REQUESTS);
        }
        assert_eq!(link.slots.available_permits(), 4);
        assert_eq!(traffic(&link, 8, 1024, 10), 6);
        let cancelled = link.slots.try_acquire_many(5).unwrap();
        let permit = link.acquire(MAX_REQUESTS).await;
        let now = link.window().since;
        link.complete(permit, Ok(100), now, now, 2);
        drop(cancelled);
        let pending = link.acquire(MAX_REQUESTS).await;
        assert_eq!(link.slots.available_permits(), 1);
        drop(pending);
        assert_eq!(link.slots.available_permits(), 2);
    }
}
