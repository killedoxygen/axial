use super::CancellationToken;
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::{oneshot, watch};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TaskId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SpawnError {
    #[error("too much work runs at the same time")]
    AtCapacity,
    #[error("the app is closing")]
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the work crashed")]
pub struct TaskCrashed;

/// Some work went on for longer than closing waits.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("work is still running")]
pub struct StillBusy;

#[derive(Default)]
struct State {
    closing: bool,
    last_id: u64,
    tasks: BTreeMap<TaskId, CancellationToken>,
}

struct Inner {
    capacity: usize,
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("task owner lock poisoned")
    }
}

/// Owns accepted work. Nobody has to wait for it, and closing the app ends it.
#[derive(Clone)]
pub struct TaskOwner {
    inner: Arc<Inner>,
}

impl TaskOwner {
    pub fn new(max_active: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                capacity: max_active,
                state: Mutex::default(),
                changed: watch::channel(()).0,
            }),
        }
    }

    /// Work that waits for the disk. It runs beside the async workers.
    pub(crate) fn try_spawn_blocking<T: Send + 'static>(
        &self,
        guards: impl Send + 'static,
        work: impl FnOnce(CancellationToken) -> T + Send + 'static,
    ) -> Result<TaskHandle<T>, SpawnError> {
        self.try_spawn(guards, |cancel| async move {
            match tokio::task::spawn_blocking(move || work(cancel)).await {
                Ok(done) => done,
                Err(error) => std::panic::resume_unwind(error.into_panic()),
            }
        })
    }

    /// `guards` normally holds the library pin and the exclusion lease. The
    /// work must not start anything that goes on without them.
    pub fn try_spawn<G, F, Fut, T>(&self, guards: G, work: F) -> Result<TaskHandle<T>, SpawnError>
    where
        G: Send + 'static,
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let cancellation = CancellationToken::new();
        let id = {
            let mut state = self.inner.state();
            if state.closing {
                return Err(SpawnError::Closed);
            }
            if state.tasks.len() >= self.inner.capacity {
                return Err(SpawnError::AtCapacity);
            }
            state.last_id += 1;
            let id = TaskId(state.last_id);
            state.tasks.insert(id, cancellation.clone());
            id
        };
        self.inner.changed.send_replace(());

        let (sender, result) = oneshot::channel();
        let inner = Arc::clone(&self.inner);
        let cancelled = cancellation.clone();
        tokio::spawn(async move {
            let ended = tokio::spawn(async move { work(cancelled).await }).await;
            match ended {
                Ok(_) => drop(guards),
                // It can have left something half done. That stays locked until
                // the next start has cleaned it up.
                Err(_) => std::mem::forget(guards),
            }
            inner.state().tasks.remove(&id);
            inner.changed.send_replace(());
            let _ = sender.send(ended.map_err(|_| TaskCrashed));
        });
        Ok(TaskHandle {
            id,
            cancellation,
            result,
        })
    }

    pub fn is_closing(&self) -> bool {
        self.inner.state().closing
    }

    pub fn is_idle(&self) -> bool {
        self.inner.state().tasks.is_empty()
    }

    /// Changes when work begins or ends. Subscribe before looking.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.inner.changed.subscribe()
    }

    pub fn cancel(&self, id: TaskId) {
        if let Some(cancellation) = self.inner.state().tasks.get(&id) {
            cancellation.cancel();
        }
    }

    /// Accepts no more work, cancels what runs and waits for its end.
    pub async fn shutdown(&self, patience: Duration) -> Result<(), StillBusy> {
        let mut changes = self.subscribe();
        {
            let mut state = self.inner.state();
            state.closing = true;
            for cancellation in state.tasks.values() {
                cancellation.cancel();
            }
        }
        self.inner.changed.send_replace(());
        let ended = async {
            while !self.is_idle() {
                let _ = changes.changed().await;
            }
        };
        tokio::time::timeout(patience, ended)
            .await
            .map_err(|_| StillBusy)
    }
}

/// Waits for the work. Dropping it neither ends nor cancels the work.
pub struct TaskHandle<T> {
    id: TaskId,
    cancellation: CancellationToken,
    result: oneshot::Receiver<Result<T, TaskCrashed>>,
}

impl<T> TaskHandle<T> {
    pub fn id(&self) -> TaskId {
        self.id
    }

    pub fn cancel(&self) -> bool {
        self.cancellation.cancel()
    }

    pub async fn join(self) -> Result<T, TaskCrashed> {
        self.result.await.unwrap_or(Err(TaskCrashed))
    }

    /// The same, but the work is cancelled once `stop` is over.
    pub async fn join_or_stop(mut self, stop: impl Future) -> Result<T, TaskCrashed> {
        tokio::select! {
            biased;
            ended = &mut self.result => return ended.unwrap_or(Err(TaskCrashed)),
            _ = stop => self.cancel(),
        };
        self.join().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Exclusions;

    #[tokio::test]
    async fn closing_ends_what_runs_and_accepts_nothing_more() {
        let owner = TaskOwner::new(1);
        let work = owner
            .try_spawn((), |cancel| async move { cancel.cancelled().await })
            .unwrap();
        assert_eq!(
            owner.try_spawn((), |_| async {}).err(),
            Some(SpawnError::AtCapacity)
        );
        owner.shutdown(Duration::from_secs(5)).await.unwrap();
        work.join().await.unwrap();
        assert_eq!(
            owner.try_spawn((), |_| async {}).err(),
            Some(SpawnError::Closed)
        );
    }

    #[tokio::test]
    async fn nothing_keeps_the_app_open_for_good() {
        let owner = TaskOwner::new(1);
        let _stuck = owner
            .try_spawn((), |_| std::future::pending::<()>())
            .unwrap();
        let ended = owner.shutdown(Duration::from_millis(10)).await;
        assert_eq!(ended, Err(StillBusy));
    }

    #[tokio::test]
    async fn what_crashed_work_held_stays_locked_until_the_next_start() {
        let owner = TaskOwner::new(1);
        let exclusions = Exclusions::new();
        let lease = exclusions.try_acquire(["instance"], []).unwrap();
        let work = owner
            .try_spawn(lease, |_| async { panic!("crashed on purpose") })
            .unwrap();
        assert_eq!(work.join().await, Err::<(), _>(TaskCrashed));
        assert!(exclusions.try_acquire(["instance"], []).is_err());
    }
}
