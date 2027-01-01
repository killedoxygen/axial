use std::future::Future;
use tokio::sync::watch;

/// Asks work to stop. How it ended is up to the work.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    requested: watch::Sender<bool>,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.requested.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.requested.borrow()
    }

    /// Also returns if it was cancelled before.
    pub async fn cancelled(&self) {
        let mut requested = self.requested.subscribe();
        // The sender lives in `self`, so this only ends with the request.
        let _ = requested.wait_for(|requested| *requested).await;
    }

    /// Does the work until somebody cancels.
    pub async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            () = self.cancelled() => None,
            result = work => Some(result),
        }
    }
}
