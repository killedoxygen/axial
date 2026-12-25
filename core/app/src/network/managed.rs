//! Transfers of mods, packs and their files.

use std::time::Duration;

use axial_minecraft::download::{
    RetryPolicy, TransferClient, TransferClientConfig, TransferOrigin,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(90);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Goes through the same proxies and follows the same redirects as game files.
pub fn transfer_client(url: &reqwest::Url) -> Option<TransferClient> {
    let config = TransferClientConfig::bounded(
        CONNECT_TIMEOUT,
        IDLE_READ_TIMEOUT,
        REQUEST_TIMEOUT,
        vec![TransferOrigin::from_url(url).ok()?],
    )
    .ok()?;
    TransferClient::build(config).ok()
}

/// Retains the managed transfer's finite, transient-failure-only retry policy.
/// Digest, size, admission, cancellation and filesystem failures are not retried.
pub fn managed_transfer_retry_policy() -> RetryPolicy {
    RetryPolicy::transient(&axial_minecraft::http::RETRY_DELAYS)
        .expect("fixed managed transfer retry policy is valid")
}
