//! Work that outlives the request that asked for it, and what it has to itself.

mod cancellation;
mod exclusion;
mod owner;

pub use cancellation::CancellationToken;
pub use exclusion::{ArtifactKey, ExclusionError, ExclusionLease, Exclusions};
pub use owner::{SpawnError, StillBusy, TaskCrashed, TaskHandle, TaskId, TaskOwner};
