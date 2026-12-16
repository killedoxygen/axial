//! User-owned instance resources. File selectors never confer root authority.

pub mod folders;
pub mod metadata;
pub mod mods;
pub mod packs;
pub mod screenshots;
mod service;
pub mod worlds;
pub use service::{
    InstanceLogInfo, InstanceLogTailResponse, InstanceResourcesResponse, ResourceCommand,
    ResourceError, ResourceService,
};

fn timestamp(nanoseconds: u64) -> String {
    time::UtcDateTime::from_unix_timestamp_nanos(i128::from(nanoseconds))
        .map(crate::timestamp::rfc3339)
        .unwrap_or_default()
}
