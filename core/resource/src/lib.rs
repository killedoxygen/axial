mod pressure;
pub use pressure::HostPressure;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError, watch};

const PROCESS_WORKER_LIMIT: usize = 4;
const BACKGROUND_WORKER_LIMIT: usize = 2;
const HEAVY_IO_LIMIT: usize = 1;
const SCRATCH_UNIT_BYTES: u64 = 1 << 20;
const SCRATCH_LIMIT_BYTES: u64 = 512 << 20;
/// Background workers admitted at once while any host activity (a running
/// game) holds a lease. Foreground, recovery and shutdown work is unaffected.
const BACKGROUND_DURING_ACTIVITY: usize = 1;
const PROCESS_LIMITS: PhysicalWorkLimits = PhysicalWorkLimits {
    workers: PROCESS_WORKER_LIMIT,
    background: BACKGROUND_WORKER_LIMIT,
    heavy: HEAVY_IO_LIMIT,
    scratch_bytes: SCRATCH_LIMIT_BYTES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhysicalWorkClass {
    Foreground,
    Background,
}

impl PhysicalWorkClass {
    const fn index(self) -> usize {
        match self {
            Self::Foreground => 0,
            Self::Background => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhysicalIoClass {
    Metadata,
    Read,
    Write,
    Heavy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhysicalWorkRequest {
    class: PhysicalWorkClass,
    io: PhysicalIoClass,
    scratch_bytes: u64,
    parallelism: usize,
}

impl PhysicalWorkRequest {
    pub const fn foreground(io: PhysicalIoClass, scratch_bytes: u64) -> Self {
        Self {
            class: PhysicalWorkClass::Foreground,
            io,
            scratch_bytes,
            parallelism: 1,
        }
    }

    pub const fn foreground_parallel(
        io: PhysicalIoClass,
        scratch_bytes: u64,
        parallelism: usize,
    ) -> Self {
        Self {
            class: PhysicalWorkClass::Foreground,
            io,
            scratch_bytes,
            parallelism,
        }
    }

    pub const fn background(io: PhysicalIoClass, scratch_bytes: u64) -> Self {
        Self {
            class: PhysicalWorkClass::Background,
            io,
            scratch_bytes,
            parallelism: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhysicalWorkSnapshot {
    pub active_admissions: usize,
    pub available_workers: usize,
    pub available_scratch_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PhysicalWorkError {
    #[error("physical work admission is closed")]
    Closed,
    #[error("physical work scratch request exceeds the process limit")]
    ScratchLimit,
    #[error("physical work capacity is currently unavailable")]
    Unavailable,
    #[error("physical work parallelism exceeds the process worker limit")]
    WorkerLimit,
    #[error("physical work was cancelled")]
    Cancelled,
    #[error("physical worker stopped before returning a result")]
    TaskStopped,
}

/// Owner-neutral record of what the host is running: how many activities
/// and the memory they reserved.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ActivitySnapshot {
    pub count: usize,
    pub reserved_mib: u64,
}

/// One recorded activity; dropping it releases its count and reservation.
pub struct ActivityLease {
    running: AtomicBool,
    owner: Arc<PhysicalWorkOwnerInner>,
    reserved_mib: u64,
}

impl ActivityLease {
    /// Startup may itself need the link and workers. Quiet other work only
    /// while the process exists.
    pub fn set_running(&self, running: bool) {
        let count = &self.owner.running_activities;
        match (self.running.swap(running, Ordering::Relaxed), running) {
            (false, true) => count.fetch_add(1, Ordering::Relaxed),
            (true, false) => count.fetch_sub(1, Ordering::Relaxed),
            _ => return,
        };
    }

    pub fn reserved_mib(&self) -> u64 {
        self.reserved_mib
    }
}

impl std::fmt::Debug for ActivityLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ActivityLease")
            .field("reserved_mib", &self.reserved_mib)
            .finish()
    }
}

impl Drop for ActivityLease {
    fn drop(&mut self) {
        if *self.running.get_mut() {
            self.owner
                .running_activities
                .fetch_sub(1, Ordering::Relaxed);
        }
        let mut ledger = self
            .owner
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ledger.count -= 1;
        ledger.reserved_mib -= self.reserved_mib;
        drop(ledger);
        self.owner.activity_changed.send_replace(());
    }
}

#[derive(Clone)]
pub struct PhysicalWorkOwner {
    inner: Arc<PhysicalWorkOwnerInner>,
}

pub struct PhysicalWorkAdmission {
    owner: Arc<PhysicalWorkOwnerInner>,
    request: PhysicalWorkRequest,
    _background: Option<OwnedSemaphorePermit>,
    _quieted: Option<OwnedSemaphorePermit>,
    _scratch: Option<OwnedSemaphorePermit>,
    _heavy: Option<OwnedSemaphorePermit>,
    _worker: OwnedSemaphorePermit,
}

/// The workers one admission lends to the calling thread's scoped jobs.
pub struct PhysicalWorkParallelism {
    owner: Arc<PhysicalWorkOwnerInner>,
    request: PhysicalWorkRequest,
    _not_send: std::marker::PhantomData<std::rc::Rc<()>>,
}

pub struct PhysicalScratchPermit {
    _permit: OwnedSemaphorePermit,
}

#[derive(Clone)]
pub struct PhysicalWorkGroup {
    owner: PhysicalWorkOwner,
    inner: Arc<PhysicalWorkGroupInner>,
}

#[derive(Clone)]
pub struct PhysicalWorkCancellation {
    group_cancelled: Option<Arc<AtomicBool>>,
    task_cancelled: Arc<AtomicBool>,
}

struct PhysicalWorkOwnerInner {
    pressure: pressure::Pressure,
    workers: Arc<Semaphore>,
    worker_limit: usize,
    background: Arc<Semaphore>,
    background_during_activity: Arc<Semaphore>,
    running_activities: AtomicUsize,
    activity: std::sync::Mutex<ActivitySnapshot>,
    activity_changed: watch::Sender<()>,
    heavy: Arc<Semaphore>,
    scratch: Arc<Semaphore>,
    scratch_limit_bytes: u64,
    active: [AtomicUsize; 2],
}

struct PhysicalWorkGroupInner {
    cancelled: Arc<AtomicBool>,
    cancellation: watch::Sender<bool>,
    active: watch::Sender<usize>,
}

struct PhysicalWorkGroupRegistration {
    inner: Arc<PhysicalWorkGroupInner>,
}

struct CancelOnDrop {
    cancelled: Arc<AtomicBool>,
    armed: bool,
}

enum PhysicalWorkOutput<T> {
    Cancelled,
    Complete(T),
}

pub fn process_physical_work() -> PhysicalWorkOwner {
    static OWNER: OnceLock<PhysicalWorkOwner> = OnceLock::new();
    OWNER
        .get_or_init(|| {
            let cores = std::thread::available_parallelism().map_or(4, usize::from);
            PhysicalWorkOwner::new(PhysicalWorkLimits::for_host(cores))
        })
        .clone()
}

impl PhysicalWorkOwner {
    /// Sampled at most once per second from an active blocking worker.
    pub fn set_host_probe(&self, probe: fn() -> HostPressure) {
        let _ = self.inner.pressure.probe.set(probe);
    }

    /// Asks the host now instead of relying on the latest sample. This can block.
    pub fn host_pressure(&self) -> HostPressure {
        self.inner.pressure.host()
    }

    pub fn under_pressure(&self) -> bool {
        self.inner.pressure.constrained()
    }

    pub fn storage_slow(&self) -> bool {
        self.inner.pressure.storage_slow()
    }

    pub fn observe_io(&self, bytes: u64, elapsed: Duration) {
        self.inner.pressure.io(bytes, elapsed);
    }

    pub fn worker_limit(&self) -> usize {
        self.inner.worker_limit
    }

    /// Optional work yields to a busy host, which a test of that work cannot rule out.
    #[cfg(feature = "test-support")]
    pub fn ignore_pressure_for_test(&self) {
        self.inner.pressure.ignored.store(true, Ordering::Relaxed);
    }

    #[cfg(feature = "test-support")]
    pub fn isolated_for_test() -> Self {
        Self::new(PROCESS_LIMITS)
    }

    fn new(limits: PhysicalWorkLimits) -> Self {
        let scratch_units = limits.scratch_bytes.div_ceil(SCRATCH_UNIT_BYTES);
        let scratch_units = usize::try_from(scratch_units).expect("scratch unit count fits usize");
        Self {
            inner: Arc::new(PhysicalWorkOwnerInner {
                pressure: pressure::Pressure::default(),
                workers: Arc::new(Semaphore::new(limits.workers)),
                worker_limit: limits.workers,
                background: Arc::new(Semaphore::new(limits.background)),
                background_during_activity: Arc::new(Semaphore::new(BACKGROUND_DURING_ACTIVITY)),
                running_activities: AtomicUsize::new(0),
                activity: std::sync::Mutex::new(ActivitySnapshot::default()),
                activity_changed: watch::channel(()).0,
                heavy: Arc::new(Semaphore::new(limits.heavy)),
                scratch: Arc::new(Semaphore::new(scratch_units)),
                scratch_limit_bytes: limits.scratch_bytes,
                active: std::array::from_fn(|_| AtomicUsize::new(0)),
            }),
        }
    }

    /// Scheduling hint only. The activity ledger owns admission and accounting.
    pub fn has_running_activity(&self) -> bool {
        self.inner.running_activities.load(Ordering::Relaxed) != 0
    }

    /// The host activities currently recorded.
    pub fn activity(&self) -> ActivitySnapshot {
        *self
            .inner
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Notified after every change.
    pub fn subscribe_activity(&self) -> watch::Receiver<()> {
        self.inner.activity_changed.subscribe()
    }

    /// Records one host activity, sized from the ledger it joins: `size` sees
    /// every other activity's reservation and returns this one's, so two
    /// concurrent starts can never both size against the same free memory.
    pub fn begin_activity(&self, size: impl FnOnce(&ActivitySnapshot) -> u64) -> ActivityLease {
        let mut ledger = self
            .inner
            .activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let reserved_mib = size(&ledger);
        ledger.count += 1;
        ledger.reserved_mib += reserved_mib;
        drop(ledger);
        self.inner.activity_changed.send_replace(());
        ActivityLease {
            running: AtomicBool::new(false),
            owner: Arc::clone(&self.inner),
            reserved_mib,
        }
    }

    pub fn group(&self) -> PhysicalWorkGroup {
        PhysicalWorkGroup {
            owner: self.clone(),
            inner: Arc::new(PhysicalWorkGroupInner {
                cancelled: Arc::new(AtomicBool::new(false)),
                cancellation: watch::channel(false).0,
                active: watch::channel(0).0,
            }),
        }
    }

    pub async fn admit(
        &self,
        request: PhysicalWorkRequest,
    ) -> Result<PhysicalWorkAdmission, PhysicalWorkError> {
        validate_parallelism(&self.inner, request.parallelism)?;
        let scratch = self.reserve_scratch_inner(request.scratch_bytes).await?;
        let background = if request.class == PhysicalWorkClass::Background {
            Some(acquire_one(&self.inner.background).await?)
        } else {
            None
        };
        // Preserve progress on required background tasks even under pressure.
        let quieted = if request.class == PhysicalWorkClass::Background
            && (self.activity().count > 0 || self.under_pressure())
        {
            Some(acquire_one(&self.inner.background_during_activity).await?)
        } else {
            None
        };
        let heavy = if request.io == PhysicalIoClass::Heavy {
            Some(acquire_one(&self.inner.heavy).await?)
        } else {
            None
        };
        let worker = acquire_many(&self.inner.workers, request.parallelism).await?;
        self.inner.active[request.class.index()].fetch_add(1, Ordering::AcqRel);
        Ok(PhysicalWorkAdmission {
            owner: Arc::clone(&self.inner),
            request,
            _background: background,
            _quieted: quieted,
            _scratch: scratch,
            _heavy: heavy,
            _worker: worker,
        })
    }

    pub async fn reserve_scratch(
        &self,
        bytes: u64,
    ) -> Result<Option<PhysicalScratchPermit>, PhysicalWorkError> {
        Ok(self
            .reserve_scratch_inner(bytes)
            .await?
            .map(|permit| PhysicalScratchPermit { _permit: permit }))
    }

    /// Reserve without waiting while earlier allocations remain retained.
    pub fn try_reserve_scratch(
        &self,
        bytes: u64,
    ) -> Result<Option<PhysicalScratchPermit>, PhysicalWorkError> {
        Ok(self
            .try_reserve_scratch_inner(bytes)?
            .map(|permit| PhysicalScratchPermit { _permit: permit }))
    }

    pub fn snapshot(&self, class: PhysicalWorkClass) -> PhysicalWorkSnapshot {
        PhysicalWorkSnapshot {
            active_admissions: self.inner.active[class.index()].load(Ordering::Acquire),
            available_workers: self.inner.workers.available_permits(),
            available_scratch_bytes: self.inner.scratch.available_permits() as u64
                * SCRATCH_UNIT_BYTES,
        }
    }

    pub fn scratch_limit_bytes(&self) -> u64 {
        self.inner.scratch_limit_bytes
    }

    /// Runs `work` on the calling thread with the admitted workers available
    /// to its scoped jobs.
    pub fn try_run_inline_parallel<T, Work>(
        &self,
        request: PhysicalWorkRequest,
        work: Work,
    ) -> Result<T, PhysicalWorkError>
    where
        Work: FnOnce(&PhysicalWorkParallelism) -> T,
    {
        Ok(self.try_admit(request)?.run_inline(work))
    }

    /// Spend a second background slot on speculative reads only while idle.
    /// Keep a worker free for a foreground request even on a small host.
    pub fn try_admit_idle_read(&self) -> Result<PhysicalWorkAdmission, PhysicalWorkError> {
        self.inner.pressure.sample_host();
        if self.activity().count != 0 || self.under_pressure() {
            return Err(PhysicalWorkError::Unavailable);
        }
        let mut read = PhysicalWorkRequest::background(PhysicalIoClass::Read, 0);
        if self.inner.workers.available_permits() > 2 {
            read.parallelism = 2;
            if let Ok(admission) = self.try_admit(read) {
                return Ok(admission);
            }
            read.parallelism = 1;
        }
        self.try_admit(read)
    }

    /// Optional work must yield immediately when a worker or its scratch budget is busy.
    pub fn try_admit(
        &self,
        request: PhysicalWorkRequest,
    ) -> Result<PhysicalWorkAdmission, PhysicalWorkError> {
        validate_parallelism(&self.inner, request.parallelism)?;
        let scratch = self.try_reserve_scratch_inner(request.scratch_bytes)?;
        let background = if request.class == PhysicalWorkClass::Background {
            Some(try_acquire_many(
                &self.inner.background,
                request.parallelism,
            )?)
        } else {
            None
        };
        let quieted = if request.class == PhysicalWorkClass::Background
            && (self.activity().count > 0 || self.under_pressure())
        {
            Some(try_acquire_one(&self.inner.background_during_activity)?)
        } else {
            None
        };
        let heavy = if request.io == PhysicalIoClass::Heavy {
            Some(try_acquire_one(&self.inner.heavy)?)
        } else {
            None
        };
        let worker = try_acquire_many(&self.inner.workers, request.parallelism)?;
        self.inner.active[request.class.index()].fetch_add(1, Ordering::AcqRel);
        Ok(PhysicalWorkAdmission {
            owner: Arc::clone(&self.inner),
            request,
            _background: background,
            _quieted: quieted,
            _scratch: scratch,
            _heavy: heavy,
            _worker: worker,
        })
    }

    async fn reserve_scratch_inner(
        &self,
        bytes: u64,
    ) -> Result<Option<OwnedSemaphorePermit>, PhysicalWorkError> {
        if bytes > self.inner.scratch_limit_bytes {
            return Err(PhysicalWorkError::ScratchLimit);
        }
        if bytes == 0 {
            return Ok(None);
        }
        let units = bytes.div_ceil(SCRATCH_UNIT_BYTES);
        let units = u32::try_from(units).map_err(|_| PhysicalWorkError::ScratchLimit)?;
        Arc::clone(&self.inner.scratch)
            .acquire_many_owned(units)
            .await
            .map(Some)
            .map_err(|_| PhysicalWorkError::Closed)
    }

    fn try_reserve_scratch_inner(
        &self,
        bytes: u64,
    ) -> Result<Option<OwnedSemaphorePermit>, PhysicalWorkError> {
        if bytes > self.inner.scratch_limit_bytes {
            return Err(PhysicalWorkError::ScratchLimit);
        }
        if bytes == 0 {
            return Ok(None);
        }
        let units = bytes.div_ceil(SCRATCH_UNIT_BYTES);
        let units = u32::try_from(units).map_err(|_| PhysicalWorkError::ScratchLimit)?;
        Arc::clone(&self.inner.scratch)
            .try_acquire_many_owned(units)
            .map(Some)
            .map_err(map_try_acquire_error)
    }
}

impl PhysicalWorkAdmission {
    /// Runs `work` on the calling thread with this admission's workers lent
    /// to its scoped jobs; the admission is released when `work` returns.
    pub fn run_inline<T, Work>(self, work: Work) -> T
    where
        Work: FnOnce(&PhysicalWorkParallelism) -> T,
    {
        self.owner.pressure.sample_host();
        work(&self.parallelism())
    }

    fn parallelism(&self) -> PhysicalWorkParallelism {
        PhysicalWorkParallelism {
            owner: Arc::clone(&self.owner),
            request: self.request,
            _not_send: std::marker::PhantomData,
        }
    }

    pub async fn run<T, Work>(self, work: Work) -> Result<T, PhysicalWorkError>
    where
        T: Send + 'static,
        Work: FnOnce(PhysicalWorkCancellation) -> T + Send + 'static,
    {
        self.run_parallel(move |cancellation, _parallelism| work(cancellation))
            .await
    }

    pub async fn run_parallel<T, Work>(self, work: Work) -> Result<T, PhysicalWorkError>
    where
        T: Send + 'static,
        Work: FnOnce(PhysicalWorkCancellation, PhysicalWorkParallelism) -> T + Send + 'static,
    {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut cancel_on_drop = CancelOnDrop {
            cancelled: Arc::clone(&cancelled),
            armed: true,
        };
        let cancellation = PhysicalWorkCancellation {
            group_cancelled: None,
            task_cancelled: cancelled,
        };
        let queued = Instant::now();
        let task = tokio::task::spawn_blocking(move || {
            self.owner.pressure.dispatched(queued.elapsed());
            let _admission = self;
            let parallelism = _admission.parallelism();
            if cancellation.is_cancelled() {
                PhysicalWorkOutput::Cancelled
            } else {
                PhysicalWorkOutput::Complete(work(cancellation, parallelism))
            }
        });
        let result = task.await;
        cancel_on_drop.armed = false;
        map_task_result(result)
    }
}

impl PhysicalWorkParallelism {
    /// Lend a read-only activity check to scoped jobs without lending worker admission.
    pub fn activity_check(&self) -> impl Fn() -> bool + Sync + '_ {
        let ledger = &self.owner.activity;
        let pressure = &self.owner.pressure;
        move || {
            pressure.constrained()
                || ledger
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .count
                    != 0
        }
    }

    pub const fn workers(&self) -> usize {
        self.request.parallelism
    }

    /// Runs read-only `job` over contiguous ranges covering `0..len` and
    /// returns the results in range order. This admission's workers are lent
    /// first; foreground work may also take idle process workers without
    /// waiting, while background work never grows beyond its admission. With
    /// one worker, or when a lent worker stops, the whole pass runs on the
    /// calling thread, so a job may run again and must not apply effects.
    pub fn run_ranges<T, Job>(&self, len: usize, max_workers: usize, job: Job) -> Vec<T>
    where
        T: Send,
        Job: Fn(std::ops::Range<usize>) -> T + Sync,
    {
        self.run_partitioned(len, max_workers, job, |workers| {
            let span = len.div_ceil(workers);
            (0..len)
                .step_by(span)
                .map(|first| first..first.saturating_add(span).min(len))
                .collect()
        })
    }

    /// Like `run_ranges`, balancing estimated work while keeping adjacent
    /// inputs together. Supply a stable cost, sampled up to twice per item.
    pub fn run_weighted_ranges<T, Job>(
        &self,
        len: usize,
        max_workers: usize,
        cost: impl Fn(usize) -> u64,
        job: Job,
    ) -> Vec<T>
    where
        T: Send,
        Job: Fn(std::ops::Range<usize>) -> T + Sync,
    {
        self.run_partitioned(len, max_workers, job, |workers| {
            // Sum in u128 so even a full slice of maximum-size files fits.
            let weight = |i| u128::from(cost(i).max(1));
            let mut remaining: u128 = (0..len).map(weight).sum();
            let mut ranges = Vec::with_capacity(workers);
            let mut target = remaining.div_ceil(workers as u128);
            let mut first = 0;
            let mut used = 0;
            for i in 0..len {
                let next = weight(i);
                // Split on the nearer side of a large file and rebalance the rest.
                if i > first && used + next / 2 >= target {
                    ranges.push(first..i);
                    first = i;
                    if ranges.len() + 1 == workers {
                        break;
                    }
                    remaining -= used;
                    target = remaining.div_ceil((workers - ranges.len()) as u128);
                    used = 0;
                }
                used += next;
            }
            ranges.push(first..len);
            ranges
        })
    }

    fn run_partitioned<T: Send>(
        &self,
        len: usize,
        max_workers: usize,
        job: impl Fn(std::ops::Range<usize>) -> T + Sync,
        partition: impl FnOnce(usize) -> Vec<std::ops::Range<usize>>,
    ) -> Vec<T> {
        let active = self.owner.running_activities.load(Ordering::Relaxed) != 0;
        let foreground = self.request.class == PhysicalWorkClass::Foreground;
        let required_read = foreground && !active && self.request.io == PhysicalIoClass::Read;
        let limit = match self.owner.pressure.level() {
            HostPressure::Normal if !active => self.owner.worker_limit,
            HostPressure::Normal => 2,
            HostPressure::LowReserve if required_read => 4,
            HostPressure::LimitedMemory if required_read => 2,
            _ => 1,
        };
        let wanted = len.min(max_workers).min(limit).min(self.owner.worker_limit);
        if wanted <= 1 {
            return vec![job(0..len)];
        }
        let lent = self.workers().min(wanted);
        let extra = if foreground {
            (1..=wanted - lent).rev().find_map(|count| {
                let permit = try_acquire_many(&self.owner.workers, count).ok()?;
                Some((count, permit))
            })
        } else {
            None
        };
        let workers = lent + extra.as_ref().map_or(0, |(count, _)| *count);
        if workers <= 1 {
            return vec![job(0..len)];
        }
        let job = &job;
        let jobs = partition(workers)
            .into_iter()
            .map(|range| move || job(range))
            .collect();
        match run_jobs(jobs) {
            Ok(results) => results,
            Err(_) => {
                drop(extra);
                vec![job(0..len)]
            }
        }
    }
}

/// Spawns every job after the first, runs the first on the calling thread
/// and joins every spawned worker before returning or resuming a panic.
fn run_jobs<T, Work>(jobs: Vec<Work>) -> Result<Vec<T>, PhysicalWorkError>
where
    T: Send,
    Work: FnOnce() -> T + Send,
{
    let count = jobs.len();
    let mut jobs = jobs.into_iter();
    let Some(first) = jobs.next() else {
        return Ok(Vec::new());
    };
    std::thread::scope(|scope| {
        let mut failed = false;
        let mut workers = Vec::with_capacity(count - 1);
        for (index, job) in (1..).zip(jobs) {
            match std::thread::Builder::new()
                .name(format!("axial-physical-{index}"))
                .spawn_scoped(scope, job)
            {
                Ok(worker) => workers.push(worker),
                Err(_) => {
                    failed = true;
                    break;
                }
            }
        }
        let first =
            (!failed).then(|| std::panic::catch_unwind(std::panic::AssertUnwindSafe(first)));
        let joined = workers
            .into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect::<Vec<_>>();
        let mut results = Vec::with_capacity(count);
        match first {
            Some(Ok(result)) => results.push(result),
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            None => {}
        }
        for result in joined {
            match result {
                Ok(result) => results.push(result),
                Err(_) => failed = true,
            }
        }
        if failed {
            Err(PhysicalWorkError::TaskStopped)
        } else {
            Ok(results)
        }
    })
}

impl PhysicalWorkGroup {
    pub async fn run<T, Work>(
        &self,
        request: PhysicalWorkRequest,
        work: Work,
    ) -> Result<T, PhysicalWorkError>
    where
        T: Send + 'static,
        Work: FnOnce(PhysicalWorkCancellation) -> T + Send + 'static,
    {
        let registration = self.register()?;
        let mut cancelled = self.inner.cancellation.subscribe();
        let admission = tokio::select! {
            admission = self.owner.admit(request) => admission?,
            changed = cancelled.changed() => {
                let _ = changed;
                return Err(PhysicalWorkError::Cancelled);
            }
        };
        let task_cancelled = Arc::new(AtomicBool::new(false));
        let mut cancel_on_drop = CancelOnDrop {
            cancelled: Arc::clone(&task_cancelled),
            armed: true,
        };
        let cancellation = PhysicalWorkCancellation {
            group_cancelled: Some(Arc::clone(&self.inner.cancelled)),
            task_cancelled,
        };
        let queued = Instant::now();
        let task = tokio::task::spawn_blocking(move || {
            admission.owner.pressure.dispatched(queued.elapsed());
            let _registration = registration;
            let _admission = admission;
            if cancellation.is_cancelled() {
                PhysicalWorkOutput::Cancelled
            } else {
                PhysicalWorkOutput::Complete(work(cancellation))
            }
        });
        let result = map_task_result(task.await);
        cancel_on_drop.armed = false;
        result
    }

    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        self.inner.cancellation.send_replace(true);
    }

    pub fn active(&self) -> usize {
        *self.inner.active.borrow()
    }

    pub async fn drain(&self) {
        let mut active = self.inner.active.subscribe();
        let _ = active.wait_for(|active| *active == 0).await;
    }

    fn register(&self) -> Result<PhysicalWorkGroupRegistration, PhysicalWorkError> {
        self.inner.active.send_modify(|active| *active += 1);
        let registration = PhysicalWorkGroupRegistration {
            inner: Arc::clone(&self.inner),
        };
        // Counted first, so whoever cancels and then drains waits for it.
        if self.inner.cancelled.load(Ordering::Acquire) {
            return Err(PhysicalWorkError::Cancelled);
        }
        Ok(registration)
    }
}

impl PhysicalWorkCancellation {
    pub fn is_cancelled(&self) -> bool {
        self.task_cancelled.load(Ordering::Acquire)
            || self
                .group_cancelled
                .as_ref()
                .is_some_and(|cancelled| cancelled.load(Ordering::Acquire))
    }
}

impl Drop for PhysicalWorkAdmission {
    fn drop(&mut self) {
        self.owner.active[self.request.class.index()].fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for PhysicalWorkGroupRegistration {
    fn drop(&mut self) {
        self.inner.active.send_modify(|active| *active -= 1);
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.cancelled.store(true, Ordering::Release);
        }
    }
}

async fn acquire_one(gate: &Arc<Semaphore>) -> Result<OwnedSemaphorePermit, PhysicalWorkError> {
    Arc::clone(gate)
        .acquire_owned()
        .await
        .map_err(|_| PhysicalWorkError::Closed)
}

async fn acquire_many(
    gate: &Arc<Semaphore>,
    count: usize,
) -> Result<OwnedSemaphorePermit, PhysicalWorkError> {
    let count = u32::try_from(count).map_err(|_| PhysicalWorkError::WorkerLimit)?;
    Arc::clone(gate)
        .acquire_many_owned(count)
        .await
        .map_err(|_| PhysicalWorkError::Closed)
}

fn try_acquire_one(gate: &Arc<Semaphore>) -> Result<OwnedSemaphorePermit, PhysicalWorkError> {
    Arc::clone(gate)
        .try_acquire_owned()
        .map_err(map_try_acquire_error)
}

fn try_acquire_many(
    gate: &Arc<Semaphore>,
    count: usize,
) -> Result<OwnedSemaphorePermit, PhysicalWorkError> {
    let count = u32::try_from(count).map_err(|_| PhysicalWorkError::WorkerLimit)?;
    Arc::clone(gate)
        .try_acquire_many_owned(count)
        .map_err(map_try_acquire_error)
}

fn validate_parallelism(
    owner: &PhysicalWorkOwnerInner,
    parallelism: usize,
) -> Result<(), PhysicalWorkError> {
    if parallelism == 0 || parallelism > owner.worker_limit {
        Err(PhysicalWorkError::WorkerLimit)
    } else {
        Ok(())
    }
}

fn map_try_acquire_error(error: TryAcquireError) -> PhysicalWorkError {
    match error {
        TryAcquireError::Closed => PhysicalWorkError::Closed,
        TryAcquireError::NoPermits => PhysicalWorkError::Unavailable,
    }
}

fn map_task_result<T>(
    result: Result<PhysicalWorkOutput<T>, tokio::task::JoinError>,
) -> Result<T, PhysicalWorkError> {
    match result {
        Ok(PhysicalWorkOutput::Complete(value)) => Ok(value),
        Ok(PhysicalWorkOutput::Cancelled) => Err(PhysicalWorkError::Cancelled),
        Err(_) => Err(PhysicalWorkError::TaskStopped),
    }
}

#[derive(Clone, Copy)]
struct PhysicalWorkLimits {
    workers: usize,
    background: usize,
    heavy: usize,
    scratch_bytes: u64,
}

impl PhysicalWorkLimits {
    fn for_host(cores: usize) -> Self {
        // Leave capacity for the shell. Even a single core can overlap two I/O waits.
        let workers = (cores - cores / 4).clamp(2, 8);
        Self {
            workers,
            background: BACKGROUND_WORKER_LIMIT.min(workers - 1),
            ..PROCESS_LIMITS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_limits_leave_room_for_foreground_and_bound_large_machines() {
        for (cores, workers, background) in [(1, 2, 1), (2, 2, 1), (8, 6, 2), (128, 8, 2)] {
            let owner = PhysicalWorkOwner::new(PhysicalWorkLimits::for_host(cores));
            assert_eq!(owner.worker_limit(), workers);
            assert_eq!(owner.inner.background.available_permits(), background);
            assert_eq!(owner.scratch_limit_bytes(), SCRATCH_LIMIT_BYTES);
        }
    }

    #[test]
    fn idle_reads_share_background_slots_and_yield_to_activity_and_slow_storage() {
        for (cores, expected) in [(2, 1), (8, 2)] {
            let owner = PhysicalWorkOwner::new(PhysicalWorkLimits::for_host(cores));
            let read = owner.try_admit_idle_read().unwrap();
            let workers = read.run_inline(|workers| {
                assert!(owner.try_admit_idle_read().is_err());
                workers.workers()
            });
            assert_eq!(workers, expected);
            let activity = owner.begin_activity(|_| 1);
            assert!(owner.try_admit_idle_read().is_err());
            drop(activity);
            assert!(owner.try_admit_idle_read().is_ok());
            owner.observe_io(128, Duration::from_millis(100));
            assert!(owner.try_admit_idle_read().is_err());
        }
    }

    #[test]
    fn activity_leases_size_against_each_other_and_release_exactly() {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        let first = owner.begin_activity(|ledger| 4096 - ledger.reserved_mib);
        let second =
            owner.begin_activity(|ledger| 4096u64.saturating_sub(ledger.reserved_mib).max(512));
        assert_eq!((first.reserved_mib(), second.reserved_mib()), (4096, 512));
        let snapshot = owner.activity();
        assert_eq!((snapshot.count, snapshot.reserved_mib), (2, 4608));
        assert!(!owner.has_running_activity());
        first.set_running(true);
        first.set_running(true);
        assert!(owner.has_running_activity());
        drop(first);
        assert!(!owner.has_running_activity());
        let after = owner.activity();
        assert_eq!((after.count, after.reserved_mib), (1, 512));
        drop(second);
        assert_eq!(owner.activity().count, 0);
    }

    #[test]
    fn only_required_reads_can_use_spare_workers_with_low_memory() {
        check_read_limit(|| HostPressure::LowReserve, 4);
        check_read_limit(|| HostPressure::LimitedMemory, 2);
        check_read_limit(|| HostPressure::High, 1);
    }

    fn check_read_limit(probe: fn() -> HostPressure, expected: usize) {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        owner.set_host_probe(probe);
        let before = idle(&owner);
        let width = |request| {
            owner
                .try_run_inline_parallel(request, |workers| {
                    workers.run_ranges(16, 4, |range| range).len()
                })
                .unwrap()
        };
        let read = PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0);
        let readers = width(read);
        let deferred = owner.try_admit_idle_read().is_err();
        let archive = width(PhysicalWorkRequest::foreground(PhysicalIoClass::Heavy, 0));
        let game = owner.begin_activity(|_| 1);
        game.set_running(true);
        let playing = width(read);
        drop(game);
        owner.observe_io(128, Duration::from_millis(100));
        let stalled = width(read);
        let after = idle(&owner);
        assert!(deferred);
        assert_eq!((readers, archive, playing, stalled), (expected, 1, 1, 1));
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn pressure_limits_opportunistic_workers_without_blocking_required_work() {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        owner.set_host_probe(|| HostPressure::High);
        let foreground = PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0);
        let ranges = owner
            .admit(foreground)
            .await
            .unwrap()
            .run_parallel(|_, workers| workers.run_ranges(16, 4, |range| range))
            .await
            .unwrap();
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0], 0..16);
        let background = PhysicalWorkRequest::background(PhysicalIoClass::Read, 0);
        let _one = owner.try_admit(background).unwrap();
        assert!(matches!(
            owner.try_admit(background),
            Err(PhysicalWorkError::Unavailable)
        ));
        assert!(owner.try_admit(foreground).is_ok());
    }

    #[tokio::test]
    async fn a_running_activity_narrows_background_work_but_never_foreground() {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        let lease = owner.begin_activity(|_| 1024);
        let first = owner
            .admit(PhysicalWorkRequest::background(PhysicalIoClass::Read, 0))
            .await
            .unwrap();
        assert!(matches!(
            owner.try_admit(PhysicalWorkRequest::background(PhysicalIoClass::Read, 0)),
            Err(PhysicalWorkError::Unavailable)
        ));
        let foreground = owner
            .try_admit(PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0))
            .unwrap();
        drop(lease);
        let second = owner
            .try_admit(PhysicalWorkRequest::background(PhysicalIoClass::Read, 0))
            .unwrap();
        drop((first, second, foreground));
    }
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    type Gate = Arc<(Mutex<bool>, Condvar)>;

    fn wait(gate: &Gate) {
        let (lock, wake) = &**gate;
        drop(
            wake.wait_while(lock.lock().unwrap(), |open| !*open)
                .unwrap(),
        );
    }

    fn open(gate: &Gate) {
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
    }

    fn idle(owner: &PhysicalWorkOwner) -> [PhysicalWorkSnapshot; 2] {
        [PhysicalWorkClass::Foreground, PhysicalWorkClass::Background]
            .map(|class| owner.snapshot(class))
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn ranges_lend_the_caller_then_take_only_idle_foreground_workers() {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        let before = idle(&owner);
        let caller = std::thread::current().id();
        for (holding, width, ranges) in [
            (0, 4, vec![0..3, 3..6, 6..9, 9..10]),
            (1, 3, vec![0..4, 4..8, 8..10]),
            (2, 2, vec![0..5, 5..10]),
            (3, 1, vec![0..10]),
        ] {
            let held = (holding > 0).then(|| {
                owner
                    .try_admit(PhysicalWorkRequest::foreground_parallel(
                        PhysicalIoClass::Read,
                        0,
                        holding,
                    ))
                    .unwrap()
            });
            let observed = owner
                .try_run_inline_parallel(
                    PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0),
                    |parallelism| {
                        let gate = std::sync::Barrier::new(width);
                        parallelism.run_ranges(10, 4, |range| {
                            let snapshot = owner.snapshot(PhysicalWorkClass::Foreground);
                            gate.wait();
                            (range, std::thread::current().id(), snapshot)
                        })
                    },
                )
                .unwrap();
            drop(held);
            assert_eq!(
                observed
                    .iter()
                    .map(|(range, ..)| range.clone())
                    .collect::<Vec<_>>(),
                ranges
            );
            assert_eq!(observed[0].1, caller, "the caller runs the first range");
            let threads = observed
                .iter()
                .map(|(_, thread, _)| *thread)
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(threads.len(), width);
            for (_, _, snapshot) in &observed {
                // Extra workers run for the one admission without adding another.
                assert_eq!(
                    (snapshot.active_admissions, snapshot.available_workers),
                    (1 + usize::from(holding > 0), 0)
                );
            }
            assert_eq!(idle(&owner), before);
        }

        for (len, max_workers, ranges) in [
            (5, 4, vec![0..2, 2..4, 4..5]),
            (0, 4, vec![0..0]),
            (1, 4, vec![0..1]),
            (10, 1, vec![0..10]),
        ] {
            let observed = owner
                .try_run_inline_parallel(
                    PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0),
                    |parallelism| parallelism.run_ranges(len, max_workers, |range| range),
                )
                .unwrap();
            assert_eq!(observed, ranges, "{len} entries on {max_workers} workers");
            assert_eq!(idle(&owner), before);
        }
    }

    #[test]
    fn weighted_ranges_preserve_order_and_cover_skewed_files_once() {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        let before = idle(&owner);
        let observed = owner.try_run_inline_parallel(
            PhysicalWorkRequest::foreground(PhysicalIoClass::Read, 0),
            |workers| {
                let sizes = [1, 0, 1, 1, 4, 4, 4];
                (
                    workers.run_weighted_ranges(sizes.len(), 4, |i| sizes[i], |r| r),
                    workers.run_weighted_ranges(5, 2, |i| if i < 3 { 0 } else { u64::MAX }, |r| r),
                )
            },
        );
        let after = idle(&owner);
        let (unequal, large) = observed.unwrap();
        assert_eq!(unequal, [0..4, 4..5, 5..6, 6..7]);
        assert_eq!(large, [0..4, 4..5]);
        assert_eq!(before, after);
    }

    #[test]
    fn background_ranges_never_grow_beyond_their_admission() {
        let owner = PhysicalWorkOwner::new(PROCESS_LIMITS);
        let before = idle(&owner);
        let caller = std::thread::current().id();
        let observed = owner
            .try_run_inline_parallel(
                PhysicalWorkRequest::background(PhysicalIoClass::Read, 0),
                |parallelism| {
                    parallelism.run_ranges(10, 4, |range| {
                        (
                            range,
                            std::thread::current().id(),
                            owner.snapshot(PhysicalWorkClass::Background),
                        )
                    })
                },
            )
            .unwrap();
        assert_eq!(observed.len(), 1);
        let (range, thread, snapshot) = &observed[0];
        assert_eq!((range.clone(), *thread), (0..10, caller));
        assert_eq!(
            (snapshot.active_admissions, snapshot.available_workers),
            (1, PROCESS_WORKER_LIMIT - 1)
        );
        assert_eq!(idle(&owner), before);
    }

    #[tokio::test]
    async fn scratch_waiter_does_not_hold_background_capacity() {
        let owner = PhysicalWorkOwner::new(PhysicalWorkLimits {
            workers: 2,
            background: 1,
            heavy: 1,
            scratch_bytes: SCRATCH_UNIT_BYTES,
        });
        let scratch = owner
            .reserve_scratch(SCRATCH_UNIT_BYTES)
            .await
            .expect("reserve process scratch")
            .expect("nonzero scratch permit");
        let waiting = owner.group();
        let waiting_task = tokio::spawn({
            let waiting = waiting.clone();
            async move {
                waiting
                    .run(
                        PhysicalWorkRequest::background(PhysicalIoClass::Read, SCRATCH_UNIT_BYTES),
                        |_| (),
                    )
                    .await
            }
        });
        while waiting.active() == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::timeout(
            Duration::from_secs(1),
            owner.group().run(
                PhysicalWorkRequest::background(PhysicalIoClass::Read, 0),
                |_| (),
            ),
        )
        .await
        .expect("scratch waiter must not occupy background capacity")
        .expect("independent background work");

        drop(scratch);
        waiting_task
            .await
            .expect("join scratch waiter")
            .expect("scratch waiter");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn queued_background_work_leaves_foreground_admission_and_cancels() {
        let owner = PhysicalWorkOwner::new(PhysicalWorkLimits {
            workers: 2,
            background: 1,
            heavy: 1,
            scratch_bytes: 2 * SCRATCH_UNIT_BYTES,
        });
        let first = owner.group();
        let second = owner.group();
        let gate: Gate = Arc::default();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let first_task = tokio::spawn({
            let (first, gate) = (first.clone(), Arc::clone(&gate));
            async move {
                first
                    .run(
                        PhysicalWorkRequest::background(PhysicalIoClass::Read, 0),
                        move |_| {
                            let _ = started_tx.send(());
                            wait(&gate);
                        },
                    )
                    .await
            }
        });
        started_rx.await.expect("background worker started");

        let queued = tokio::spawn({
            let second = second.clone();
            async move {
                second
                    .run(
                        PhysicalWorkRequest::background(PhysicalIoClass::Read, 0),
                        |_| (),
                    )
                    .await
            }
        });
        tokio::task::yield_now().await;
        assert_eq!(
            owner
                .admit(PhysicalWorkRequest::foreground(
                    PhysicalIoClass::Metadata,
                    0,
                ))
                .await
                .expect("foreground remains admitted")
                .run(|_| 9_u8)
                .await,
            Ok(9)
        );
        second.cancel();
        assert_eq!(
            queued.await.expect("join queued work"),
            Err(PhysicalWorkError::Cancelled)
        );
        open(&gate);
        assert_eq!(first_task.await.expect("join first work"), Ok(()));
    }
}
