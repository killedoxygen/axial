pub use crate::cancellation::Cancellation as TransferCancellation;
use crate::cancellation::{self, Canceller, ThreadCancellation};
use crate::managed::fs::ManagedTransferEffectSettlement;
use axial_fs::{
    FileCapability, SyncMode, TransientCreationObligation, TransientDestination,
    TransientDestinationCancelObligation, TransientDestinationCancelOutcome,
    TransientDiscardObligation, TransientDiscardOutcome, TransientPublicationBatch,
    TransientPublicationBatchObligation, TransientPublicationBatchOutcome,
    TransientPublicationMember, TransientStage, TransientStageCreateOutcome, TransientStageSealed,
};
use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};
use futures_util::FutureExt as _;
use hex::FromHex as _;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_ENCODING};
use sha1::{Digest as _, Sha1};
use sha2::Sha512;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU64;
use std::panic::AssertUnwindSafe;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const FRAME_BYTES: usize = 64 * 1024;
const FRAME_CAPACITY: usize = 8;
const STREAM_SCRATCH_BYTES: u64 = FRAME_BYTES as u64 * (FRAME_CAPACITY as u64 + 1);
const MAX_ATTEMPTS: usize = 8;
const MAX_RETRY_DELAYS: usize = MAX_ATTEMPTS - 1;
const MAX_FAILURE_EVENTS: usize = MAX_ATTEMPTS;
const MAX_REDIRECTS: usize = 8;
const MAX_TRANSFER_ORIGINS: usize = 8;
const MAX_PINNED_ADDRESSES_PER_ORIGIN: usize = 32;
const MAX_CONNECT_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const MAX_IDLE_READ_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_REQUEST_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);
const MAX_RETRY_WINDOW: Duration = Duration::from_secs(2 * 60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferByteContract {
    Exact(NonZeroU64),
    AtMost(NonZeroU64),
    Below(NonZeroU64),
}

impl TransferByteContract {
    fn limit(self) -> u64 {
        match self {
            Self::Exact(value) | Self::AtMost(value) | Self::Below(value) => value.get(),
        }
    }

    fn admits_partial(self, observed: u64) -> bool {
        match self {
            Self::Exact(limit) | Self::AtMost(limit) => observed <= limit.get(),
            Self::Below(limit) => observed < limit.get(),
        }
    }

    fn admits_final(self, observed: u64) -> bool {
        match self {
            Self::Exact(expected) => observed == expected.get(),
            Self::AtMost(limit) => observed <= limit.get(),
            Self::Below(limit) => observed < limit.get(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferDigestAlgorithm {
    Sha1,
    Sha512,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferDigestParseError {
    InvalidSha1,
    InvalidSha512,
}

impl fmt::Display for TransferDigestParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSha1 => formatter.write_str("invalid SHA-1 digest"),
            Self::InvalidSha512 => formatter.write_str("invalid SHA-512 digest"),
        }
    }
}

impl std::error::Error for TransferDigestParseError {}

#[derive(Clone, Default, Eq, PartialEq)]
pub struct ExpectedTransferDigests {
    sha1: Option<[u8; 20]>,
    sha512: Option<[u8; 64]>,
}

impl fmt::Debug for ExpectedTransferDigests {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ExpectedTransferDigests")
            .field("sha1", &self.sha1.is_some())
            .field("sha512", &self.sha512.is_some())
            .finish()
    }
}

impl ExpectedTransferDigests {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn sha1(digest: [u8; 20]) -> Self {
        Self {
            sha1: Some(digest),
            sha512: None,
        }
    }

    pub fn sha512(digest: [u8; 64]) -> Self {
        Self {
            sha1: None,
            sha512: Some(digest),
        }
    }

    pub fn both(sha1: [u8; 20], sha512: [u8; 64]) -> Self {
        Self {
            sha1: Some(sha1),
            sha512: Some(sha512),
        }
    }

    pub fn from_hex(
        sha1: Option<&str>,
        sha512: Option<&str>,
    ) -> Result<Self, TransferDigestParseError> {
        Ok(Self {
            sha1: sha1
                .map(|value| {
                    <[u8; 20]>::from_hex(value).map_err(|_| TransferDigestParseError::InvalidSha1)
                })
                .transpose()?,
            sha512: sha512
                .map(|value| {
                    <[u8; 64]>::from_hex(value).map_err(|_| TransferDigestParseError::InvalidSha512)
                })
                .transpose()?,
        })
    }

    pub fn expected_sha1(&self) -> Option<&[u8; 20]> {
        self.sha1.as_ref()
    }

    pub fn expected_sha512(&self) -> Option<&[u8; 64]> {
        self.sha512.as_ref()
    }

    fn is_authenticated(&self) -> bool {
        self.sha1.is_some() || self.sha512.is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferContractError {
    MissingDigest,
}

impl fmt::Display for TransferContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("authenticated transfer contract requires a digest")
    }
}

impl std::error::Error for TransferContractError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferContract {
    bytes: TransferByteContract,
    digests: ExpectedTransferDigests,
}

impl TransferContract {
    pub fn unauthenticated_at_most(limit: NonZeroU64) -> Self {
        Self {
            bytes: TransferByteContract::AtMost(limit),
            digests: ExpectedTransferDigests::none(),
        }
    }

    pub fn authenticated_exact(
        size: NonZeroU64,
        digests: ExpectedTransferDigests,
    ) -> Result<Self, TransferContractError> {
        Self::authenticated(TransferByteContract::Exact(size), digests)
    }

    pub fn authenticated_below(
        limit: NonZeroU64,
        digests: ExpectedTransferDigests,
    ) -> Result<Self, TransferContractError> {
        Self::authenticated(TransferByteContract::Below(limit), digests)
    }

    fn authenticated(
        bytes: TransferByteContract,
        digests: ExpectedTransferDigests,
    ) -> Result<Self, TransferContractError> {
        if !digests.is_authenticated() {
            return Err(TransferContractError::MissingDigest);
        }
        Ok(Self { bytes, digests })
    }

    pub fn bytes(&self) -> TransferByteContract {
        self.bytes
    }

    pub fn digests(&self) -> &ExpectedTransferDigests {
        &self.digests
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetryPolicyError {
    TooManyAttempts,
    ZeroDelay,
    DelayExceedsMaximum,
    RetryWindowExceedsMaximum,
}

impl fmt::Display for RetryPolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyAttempts => {
                formatter.write_str("transfer retry policy exceeds eight attempts")
            }
            Self::ZeroDelay => formatter.write_str("transfer retry delay must be positive"),
            Self::DelayExceedsMaximum => {
                formatter.write_str("transfer retry delay exceeds its maximum")
            }
            Self::RetryWindowExceedsMaximum => {
                formatter.write_str("transfer retry window exceeds its maximum")
            }
        }
    }
}

impl std::error::Error for RetryPolicyError {}

#[derive(Clone)]
pub struct RetryPolicy {
    delays: [Duration; MAX_RETRY_DELAYS],
    delay_count: u8,
}

impl fmt::Debug for RetryPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RetryPolicy")
            .field("attempts", &(usize::from(self.delay_count) + 1))
            .finish()
    }
}

impl RetryPolicy {
    pub fn none() -> Self {
        Self {
            delays: [Duration::ZERO; MAX_RETRY_DELAYS],
            delay_count: 0,
        }
    }

    /// Retries network failures and transient provider statuses after each delay.
    pub fn transient(delays: &[Duration]) -> Result<Self, RetryPolicyError> {
        if delays.len() > MAX_RETRY_DELAYS {
            return Err(RetryPolicyError::TooManyAttempts);
        }
        let mut retry_window = Duration::ZERO;
        for delay in delays {
            if delay.is_zero() {
                return Err(RetryPolicyError::ZeroDelay);
            }
            if *delay > MAX_RETRY_DELAY {
                return Err(RetryPolicyError::DelayExceedsMaximum);
            }
            retry_window = retry_window
                .checked_add(*delay)
                .filter(|window| *window <= MAX_RETRY_WINDOW)
                .ok_or(RetryPolicyError::RetryWindowExceedsMaximum)?;
        }
        let mut owned = [Duration::ZERO; MAX_RETRY_DELAYS];
        owned[..delays.len()].copy_from_slice(delays);
        Ok(Self {
            delays: owned,
            delay_count: delays.len() as u8,
        })
    }

    fn delay_after(&self, attempt: usize) -> Option<Duration> {
        (attempt < usize::from(self.delay_count)).then(|| self.delays[attempt])
    }
}

pub trait ManagedTransferEffectAuthority: Send + Sync {
    fn require_transfer_effects_settled(&self) -> io::Result<()>;
}

struct ManagedTransferAuthorityInner {
    _retained: Arc<dyn Send + Sync>,
    settlement: Option<Arc<dyn ManagedTransferEffectAuthority>>,
}

pub struct ManagedTransferAuthority {
    inner: Arc<ManagedTransferAuthorityInner>,
}

impl fmt::Debug for ManagedTransferAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ManagedTransferAuthority")
            .finish_non_exhaustive()
    }
}

impl ManagedTransferAuthority {
    pub fn retain<T>(authority: Arc<T>) -> Self
    where
        T: Send + Sync + 'static,
    {
        Self {
            inner: Arc::new(ManagedTransferAuthorityInner {
                _retained: authority,
                settlement: None,
            }),
        }
    }

    pub fn retain_with_effect_settlement<T>(authority: Arc<T>) -> Self
    where
        T: ManagedTransferEffectAuthority + 'static,
    {
        let retained: Arc<dyn Send + Sync> = authority.clone();
        let settlement: Arc<dyn ManagedTransferEffectAuthority> = authority;
        Self {
            inner: Arc::new(ManagedTransferAuthorityInner {
                _retained: retained,
                settlement: Some(settlement),
            }),
        }
    }

    pub(crate) fn retained(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }

    pub(crate) fn shares_retained_authority(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

#[must_use = "terminal transfer authority must settle its owning operation"]
pub struct ManagedTransferTerminalAuthority {
    authority: ManagedTransferAuthority,
}

impl fmt::Debug for ManagedTransferTerminalAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ManagedTransferTerminalAuthority")
            .finish_non_exhaustive()
    }
}

impl ManagedTransferTerminalAuthority {
    fn new(authority: ManagedTransferAuthority) -> Self {
        Self { authority }
    }

    pub(crate) fn shares_retained_authority(&self, authority: &ManagedTransferAuthority) -> bool {
        self.authority.shares_retained_authority(authority)
    }
}

#[must_use = "transfer target cancellation must be terminal or retained"]
pub enum TransferTargetCancelOutcome {
    Cancelled(ManagedTransferTerminalAuthority),
    Pending(TransferTargetCancelObligation),
}

impl fmt::Debug for TransferTargetCancelOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            Self::Cancelled(_) => "Cancelled",
            Self::Pending(_) => "Pending",
        };
        formatter
            .debug_struct("TransferTargetCancelOutcome")
            .field("variant", &variant)
            .finish()
    }
}

#[must_use = "pending transfer target cancellation authority must be reconciled"]
pub struct TransferTargetCancelObligation {
    authority: ManagedTransferAuthority,
    obligation: Option<TransientDestinationCancelObligation>,
}

impl fmt::Debug for TransferTargetCancelObligation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferTargetCancelObligation")
            .finish_non_exhaustive()
    }
}

impl TransferTargetCancelObligation {
    pub fn reconcile(mut self) -> TransferTargetCancelOutcome {
        let obligation = self
            .obligation
            .take()
            .expect("transfer target cancellation retains native authority");
        map_target_cancel(obligation.reconcile(), self.authority)
    }
}

fn map_target_cancel(
    outcome: TransientDestinationCancelOutcome,
    authority: ManagedTransferAuthority,
) -> TransferTargetCancelOutcome {
    match outcome {
        TransientDestinationCancelOutcome::Cancelled => {
            TransferTargetCancelOutcome::Cancelled(ManagedTransferTerminalAuthority::new(authority))
        }
        TransientDestinationCancelOutcome::Pending(obligation) => {
            TransferTargetCancelOutcome::Pending(TransferTargetCancelObligation {
                authority,
                obligation: Some(obligation),
            })
        }
    }
}

#[must_use = "transfer targets retain an admitted destination and operation authority"]
pub struct CreateOnlyTransferTarget {
    destination: TransientDestination,
    authority: ManagedTransferAuthority,
}

impl fmt::Debug for CreateOnlyTransferTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateOnlyTransferTarget")
            .finish_non_exhaustive()
    }
}

impl CreateOnlyTransferTarget {
    pub fn new(destination: TransientDestination, authority: ManagedTransferAuthority) -> Self {
        Self {
            destination,
            authority,
        }
    }

    pub fn cancel(self) -> TransferTargetCancelOutcome {
        map_target_cancel(self.destination.cancel(), self.authority)
    }
}

#[must_use = "transfer targets retain an admitted destination and operation authority"]
pub struct SourceOnlyTransferTarget {
    destination: TransientDestination,
    authority: ManagedTransferAuthority,
}

impl fmt::Debug for SourceOnlyTransferTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourceOnlyTransferTarget")
            .finish_non_exhaustive()
    }
}

impl SourceOnlyTransferTarget {
    pub fn new(destination: TransientDestination, authority: ManagedTransferAuthority) -> Self {
        Self {
            destination,
            authority,
        }
    }

    pub fn cancel(self) -> TransferTargetCancelOutcome {
        map_target_cancel(self.destination.cancel(), self.authority)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferFailureKind {
    Cancelled,
    Network,
    RequestPolicy,
    ProviderStatus(u16),
    ContentEncodingRejected,
    ContentLengthContractMismatch {
        declared: u64,
        contract: TransferByteContract,
    },
    ContentLengthMismatch {
        declared: u64,
        observed: u64,
    },
    ByteLimitExceeded {
        limit: u64,
        observed: u64,
    },
    SizeMismatch {
        expected: u64,
        observed: u64,
    },
    ByteCountOverflow,
    ProducerWorkerMismatch {
        producer: u64,
        writer: u64,
    },
    DigestMismatch(TransferDigestAlgorithm),
    SourceRead(io::ErrorKind),
    StageCreate(io::ErrorKind),
    StageWrite(io::ErrorKind),
    StageSeal(io::ErrorKind),
    ChannelClosed,
    WorkerStopped,
}

impl TransferFailureKind {
    pub fn is_retryable(self) -> bool {
        match self {
            Self::Network => true,
            Self::ProviderStatus(status) => crate::http::is_retryable_status(status),
            _ => false,
        }
    }

    fn is_writer_local(self) -> bool {
        matches!(
            self,
            Self::ByteLimitExceeded { .. }
                | Self::SizeMismatch { .. }
                | Self::ByteCountOverflow
                | Self::ProducerWorkerMismatch { .. }
                | Self::DigestMismatch(_)
                | Self::SourceRead(_)
                | Self::StageCreate(_)
                | Self::StageWrite(_)
                | Self::StageSeal(_)
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransferFailureEvent {
    attempt: u8,
    kind: TransferFailureKind,
}

impl TransferFailureEvent {
    pub fn attempt(&self) -> u8 {
        self.attempt
    }

    pub fn kind(&self) -> TransferFailureKind {
        self.kind
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferFailureReport {
    attempts: u8,
    last: TransferFailureKind,
    events: Vec<TransferFailureEvent>,
}

impl TransferFailureReport {
    pub fn attempts(&self) -> u8 {
        self.attempts
    }

    pub fn last(&self) -> TransferFailureKind {
        self.last
    }

    pub fn events(&self) -> &[TransferFailureEvent] {
        &self.events
    }

    fn single(kind: TransferFailureKind) -> Self {
        Self {
            attempts: 0,
            last: kind,
            events: vec![TransferFailureEvent { attempt: 0, kind }],
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(kind: TransferFailureKind) -> Self {
        Self::single(kind)
    }
}

struct FailureTrace {
    attempts: u8,
    last: TransferFailureKind,
    events: Vec<TransferFailureEvent>,
}

impl FailureTrace {
    fn new() -> Self {
        Self {
            attempts: 0,
            last: TransferFailureKind::WorkerStopped,
            events: Vec::with_capacity(MAX_FAILURE_EVENTS),
        }
    }

    fn record(&mut self, attempt: usize, kind: TransferFailureKind) {
        self.attempts = u8::try_from(attempt + 1).unwrap_or(MAX_ATTEMPTS as u8);
        self.record_terminal(kind);
    }

    fn record_terminal(&mut self, kind: TransferFailureKind) {
        self.last = kind;
        if self.events.len() < MAX_FAILURE_EVENTS {
            self.events.push(TransferFailureEvent {
                attempt: self.attempts,
                kind,
            });
        }
    }

    fn report(&self) -> TransferFailureReport {
        TransferFailureReport {
            attempts: self.attempts,
            last: self.last,
            events: self.events.clone(),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct VerifiedTransferDigests {
    sha1: Option<[u8; 20]>,
    sha512: Option<[u8; 64]>,
}

impl fmt::Debug for VerifiedTransferDigests {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VerifiedTransferDigests")
            .field("sha1", &self.sha1.is_some())
            .field("sha512", &self.sha512.is_some())
            .finish()
    }
}

impl VerifiedTransferDigests {
    pub fn sha1(&self) -> Option<&[u8; 20]> {
        self.sha1.as_ref()
    }

    pub fn sha512(&self) -> Option<&[u8; 64]> {
        self.sha512.as_ref()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct TransferReport {
    attempts: u8,
    bytes: u64,
    declared_length: Option<u64>,
    digests: VerifiedTransferDigests,
}

impl fmt::Debug for TransferReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferReport")
            .field("attempts", &self.attempts)
            .field("bytes", &self.bytes)
            .field("declared_length", &self.declared_length)
            .field("sha1", &self.digests.sha1.is_some())
            .field("sha512", &self.digests.sha512.is_some())
            .finish()
    }
}

impl TransferReport {
    pub fn attempts(&self) -> u8 {
        self.attempts
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn digests(&self) -> &VerifiedTransferDigests {
        &self.digests
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferOriginError {
    UserInfo,
    UnsupportedScheme,
    MissingHost,
}

impl fmt::Display for TransferOriginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UserInfo => formatter.write_str("transfer origins cannot contain userinfo"),
            Self::UnsupportedScheme => {
                formatter.write_str("transfer origin scheme is not admitted")
            }
            Self::MissingHost => formatter.write_str("transfer origin host is missing"),
        }
    }
}

impl std::error::Error for TransferOriginError {}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum TransferOriginScheme {
    Https,
    #[cfg(any(test, feature = "test-support"))]
    LoopbackHttp,
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub struct TransferOrigin {
    scheme: TransferOriginScheme,
    host: Box<str>,
    port: u16,
}

impl fmt::Debug for TransferOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferOrigin")
            .field("scheme", &self.scheme)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl TransferOrigin {
    pub fn from_url(url: &reqwest::Url) -> Result<Self, TransferOriginError> {
        if url.scheme() != "https" {
            return Err(TransferOriginError::UnsupportedScheme);
        }
        Self::validated(url, TransferOriginScheme::Https)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn from_loopback_http_for_test_support(
        url: &reqwest::Url,
    ) -> Result<Self, TransferOriginError> {
        if !crate::http::is_loopback_http(url) {
            return Err(TransferOriginError::UnsupportedScheme);
        }
        Self::validated(url, TransferOriginScheme::LoopbackHttp)
    }

    fn validated(
        url: &reqwest::Url,
        scheme: TransferOriginScheme,
    ) -> Result<Self, TransferOriginError> {
        if !url.username().is_empty() || url.password().is_some() {
            return Err(TransferOriginError::UserInfo);
        }
        Ok(Self {
            scheme,
            host: url
                .host_str()
                .ok_or(TransferOriginError::MissingHost)?
                .into(),
            port: url
                .port_or_known_default()
                .expect("admitted HTTP schemes have an effective port"),
        })
    }

    fn admits(&self, url: &reqwest::Url) -> bool {
        let scheme_matches = match self.scheme {
            TransferOriginScheme::Https => url.scheme() == "https",
            #[cfg(any(test, feature = "test-support"))]
            TransferOriginScheme::LoopbackHttp => crate::http::is_loopback_http(url),
        };
        url.username().is_empty()
            && url.password().is_none()
            && scheme_matches
            && url.host_str().is_some_and(|host| host == &*self.host)
            && url.port_or_known_default() == Some(self.port)
    }
}

fn parse_transfer_literal_ip(host: &str) -> Option<IpAddr> {
    host.strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
        .parse()
        .ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinnedTransferOriginError {
    TestOnlyOrigin,
    MissingAddresses,
    TooManyAddresses,
    AddressPortMismatch,
    NonPublicAddress,
    HostAddressMismatch,
    DuplicateAddress,
}

impl fmt::Display for PinnedTransferOriginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::TestOnlyOrigin => "only HTTPS origins can be publicly pinned",
            Self::MissingAddresses => "pinned transfer origin has no addresses",
            Self::TooManyAddresses => "pinned transfer origin exceeds its address maximum",
            Self::AddressPortMismatch => "pinned transfer address does not match the origin port",
            Self::NonPublicAddress => "pinned transfer address is not public",
            Self::HostAddressMismatch => "pinned transfer address does not match its IP host",
            Self::DuplicateAddress => "pinned transfer origin contains a duplicate address",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for PinnedTransferOriginError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinnedTransferOrigin {
    origin: TransferOrigin,
    addresses: Vec<SocketAddr>,
}

impl PinnedTransferOrigin {
    pub fn public(
        origin: TransferOrigin,
        addresses: Vec<SocketAddr>,
    ) -> Result<Self, PinnedTransferOriginError> {
        if origin.scheme != TransferOriginScheme::Https {
            return Err(PinnedTransferOriginError::TestOnlyOrigin);
        }
        if addresses.is_empty() {
            return Err(PinnedTransferOriginError::MissingAddresses);
        }
        if addresses.len() > MAX_PINNED_ADDRESSES_PER_ORIGIN {
            return Err(PinnedTransferOriginError::TooManyAddresses);
        }
        let literal_host = parse_transfer_literal_ip(&origin.host);
        for (index, address) in addresses.iter().enumerate() {
            if address.port() != origin.port {
                return Err(PinnedTransferOriginError::AddressPortMismatch);
            }
            if !is_public_transfer_address(address.ip()) {
                return Err(PinnedTransferOriginError::NonPublicAddress);
            }
            if literal_host.is_some_and(|host| host != address.ip()) {
                return Err(PinnedTransferOriginError::HostAddressMismatch);
            }
            if addresses[..index].contains(address) {
                return Err(PinnedTransferOriginError::DuplicateAddress);
            }
        }
        Ok(Self { origin, addresses })
    }
}

fn is_public_transfer_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_transfer_ipv4(address),
        IpAddr::V6(address) => is_public_transfer_ipv6(address),
    }
}

fn is_public_transfer_ipv4(address: Ipv4Addr) -> bool {
    let [first, second, third, _] = address.octets();
    !(first == 0
        || first == 10
        || first == 127
        || first >= 224
        || (first == 100 && (64..=127).contains(&second))
        || (first == 169 && second == 254)
        || (first == 172 && (16..=31).contains(&second))
        || (first == 192 && second == 168)
        || (first == 192 && second == 0 && matches!(third, 0 | 2))
        || (first == 192 && second == 88 && third == 99)
        || (first == 198 && matches!(second, 18 | 19))
        || (first == 198 && second == 51 && third == 100)
        || (first == 203 && second == 0 && third == 113))
}

fn is_public_transfer_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    let is_global_unicast = (segments[0] & 0xe000) == 0x2000;
    let is_iana_special_2001 = segments[0] == 0x2001 && segments[1] <= 0x01ff;
    let is_documentation_2001 = segments[0] == 0x2001 && segments[1] == 0x0db8;
    let is_deprecated_6to4 = segments[0] == 0x2002;
    let is_documentation_3fff = segments[0] == 0x3fff && (segments[1] & 0xf000) == 0;
    is_global_unicast
        && !is_iana_special_2001
        && !is_documentation_2001
        && !is_deprecated_6to4
        && !is_documentation_3fff
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferTimeoutKind {
    Connect,
    IdleRead,
    Request,
}

impl fmt::Display for TransferTimeoutKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect => formatter.write_str("connect"),
            Self::IdleRead => formatter.write_str("idle-read"),
            Self::Request => formatter.write_str("request"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferClientConfigError {
    ZeroTimeout(TransferTimeoutKind),
    TimeoutExceedsMaximum(TransferTimeoutKind),
    TimeoutExceedsRequest(TransferTimeoutKind),
    MissingOrigins,
    TooManyOrigins,
    DuplicateOrigin,
    AmbiguousPinnedHost,
}

impl fmt::Display for TransferClientConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroTimeout(kind) => write!(formatter, "{kind} timeout must be positive"),
            Self::TimeoutExceedsMaximum(kind) => {
                write!(formatter, "{kind} timeout exceeds the transfer maximum")
            }
            Self::TimeoutExceedsRequest(kind) => {
                write!(
                    formatter,
                    "{kind} timeout exceeds the overall request timeout"
                )
            }
            Self::MissingOrigins => formatter.write_str("transfer origin set is empty"),
            Self::TooManyOrigins => formatter.write_str("transfer origin set exceeds its maximum"),
            Self::DuplicateOrigin => {
                formatter.write_str("transfer origin set contains a duplicate")
            }
            Self::AmbiguousPinnedHost => {
                formatter.write_str("pinned transfer origins contain an ambiguous host")
            }
        }
    }
}

impl std::error::Error for TransferClientConfigError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferClientConfig {
    connect_timeout: Duration,
    idle_read_timeout: Duration,
    request_timeout: Duration,
    origins: Vec<TransferOrigin>,
    pinned_origins: Vec<PinnedTransferOrigin>,
}

impl TransferClientConfig {
    pub fn bounded(
        connect_timeout: Duration,
        idle_read_timeout: Duration,
        request_timeout: Duration,
        origins: Vec<TransferOrigin>,
    ) -> Result<Self, TransferClientConfigError> {
        validate_timeout(
            TransferTimeoutKind::Connect,
            connect_timeout,
            MAX_CONNECT_TIMEOUT,
        )?;
        validate_timeout(
            TransferTimeoutKind::IdleRead,
            idle_read_timeout,
            MAX_IDLE_READ_TIMEOUT,
        )?;
        validate_timeout(
            TransferTimeoutKind::Request,
            request_timeout,
            MAX_REQUEST_TIMEOUT,
        )?;
        for (kind, timeout) in [
            (TransferTimeoutKind::Connect, connect_timeout),
            (TransferTimeoutKind::IdleRead, idle_read_timeout),
        ] {
            if timeout > request_timeout {
                return Err(TransferClientConfigError::TimeoutExceedsRequest(kind));
            }
        }
        if origins.is_empty() {
            return Err(TransferClientConfigError::MissingOrigins);
        }
        if origins.len() > MAX_TRANSFER_ORIGINS {
            return Err(TransferClientConfigError::TooManyOrigins);
        }
        for (index, origin) in origins.iter().enumerate() {
            if origins[..index].contains(origin) {
                return Err(TransferClientConfigError::DuplicateOrigin);
            }
        }
        Ok(Self {
            connect_timeout,
            idle_read_timeout,
            request_timeout,
            origins,
            pinned_origins: Vec::new(),
        })
    }

    pub fn bounded_pinned_public(
        connect_timeout: Duration,
        idle_read_timeout: Duration,
        request_timeout: Duration,
        pinned_origins: Vec<PinnedTransferOrigin>,
    ) -> Result<Self, TransferClientConfigError> {
        let origins = pinned_origins
            .iter()
            .map(|pinned| pinned.origin.clone())
            .collect();
        let mut config =
            Self::bounded(connect_timeout, idle_read_timeout, request_timeout, origins)?;
        for (index, pinned) in pinned_origins.iter().enumerate() {
            if pinned_origins[..index]
                .iter()
                .any(|previous| previous.origin.host == pinned.origin.host)
            {
                return Err(TransferClientConfigError::AmbiguousPinnedHost);
            }
        }
        config.pinned_origins = pinned_origins;
        Ok(config)
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }
}

fn validate_timeout(
    kind: TransferTimeoutKind,
    timeout: Duration,
    maximum: Duration,
) -> Result<(), TransferClientConfigError> {
    if timeout.is_zero() {
        Err(TransferClientConfigError::ZeroTimeout(kind))
    } else if timeout > maximum {
        Err(TransferClientConfigError::TimeoutExceedsMaximum(kind))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransferClientBuildError;

impl fmt::Display for TransferClientBuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("managed transfer client could not be built")
    }
}

impl std::error::Error for TransferClientBuildError {}

#[derive(Clone)]
pub struct TransferClient {
    checkpoints: super::checkpoints::Checkpoints,
    inner: reqwest::Client,
    origins: Arc<[TransferOrigin]>,
}

impl fmt::Debug for TransferClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferClient")
            .finish_non_exhaustive()
    }
}

impl TransferClient {
    pub fn build(config: TransferClientConfig) -> Result<Self, TransferClientBuildError> {
        let origins: Arc<[TransferOrigin]> = config.origins.into();
        let redirect_origins = Arc::clone(&origins);
        let pinned_public = !config.pinned_origins.is_empty();
        let mut builder = crate::http::builder()
            .connect_timeout(config.connect_timeout)
            .read_timeout(config.idle_read_timeout)
            .timeout(config.request_timeout)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if transfer_redirect_admitted(
                    &redirect_origins,
                    pinned_public,
                    attempt.previous(),
                    attempt.url(),
                ) {
                    attempt.follow()
                } else {
                    attempt.error(TransferRedirectPolicyError)
                }
            }))
            .referer(false)
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd();
        if pinned_public {
            builder = builder.no_proxy();
        }
        for pinned in config.pinned_origins {
            if parse_transfer_literal_ip(&pinned.origin.host).is_none() {
                builder = builder.resolve_to_addrs(&pinned.origin.host, &pinned.addresses);
            }
        }
        builder
            .build()
            .map(|inner| Self {
                inner,
                origins,
                checkpoints: Default::default(),
            })
            .map_err(|_| TransferClientBuildError)
    }

    pub(crate) fn with_checkpoints(mut self, checkpoints: super::checkpoints::Checkpoints) -> Self {
        self.checkpoints = checkpoints;
        self
    }

    pub(crate) fn request(&self, url: &reqwest::Url) -> Option<reqwest::RequestBuilder> {
        self.admits_url(url).then(|| {
            self.inner
                .get(url.clone())
                .headers(identity_request_headers())
        })
    }

    pub fn admits_url(&self, url: &reqwest::Url) -> bool {
        self.origins.iter().any(|origin| origin.admits(url))
    }
}

fn transfer_redirect_admitted(
    origins: &[TransferOrigin],
    pinned_public: bool,
    previous: &[reqwest::Url],
    destination: &reqwest::Url,
) -> bool {
    if previous.len() >= MAX_REDIRECTS {
        return false;
    }
    let Some(originating_url) = previous.first() else {
        return false;
    };
    if pinned_public {
        origins
            .iter()
            .find(|origin| origin.admits(originating_url))
            .is_some_and(|origin| origin.admits(destination))
    } else {
        origins.iter().any(|origin| origin.admits(destination))
    }
}

#[derive(Debug)]
struct TransferRedirectPolicyError;

impl fmt::Display for TransferRedirectPolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("redirect violates managed transfer policy")
    }
}

impl std::error::Error for TransferRedirectPolicyError {}

/// Cancels its transfers when dropped, so an abandoned owner cannot leave them running.
pub struct TransferCancellationSender {
    canceller: Canceller,
}

impl fmt::Debug for TransferCancellationSender {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferCancellationSender")
            .finish_non_exhaustive()
    }
}

impl TransferCancellationSender {
    pub fn cancel(&self) {
        self.canceller.cancel();
    }
}

impl Drop for TransferCancellationSender {
    fn drop(&mut self) {
        self.canceller.cancel();
    }
}

pub fn transfer_cancellation_channel() -> (TransferCancellationSender, TransferCancellation) {
    let (canceller, cancellation) = cancellation::channel();
    (TransferCancellationSender { canceller }, cancellation)
}

#[must_use = "transfer outcomes retain verified data or unsettled effect authority"]
pub enum TransferOutcome<T> {
    Complete(T),
    Failed {
        report: TransferFailureReport,
        authority: ManagedTransferTerminalAuthority,
    },
    CleanupPending(TransferCleanupObligation),
    Unsettled(TransferUnsettledObligation),
}

impl<T> fmt::Debug for TransferOutcome<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            Self::Complete(_) => "Complete",
            Self::Failed { .. } => "Failed",
            Self::CleanupPending(_) => "CleanupPending",
            Self::Unsettled(_) => "Unsettled",
        };
        formatter
            .debug_struct("TransferOutcome")
            .field("variant", &variant)
            .finish()
    }
}

#[must_use = "unsettled transfer authority must follow exact effect settlement"]
pub struct TransferUnsettledObligation {
    report: TransferFailureReport,
    authority: ManagedTransferAuthority,
}

impl fmt::Debug for TransferUnsettledObligation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferUnsettledObligation")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl TransferUnsettledObligation {
    fn new(report: TransferFailureReport, authority: ManagedTransferAuthority) -> Self {
        Self { report, authority }
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        report: TransferFailureReport,
        authority: ManagedTransferAuthority,
    ) -> Self {
        Self::new(report, authority)
    }

    pub fn report(&self) -> &TransferFailureReport {
        &self.report
    }

    pub fn reconcile_retained_effects(
        self,
    ) -> Result<(TransferFailureReport, ManagedTransferTerminalAuthority), Self> {
        let Some(settlement) = self.authority.inner.settlement.as_ref() else {
            return Err(self);
        };
        if settlement.require_transfer_effects_settled().is_err() {
            return Err(self);
        }
        Ok((
            self.report,
            ManagedTransferTerminalAuthority::new(self.authority),
        ))
    }

    pub(crate) fn shares_retained_authority(&self, authority: &ManagedTransferAuthority) -> bool {
        self.authority.shares_retained_authority(authority)
    }

    pub(crate) fn reconcile_after_effect_settlement(
        self,
        settlement: &ManagedTransferEffectSettlement,
    ) -> Result<(TransferFailureReport, ManagedTransferTerminalAuthority), Self> {
        if !settlement.shares_retained_authority(&self.authority) {
            return Err(self);
        }
        Ok((
            self.report,
            ManagedTransferTerminalAuthority::new(self.authority),
        ))
    }
}

enum TransferCleanupState {
    Creation(TransientCreationObligation),
    Discard(TransientDiscardObligation),
    DestinationCancel(TransientDestinationCancelObligation),
}

#[must_use = "pending transfer cleanup authority must be reconciled"]
pub struct TransferCleanupObligation {
    report: TransferFailureReport,
    authority: ManagedTransferAuthority,
    state: Option<TransferCleanupState>,
}

impl fmt::Debug for TransferCleanupObligation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferCleanupObligation")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

#[must_use = "transfer cleanup resolution must be terminal or retained"]
pub enum TransferCleanupResolution {
    Discarded {
        report: TransferFailureReport,
        authority: ManagedTransferTerminalAuthority,
    },
    Pending(TransferCleanupObligation),
}

impl fmt::Debug for TransferCleanupResolution {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            Self::Discarded { .. } => "Discarded",
            Self::Pending(_) => "Pending",
        };
        formatter
            .debug_struct("TransferCleanupResolution")
            .field("variant", &variant)
            .finish()
    }
}

impl TransferCleanupObligation {
    pub fn report(&self) -> &TransferFailureReport {
        &self.report
    }

    pub(crate) fn shares_retained_authority(&self, authority: &ManagedTransferAuthority) -> bool {
        self.authority.shares_retained_authority(authority)
    }

    pub fn reconcile(mut self) -> TransferCleanupResolution {
        let state = self
            .state
            .take()
            .expect("transfer cleanup obligation retains its state");
        match state {
            TransferCleanupState::Creation(obligation) => match obligation.reconcile() {
                TransientStageCreateOutcome::Created(stage) => {
                    self.reconcile_discard(stage.discard())
                }
                TransientStageCreateOutcome::NoEffect { destination, .. } => {
                    self.reconcile_destination_cancel(destination.cancel())
                }
                TransientStageCreateOutcome::Pending(obligation) => {
                    self.state = Some(TransferCleanupState::Creation(obligation));
                    TransferCleanupResolution::Pending(self)
                }
            },
            TransferCleanupState::Discard(obligation) => {
                self.reconcile_discard(obligation.reconcile())
            }
            TransferCleanupState::DestinationCancel(obligation) => {
                self.reconcile_destination_cancel(obligation.reconcile())
            }
        }
    }

    fn reconcile_discard(mut self, outcome: TransientDiscardOutcome) -> TransferCleanupResolution {
        match outcome {
            TransientDiscardOutcome::Discarded(destination) => {
                self.reconcile_destination_cancel(destination.cancel())
            }
            TransientDiscardOutcome::Pending(obligation) => {
                self.state = Some(TransferCleanupState::Discard(obligation));
                TransferCleanupResolution::Pending(self)
            }
        }
    }

    fn reconcile_destination_cancel(
        mut self,
        outcome: TransientDestinationCancelOutcome,
    ) -> TransferCleanupResolution {
        match outcome {
            TransientDestinationCancelOutcome::Cancelled => TransferCleanupResolution::Discarded {
                report: self.report,
                authority: ManagedTransferTerminalAuthority::new(self.authority),
            },
            TransientDestinationCancelOutcome::Pending(obligation) => {
                self.state = Some(TransferCleanupState::DestinationCancel(obligation));
                TransferCleanupResolution::Pending(self)
            }
        }
    }
}

#[must_use = "verified create-only data must be published or explicitly discarded"]
pub struct VerifiedCreateOnly {
    sealed: TransientStageSealed,
    report: TransferReport,
    authority: ManagedTransferAuthority,
}

impl fmt::Debug for VerifiedCreateOnly {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VerifiedCreateOnly")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl VerifiedCreateOnly {
    pub fn report(&self) -> &TransferReport {
        &self.report
    }

    pub(crate) fn shares_retained_authority(&self, authority: &ManagedTransferAuthority) -> bool {
        self.authority.shares_retained_authority(authority)
    }

    pub(crate) fn into_content_stage(
        self,
    ) -> (
        TransientStageSealed,
        TransferReport,
        ManagedTransferAuthority,
    ) {
        (self.sealed, self.report, self.authority)
    }

    pub(crate) fn from_content_stage(
        sealed: TransientStageSealed,
        report: TransferReport,
        authority: ManagedTransferAuthority,
    ) -> Self {
        Self {
            sealed,
            report,
            authority,
        }
    }

    /// Publishes one independently terminal singleton destination.
    ///
    /// Grouped content, performance, and runtime publication must use the
    /// later batch authority; this outcome cannot prove group atomicity.
    pub fn publish_create_new(self) -> TransferPublicationOutcome {
        self.publish_create_new_with_sync(SyncMode::Full)
    }

    pub fn publish_create_new_with_sync(self, sync: SyncMode<'_>) -> TransferPublicationOutcome {
        let Self {
            sealed,
            report,
            authority,
        } = self;
        let batch = match TransientPublicationBatch::new(vec![sealed]) {
            Ok(batch) => batch,
            Err(failure) => {
                let error_kind = failure.error().kind();
                return TransferPublicationOutcome::NoEffect {
                    error_kind,
                    verified: Self {
                        sealed: take_singleton(failure.into_stages()),
                        report,
                        authority,
                    },
                };
            }
        };
        map_singleton_publication(batch.publish_create_new_with_sync(sync), report, authority)
    }

    pub fn discard(self) -> VerifiedTransferDiscardOutcome {
        let Self {
            sealed,
            report,
            authority,
        } = self;
        verified_discard(report, authority, sealed.discard())
    }
}

#[must_use = "verified source data must be consumed and explicitly discarded"]
pub struct VerifiedSource {
    sealed: TransientStageSealed,
    report: TransferReport,
    authority: ManagedTransferAuthority,
}

impl fmt::Debug for VerifiedSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VerifiedSource")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl VerifiedSource {
    pub fn report(&self) -> &TransferReport {
        &self.report
    }

    pub(crate) fn shares_retained_authority(&self, authority: &ManagedTransferAuthority) -> bool {
        self.authority.shares_retained_authority(authority)
    }

    pub fn discard(self) -> VerifiedTransferDiscardOutcome {
        let Self {
            sealed,
            report,
            authority,
        } = self;
        verified_discard(report, authority, sealed.discard())
    }
}

impl Read for VerifiedSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.sealed.read(buffer)
    }
}

impl Seek for VerifiedSource {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.sealed.seek(position)
    }
}

#[must_use = "publication outcomes retain verified data or exact native authority"]
pub enum TransferPublicationOutcome {
    Published {
        file: FileCapability,
        report: TransferReport,
        authority: ManagedTransferAuthority,
    },
    NoEffect {
        error_kind: io::ErrorKind,
        verified: VerifiedCreateOnly,
    },
    Pending(TransferPublicationObligation),
}

impl fmt::Debug for TransferPublicationOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            Self::Published { .. } => "Published",
            Self::NoEffect { .. } => "NoEffect",
            Self::Pending(_) => "Pending",
        };
        formatter
            .debug_struct("TransferPublicationOutcome")
            .field("variant", &variant)
            .finish()
    }
}

#[must_use = "pending transfer publication authority must be reconciled"]
pub struct TransferPublicationObligation {
    report: TransferReport,
    authority: ManagedTransferAuthority,
    obligation: Option<TransientPublicationBatchObligation>,
}

impl fmt::Debug for TransferPublicationObligation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferPublicationObligation")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl TransferPublicationObligation {
    pub fn report(&self) -> &TransferReport {
        &self.report
    }

    pub fn reconcile(mut self) -> TransferPublicationOutcome {
        let obligation = self
            .obligation
            .take()
            .expect("transfer publication obligation retains native authority");
        map_singleton_publication(obligation.reconcile(), self.report, self.authority)
    }
}

fn map_singleton_publication(
    outcome: TransientPublicationBatchOutcome,
    report: TransferReport,
    authority: ManagedTransferAuthority,
) -> TransferPublicationOutcome {
    match outcome {
        TransientPublicationBatchOutcome::Published(files) => {
            TransferPublicationOutcome::Published {
                file: take_singleton(files),
                report,
                authority,
            }
        }
        TransientPublicationBatchOutcome::NoEffect { error, batch } => {
            TransferPublicationOutcome::NoEffect {
                error_kind: error.kind(),
                verified: VerifiedCreateOnly {
                    sealed: take_singleton(batch.into_stages()),
                    report,
                    authority,
                },
            }
        }
        TransientPublicationBatchOutcome::Partial { error, members } => {
            match take_singleton(members) {
                TransientPublicationMember::Published(file) => {
                    TransferPublicationOutcome::Published {
                        file,
                        report,
                        authority,
                    }
                }
                TransientPublicationMember::Unpublished(sealed) => {
                    TransferPublicationOutcome::NoEffect {
                        error_kind: error.kind(),
                        verified: VerifiedCreateOnly {
                            sealed,
                            report,
                            authority,
                        },
                    }
                }
            }
        }
        TransientPublicationBatchOutcome::Pending(obligation) => {
            TransferPublicationOutcome::Pending(TransferPublicationObligation {
                report,
                authority,
                obligation: Some(obligation),
            })
        }
    }
}

fn take_singleton<T>(mut values: Vec<T>) -> T {
    assert!(
        values.len() == 1,
        "singleton publication returned an invalid member count"
    );
    values
        .pop()
        .expect("singleton publication retains one member")
}

#[must_use = "verified discard outcomes retain pending native authority"]
pub enum VerifiedTransferDiscardOutcome {
    Discarded {
        report: TransferReport,
        authority: ManagedTransferTerminalAuthority,
    },
    Pending(VerifiedTransferDiscardObligation),
}

impl fmt::Debug for VerifiedTransferDiscardOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            Self::Discarded { .. } => "Discarded",
            Self::Pending(_) => "Pending",
        };
        formatter
            .debug_struct("VerifiedTransferDiscardOutcome")
            .field("variant", &variant)
            .finish()
    }
}

#[must_use = "pending verified discard authority must be reconciled"]
pub struct VerifiedTransferDiscardObligation {
    report: TransferReport,
    authority: ManagedTransferAuthority,
    state: Option<VerifiedTransferDiscardState>,
}

enum VerifiedTransferDiscardState {
    Discard(TransientDiscardObligation),
    DestinationCancel(TransientDestinationCancelObligation),
}

impl fmt::Debug for VerifiedTransferDiscardObligation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VerifiedTransferDiscardObligation")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl VerifiedTransferDiscardObligation {
    pub fn report(&self) -> &TransferReport {
        &self.report
    }

    pub(crate) fn shares_retained_authority(&self, authority: &ManagedTransferAuthority) -> bool {
        self.authority.shares_retained_authority(authority)
    }

    pub fn reconcile(mut self) -> VerifiedTransferDiscardOutcome {
        let state = self
            .state
            .take()
            .expect("verified discard obligation retains native authority");
        match state {
            VerifiedTransferDiscardState::Discard(obligation) => {
                self.reconcile_discard(obligation.reconcile())
            }
            VerifiedTransferDiscardState::DestinationCancel(obligation) => {
                self.reconcile_destination_cancel(obligation.reconcile())
            }
        }
    }

    fn reconcile_discard(
        mut self,
        outcome: TransientDiscardOutcome,
    ) -> VerifiedTransferDiscardOutcome {
        match outcome {
            TransientDiscardOutcome::Discarded(destination) => {
                self.reconcile_destination_cancel(destination.cancel())
            }
            TransientDiscardOutcome::Pending(obligation) => {
                self.state = Some(VerifiedTransferDiscardState::Discard(obligation));
                VerifiedTransferDiscardOutcome::Pending(self)
            }
        }
    }

    fn reconcile_destination_cancel(
        mut self,
        outcome: TransientDestinationCancelOutcome,
    ) -> VerifiedTransferDiscardOutcome {
        match outcome {
            TransientDestinationCancelOutcome::Cancelled => {
                VerifiedTransferDiscardOutcome::Discarded {
                    report: self.report,
                    authority: ManagedTransferTerminalAuthority::new(self.authority),
                }
            }
            TransientDestinationCancelOutcome::Pending(obligation) => {
                self.state = Some(VerifiedTransferDiscardState::DestinationCancel(obligation));
                VerifiedTransferDiscardOutcome::Pending(self)
            }
        }
    }
}

fn verified_discard(
    report: TransferReport,
    authority: ManagedTransferAuthority,
    outcome: TransientDiscardOutcome,
) -> VerifiedTransferDiscardOutcome {
    match outcome {
        TransientDiscardOutcome::Discarded(destination) => {
            verified_destination_cancel(report, authority, destination.cancel())
        }
        TransientDiscardOutcome::Pending(obligation) => {
            VerifiedTransferDiscardOutcome::Pending(VerifiedTransferDiscardObligation {
                report,
                authority,
                state: Some(VerifiedTransferDiscardState::Discard(obligation)),
            })
        }
    }
}

fn verified_destination_cancel(
    report: TransferReport,
    authority: ManagedTransferAuthority,
    outcome: TransientDestinationCancelOutcome,
) -> VerifiedTransferDiscardOutcome {
    match outcome {
        TransientDestinationCancelOutcome::Cancelled => VerifiedTransferDiscardOutcome::Discarded {
            report,
            authority: ManagedTransferTerminalAuthority::new(authority),
        },
        TransientDestinationCancelOutcome::Pending(obligation) => {
            VerifiedTransferDiscardOutcome::Pending(VerifiedTransferDiscardObligation {
                report,
                authority,
                state: Some(VerifiedTransferDiscardState::DestinationCancel(obligation)),
            })
        }
    }
}

#[must_use = "transfer tasks must be joined before their owner publishes a terminal state"]
pub struct TransferTask<T> {
    cancellation: Canceller,
    authority: ManagedTransferAuthority,
    join: Option<tokio::task::JoinHandle<TransferOutcome<T>>>,
}

impl<T> fmt::Debug for TransferTask<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TransferTask")
            .finish_non_exhaustive()
    }
}

impl<T: Send + 'static> TransferTask<T> {
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    pub async fn join(mut self) -> TransferOutcome<T> {
        let result = self
            .join
            .as_mut()
            .expect("transfer task retains its supervisor join authority")
            .await;
        let _completed = self
            .join
            .take()
            .expect("completed transfer task retains its join authority");
        match result {
            Ok(outcome) => outcome,
            Err(_) => TransferOutcome::Unsettled(TransferUnsettledObligation::new(
                TransferFailureReport::single(TransferFailureKind::WorkerStopped),
                self.authority.retained(),
            )),
        }
    }
}

impl<T> Drop for TransferTask<T> {
    fn drop(&mut self) {
        if self.join.is_some() {
            self.cancellation.cancel();
        }
    }
}

pub fn start_create_only_transfer(
    client: TransferClient,
    url: reqwest::Url,
    target: CreateOnlyTransferTarget,
    contract: TransferContract,
    retry: RetryPolicy,
    cancellation: TransferCancellation,
) -> TransferTask<VerifiedCreateOnly> {
    let CreateOnlyTransferTarget {
        destination,
        authority,
    } = target;
    let task_cancellation = cancellation.canceller();
    let task_authority = authority.retained();
    let join = tokio::spawn(async move {
        map_transfer_outcome(
            run_transfer(
                client,
                url,
                destination,
                authority,
                contract,
                retry,
                cancellation,
            )
            .await,
            |completed| VerifiedCreateOnly {
                sealed: completed.sealed,
                report: completed.report,
                authority: completed.authority,
            },
        )
    });
    TransferTask {
        cancellation: task_cancellation,
        authority: task_authority,
        join: Some(join),
    }
}

pub(crate) trait LocalTransferReader: Read {
    fn finish(self: Box<Self>) -> io::Result<()>;
    fn cancel(self: Box<Self>);
}

pub(crate) fn copy_create_only_transfer(
    target: CreateOnlyTransferTarget,
    reader: Box<dyn LocalTransferReader + '_>,
    contract: TransferContract,
    cancellation: TransferCancellation,
) -> TransferOutcome<VerifiedCreateOnly> {
    let CreateOnlyTransferTarget {
        destination,
        authority,
    } = target;
    let mut reader = Some(reader);
    if cancellation.is_cancelled() {
        reader.take().expect("local reader is retained").cancel();
        return terminal_failure(
            TransferFailureReport::single(TransferFailureKind::Cancelled),
            destination,
            authority,
        );
    }
    let mut stage = match destination.create_stage() {
        TransientStageCreateOutcome::Created(stage) => stage,
        TransientStageCreateOutcome::NoEffect { error, destination } => {
            reader.take().expect("local reader is retained").cancel();
            return terminal_failure(
                TransferFailureReport::single(TransferFailureKind::StageCreate(error.kind())),
                destination,
                authority,
            );
        }
        TransientStageCreateOutcome::Pending(obligation) => {
            let kind = obligation.error().kind();
            reader.take().expect("local reader is retained").cancel();
            return TransferOutcome::CleanupPending(TransferCleanupObligation {
                report: TransferFailureReport::single(TransferFailureKind::StageCreate(kind)),
                authority,
                state: Some(TransferCleanupState::Creation(obligation)),
            });
        }
    };

    let mut written = 0_u64;
    let mut hashers = WriterHashers::new(&contract.digests);
    let mut chunk = [0_u8; FRAME_BYTES];
    let mut writes = super::WriteBudget::default();
    loop {
        if cancellation.is_cancelled() {
            reader.take().expect("local reader is retained").cancel();
            return local_copy_failure(stage, TransferFailureKind::Cancelled, authority);
        }
        let read = match reader
            .as_mut()
            .expect("local reader is retained")
            .read(&mut chunk)
        {
            Ok(read) => read,
            Err(error) => {
                reader.take().expect("local reader is retained").cancel();
                return local_copy_failure(
                    stage,
                    TransferFailureKind::SourceRead(error.kind()),
                    authority,
                );
            }
        };
        if read == 0 {
            break;
        }
        written = match admit_bytes(contract.bytes, written, read) {
            Ok(written) => written,
            Err(failure) => {
                reader.take().expect("local reader is retained").cancel();
                return local_copy_failure(stage, failure, authority);
            }
        };
        if let Err(error) = writes.write_chunk(&mut stage, contract.bytes.limit(), &chunk[..read]) {
            reader.take().expect("local reader is retained").cancel();
            return local_copy_failure(
                stage,
                TransferFailureKind::StageWrite(error.kind()),
                authority,
            );
        }
        hashers.update(&chunk[..read]);
    }

    if !contract.bytes.admits_final(written) {
        reader.take().expect("local reader is retained").cancel();
        return local_copy_failure(
            stage,
            final_size_failure(contract.bytes, written),
            authority,
        );
    }
    let digests = match hashers.verify(&contract.digests) {
        Ok(digests) => digests,
        Err(failure) => {
            reader.take().expect("local reader is retained").cancel();
            return local_copy_failure(stage, failure, authority);
        }
    };
    if reader
        .take()
        .expect("local reader is retained")
        .finish()
        .is_err()
    {
        return local_copy_failure(
            stage,
            TransferFailureKind::SourceRead(io::ErrorKind::Other),
            authority,
        );
    }
    if cancellation.is_cancelled() {
        return local_copy_failure(stage, TransferFailureKind::Cancelled, authority);
    }
    let sealed = match stage.seal() {
        Ok(sealed) => sealed,
        Err(failure) => {
            let kind = failure.error().kind();
            return local_copy_failure(
                failure.into_stage(),
                TransferFailureKind::StageSeal(kind),
                authority,
            );
        }
    };
    TransferOutcome::Complete(VerifiedCreateOnly {
        sealed,
        report: TransferReport {
            attempts: 1,
            bytes: written,
            declared_length: None,
            digests,
        },
        authority,
    })
}

pub(crate) fn fail_create_only_transfer(
    target: CreateOnlyTransferTarget,
    failure: TransferFailureKind,
) -> TransferOutcome<VerifiedCreateOnly> {
    let CreateOnlyTransferTarget {
        destination,
        authority,
    } = target;
    terminal_failure(
        TransferFailureReport::single(failure),
        destination,
        authority,
    )
}

fn local_copy_failure(
    stage: TransientStage,
    failure: TransferFailureKind,
    authority: ManagedTransferAuthority,
) -> TransferOutcome<VerifiedCreateOnly> {
    let report = TransferFailureReport::single(failure);
    match stage.discard() {
        TransientDiscardOutcome::Discarded(destination) => {
            terminal_failure(report, destination, authority)
        }
        TransientDiscardOutcome::Pending(obligation) => {
            TransferOutcome::CleanupPending(TransferCleanupObligation {
                report,
                authority,
                state: Some(TransferCleanupState::Discard(obligation)),
            })
        }
    }
}

pub fn start_source_transfer(
    client: TransferClient,
    url: reqwest::Url,
    target: SourceOnlyTransferTarget,
    contract: TransferContract,
    retry: RetryPolicy,
    cancellation: TransferCancellation,
) -> TransferTask<VerifiedSource> {
    let SourceOnlyTransferTarget {
        destination,
        authority,
    } = target;
    let task_cancellation = cancellation.canceller();
    let task_authority = authority.retained();
    let join = tokio::spawn(async move {
        map_transfer_outcome(
            run_transfer(
                client,
                url,
                destination,
                authority,
                contract,
                retry,
                cancellation,
            )
            .await,
            |completed| VerifiedSource {
                sealed: completed.sealed,
                report: completed.report,
                authority: completed.authority,
            },
        )
    });
    TransferTask {
        cancellation: task_cancellation,
        authority: task_authority,
        join: Some(join),
    }
}

fn map_transfer_outcome<T, U>(
    outcome: TransferOutcome<T>,
    complete: impl FnOnce(T) -> U,
) -> TransferOutcome<U> {
    match outcome {
        TransferOutcome::Complete(value) => TransferOutcome::Complete(complete(value)),
        TransferOutcome::Failed { report, authority } => {
            TransferOutcome::Failed { report, authority }
        }
        TransferOutcome::CleanupPending(obligation) => TransferOutcome::CleanupPending(obligation),
        TransferOutcome::Unsettled(obligation) => TransferOutcome::Unsettled(obligation),
    }
}

struct CompletedTransfer {
    sealed: TransientStageSealed,
    report: TransferReport,
    authority: ManagedTransferAuthority,
}

async fn run_transfer(
    client: TransferClient,
    url: reqwest::Url,
    destination: TransientDestination,
    authority: ManagedTransferAuthority,
    contract: TransferContract,
    retry: RetryPolicy,
    mut cancellation: TransferCancellation,
) -> TransferOutcome<CompletedTransfer> {
    let mut failures = FailureTrace::new();
    let mut destination = destination;
    if !client.admits_url(&url) {
        failures.record_terminal(TransferFailureKind::RequestPolicy);
        return terminal_failure(failures.report(), destination, authority);
    }
    for attempt in 0..MAX_ATTEMPTS {
        if cancellation.is_cancelled() {
            failures.record_terminal(TransferFailureKind::Cancelled);
            return terminal_failure(failures.report(), destination, authority);
        }
        match run_attempt(&client, &url, destination, &contract, cancellation.clone()).await {
            AttemptOutcome::Verified {
                sealed,
                verification,
            } => {
                return TransferOutcome::Complete(CompletedTransfer {
                    sealed,
                    report: TransferReport {
                        attempts: u8::try_from(attempt + 1).unwrap_or(MAX_ATTEMPTS as u8),
                        bytes: verification.bytes,
                        declared_length: verification.declared_length,
                        digests: verification.digests,
                    },
                    authority,
                });
            }
            AttemptOutcome::Discarded {
                failure,
                destination: returned_destination,
            } => {
                failures.record(attempt, failure);
                let Some(delay) = retry.delay_after(attempt) else {
                    return terminal_failure(failures.report(), returned_destination, authority);
                };
                if !failure.is_retryable() {
                    return terminal_failure(failures.report(), returned_destination, authority);
                }
                if cancellation.wait(tokio::time::sleep(delay)).await.is_none() {
                    failures.record_terminal(TransferFailureKind::Cancelled);
                    return terminal_failure(failures.report(), returned_destination, authority);
                }
                destination = returned_destination;
            }
            AttemptOutcome::CleanupPending { failure, state } => {
                failures.record(attempt, failure);
                return TransferOutcome::CleanupPending(TransferCleanupObligation {
                    report: failures.report(),
                    authority,
                    state: Some(state),
                });
            }
            AttemptOutcome::Unsettled(failure) => {
                failures.record(attempt, failure);
                return TransferOutcome::Unsettled(TransferUnsettledObligation::new(
                    failures.report(),
                    authority,
                ));
            }
        }
    }
    unreachable!("retry policy limits transfer execution to eight attempts")
}

fn terminal_failure<T>(
    report: TransferFailureReport,
    destination: TransientDestination,
    authority: ManagedTransferAuthority,
) -> TransferOutcome<T> {
    match destination.cancel() {
        TransientDestinationCancelOutcome::Cancelled => TransferOutcome::Failed {
            report,
            authority: ManagedTransferTerminalAuthority::new(authority),
        },
        TransientDestinationCancelOutcome::Pending(obligation) => {
            TransferOutcome::CleanupPending(TransferCleanupObligation {
                report,
                authority,
                state: Some(TransferCleanupState::DestinationCancel(obligation)),
            })
        }
    }
}

enum AttemptOutcome {
    Verified {
        sealed: TransientStageSealed,
        verification: WriterVerification,
    },
    Discarded {
        failure: TransferFailureKind,
        destination: TransientDestination,
    },
    CleanupPending {
        failure: TransferFailureKind,
        state: TransferCleanupState,
    },
    Unsettled(TransferFailureKind),
}

enum ProducerExit {
    Finished,
    Failed(TransferFailureKind),
}

enum WriterMessage {
    Frame(Box<[u8]>),
    Finish {
        producer_bytes: u64,
        declared_length: Option<u64>,
    },
}

enum WriterExit {
    Verified {
        sealed: TransientStageSealed,
        verification: WriterVerification,
    },
    Discarded {
        failure: TransferFailureKind,
        destination: TransientDestination,
    },
    CleanupPending {
        failure: TransferFailureKind,
        state: TransferCleanupState,
    },
}

struct WriterVerification {
    bytes: u64,
    declared_length: Option<u64>,
    digests: VerifiedTransferDigests,
}

struct AttemptCancellationGuard {
    cancelled: Arc<AtomicBool>,
    armed: bool,
}

impl AttemptCancellationGuard {
    fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            armed: true,
        }
    }

    fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for AttemptCancellationGuard {
    fn drop(&mut self) {
        if self.armed {
            self.cancel();
        }
    }
}

struct WriterCancellation {
    transfer: ThreadCancellation,
    attempt: Arc<AtomicBool>,
}

impl WriterCancellation {
    fn is_cancelled(&self) -> bool {
        self.transfer.is_cancelled() || self.attempt.load(Ordering::Acquire)
    }
}

async fn run_attempt(
    client: &TransferClient,
    url: &reqwest::Url,
    destination: TransientDestination,
    contract: &TransferContract,
    mut cancellation: TransferCancellation,
) -> AttemptOutcome {
    let work = process_physical_work();
    let _scratch = match cancellation
        .wait(work.reserve_scratch(STREAM_SCRATCH_BYTES))
        .await
    {
        Some(Ok(scratch)) => scratch,
        failure => {
            return AttemptOutcome::Discarded {
                failure: if failure.is_none() {
                    TransferFailureKind::Cancelled
                } else {
                    TransferFailureKind::WorkerStopped
                },
                destination,
            };
        }
    };
    // Keep the first frame in the async receiver until disk capacity is available.
    let (messages, mut receiver) = tokio::sync::mpsc::channel(FRAME_CAPACITY - 1);
    let (abort_admission, mut admission_aborted) = tokio::sync::oneshot::channel::<()>();
    let mut attempt_cancellation = AttemptCancellationGuard::new();
    let writer_cancellation = WriterCancellation {
        transfer: cancellation.thread(),
        attempt: attempt_cancellation.flag(),
    };
    let writer_contract = contract.clone();
    let writer = tokio::spawn(async move {
        let Some(first) = receiver.recv().await else {
            return Ok(WriterExit::Discarded {
                failure: TransferFailureKind::WorkerStopped,
                destination,
            });
        };
        let admission = tokio::select! {
            biased;
            _ = &mut admission_aborted => None,
            admission = work.admit(PhysicalWorkRequest::foreground(PhysicalIoClass::Write, 0)) => {
                admission.ok()
            }
        };
        let Some(admission) = admission else {
            return Ok(WriterExit::Discarded {
                failure: TransferFailureKind::WorkerStopped,
                destination,
            });
        };
        admission
            .run(move |_| {
                let frames =
                    std::iter::once(first).chain(std::iter::from_fn(|| receiver.blocking_recv()));
                run_writer(destination, writer_contract, frames, writer_cancellation)
            })
            .await
    });

    let producer = AssertUnwindSafe(run_producer(
        client,
        url,
        contract,
        messages.clone(),
        cancellation.clone(),
    ))
    .catch_unwind()
    .await;
    let producer_panicked = producer.is_err();
    let producer = producer.unwrap_or(ProducerExit::Failed(TransferFailureKind::WorkerStopped));
    if matches!(producer, ProducerExit::Failed(_)) {
        attempt_cancellation.cancel();
        let _ = abort_admission.send(());
    }
    drop(messages);
    let writer_exit = writer.await;
    let producer = if cancellation.is_cancelled() {
        ProducerExit::Failed(TransferFailureKind::Cancelled)
    } else {
        producer
    };
    attempt_cancellation.disarm();

    let Ok(Ok(writer_exit)) = writer_exit else {
        return AttemptOutcome::Unsettled(TransferFailureKind::WorkerStopped);
    };
    if producer_panicked {
        return merge_panicked_producer(writer_exit);
    }
    merge_attempt_outcome(producer, writer_exit)
}

impl TransferClient {
    /// Stream checked frames to either the stage writer or a bounded in-memory source.
    async fn stream_frames<F, Fut>(
        &self,
        url: &reqwest::Url,
        contract: &TransferContract,
        send: F,
    ) -> Result<(u64, Option<u64>), TransferFailureKind>
    where
        F: FnMut(Vec<u8>) -> Fut,
        Fut: std::future::Future<Output = Result<(), TransferFailureKind>>,
    {
        if !self.admits_url(url) {
            return Err(TransferFailureKind::RequestPolicy);
        }
        super::client::download(
            self.read_frames(url, contract, send),
            |(_, transferred)| *transferred,
            |error| error.is_retryable(),
        )
        .await
        .map(|(result, _)| result)
    }

    async fn read_frames<F, Fut>(
        &self,
        url: &reqwest::Url,
        contract: &TransferContract,
        mut send: F,
    ) -> Result<((u64, Option<u64>), u64), TransferFailureKind>
    where
        F: FnMut(Vec<u8>) -> Fut,
        Fut: std::future::Future<Output = Result<(), TransferFailureKind>>,
    {
        use super::checkpoints::BLOCK;
        let progress = match contract.bytes {
            TransferByteContract::Exact(size) => self.checkpoints.for_source(
                crate::http::Expected {
                    size: Some(size.get()),
                    sha1: contract.digests.expected_sha1().copied(),
                },
                64 << 20,
            ),
            _ => None,
        };
        // A restart may replay only data checked against this exact manifest.
        // Leave the streaming path intact when spare memory is unavailable.
        let scratch = progress.and_then(|_| {
            process_physical_work()
                .try_reserve_scratch(BLOCK as u64)
                .ok()
                .flatten()
        });
        let progress = progress.filter(|_| scratch.is_some());
        if let Some(cache) = progress
            && let Some((bytes, transferred, _reservation)) = cache.restore(&self.inner, url).await
        {
            for frame in bytes.chunks(FRAME_BYTES) {
                send(frame.to_vec()).await?;
            }
            return Ok(((bytes.len() as u64, Some(bytes.len() as u64)), transferred));
        }
        let mut response = self
            .request(url)
            .ok_or(TransferFailureKind::RequestPolicy)?
            .send()
            .await
            .map_err(|error| classify_request_error(&error))?;
        if let Some(failure) = provider_status_failure(response.status()) {
            return Err(failure);
        }
        if !response_has_identity_encoding(&response) {
            return Err(TransferFailureKind::ContentEncodingRejected);
        }
        let declared_length = response.content_length();
        if let Some(declared) = declared_length
            && !contract.bytes.admits_final(declared)
        {
            return Err(TransferFailureKind::ContentLengthContractMismatch {
                declared,
                contract: contract.bytes,
            });
        }
        let mut produced = 0_u64;
        let capacity = declared_length
            .unwrap_or(FRAME_BYTES as u64)
            .min(FRAME_BYTES as u64);
        let mut pending = Vec::with_capacity(capacity as usize);
        let mut saved = 0;
        let mut block = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| classify_request_error(&error))?
        {
            produced = admit_bytes(contract.bytes, produced, chunk.len())?;
            if let Some(cache) = progress {
                let mut input = &chunk[..];
                while !input.is_empty() {
                    let count = input.len().min(BLOCK - block.len());
                    block.extend_from_slice(&input[..count]);
                    input = &input[count..];
                    if block.len() == BLOCK {
                        cache.save(saved, &block);
                        saved += BLOCK as u64;
                        block.clear();
                    }
                }
            }
            let mut remaining = &chunk[..];
            while !remaining.is_empty() {
                let taken = remaining.len().min(FRAME_BYTES - pending.len());
                pending.extend_from_slice(&remaining[..taken]);
                remaining = &remaining[taken..];
                if pending.len() == FRAME_BYTES {
                    let frame = std::mem::replace(&mut pending, Vec::with_capacity(FRAME_BYTES));
                    send(frame).await?;
                }
            }
        }
        if !pending.is_empty() {
            send(pending).await?;
        }

        if let Some(declared) = declared_length
            && declared != produced
        {
            return Err(TransferFailureKind::ContentLengthMismatch {
                declared,
                observed: produced,
            });
        }
        if !contract.bytes.admits_final(produced) {
            return Err(final_size_failure(contract.bytes, produced));
        }
        if let Some(cache) = progress
            && !block.is_empty()
        {
            cache.save(saved, &block);
        }
        Ok(((produced, declared_length), produced))
    }

    /// The caller reserves space for the frame and subsequent processing together.
    pub(crate) async fn fetch_frame(
        &self,
        url: &reqwest::Url,
        contract: &TransferContract,
    ) -> Result<Vec<u8>, TransferFailureKind> {
        if contract.bytes.limit() > FRAME_BYTES as u64 {
            return Err(TransferFailureKind::RequestPolicy);
        }
        let mut bytes = Vec::new();
        let (size, _) = self
            .stream_frames(url, contract, |frame| {
                bytes = frame;
                std::future::ready(Ok(()))
            })
            .await?;
        if size != bytes.len() as u64 {
            return Err(TransferFailureKind::ProducerWorkerMismatch {
                producer: size,
                writer: bytes.len() as u64,
            });
        }
        let mut hashers = WriterHashers::new(&contract.digests);
        hashers.update(&bytes);
        hashers.verify(&contract.digests)?;
        Ok(bytes)
    }

    pub(crate) const FRAME_LIMIT: u64 = FRAME_BYTES as u64;
}

async fn run_producer(
    client: &TransferClient,
    url: &reqwest::Url,
    contract: &TransferContract,
    messages: tokio::sync::mpsc::Sender<WriterMessage>,
    mut cancellation: TransferCancellation,
) -> ProducerExit {
    let stream = client.stream_frames(url, contract, |frame| async {
        messages
            .send(WriterMessage::Frame(frame.into_boxed_slice()))
            .await
            .map_err(|_| TransferFailureKind::ChannelClosed)
    });
    let (produced, declared_length) =
        match wait_for_writer(&mut cancellation, &messages, stream).await {
            Some(Ok(finish)) => finish,
            Some(Err(failure)) => return ProducerExit::Failed(failure),
            None => return ProducerExit::Failed(wait_interruption(&cancellation, &messages)),
        };
    match wait_for_writer(
        &mut cancellation,
        &messages,
        messages.send(WriterMessage::Finish {
            producer_bytes: produced,
            declared_length,
        }),
    )
    .await
    {
        Some(Ok(())) => ProducerExit::Finished,
        Some(Err(_)) => ProducerExit::Failed(TransferFailureKind::ChannelClosed),
        None => ProducerExit::Failed(wait_interruption(&cancellation, &messages)),
    }
}

async fn wait_for_writer<T>(
    cancellation: &mut TransferCancellation,
    messages: &tokio::sync::mpsc::Sender<WriterMessage>,
    future: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = cancellation.cancelled() => None,
        result = future => Some(result),
        () = messages.closed() => None,
    }
}

fn wait_interruption(
    cancellation: &TransferCancellation,
    messages: &tokio::sync::mpsc::Sender<WriterMessage>,
) -> TransferFailureKind {
    if cancellation.is_cancelled() {
        TransferFailureKind::Cancelled
    } else if messages.is_closed() {
        TransferFailureKind::ChannelClosed
    } else {
        TransferFailureKind::WorkerStopped
    }
}

fn classify_request_error(error: &reqwest::Error) -> TransferFailureKind {
    if error.is_builder() || error.is_redirect() {
        TransferFailureKind::RequestPolicy
    } else {
        TransferFailureKind::Network
    }
}

fn provider_status_failure(status: reqwest::StatusCode) -> Option<TransferFailureKind> {
    (status != reqwest::StatusCode::OK)
        .then(|| TransferFailureKind::ProviderStatus(status.as_u16()))
}

fn identity_request_headers() -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        ACCEPT_ENCODING,
        reqwest::header::HeaderValue::from_static("identity"),
    );
    headers
}

fn response_has_identity_encoding(response: &reqwest::Response) -> bool {
    headers_have_identity_encoding(response.headers())
}

fn headers_have_identity_encoding(headers: &reqwest::header::HeaderMap) -> bool {
    let mut values = headers.get_all(CONTENT_ENCODING).iter();
    let Some(first) = values.next() else {
        return true;
    };
    std::iter::once(first).chain(values).all(|value| {
        value.to_str().is_ok_and(|encoding| {
            let mut tokens = encoding.split(',').map(str::trim).peekable();
            tokens.peek().is_some() && tokens.all(|token| token.eq_ignore_ascii_case("identity"))
        })
    })
}

fn admit_bytes(
    contract: TransferByteContract,
    current: u64,
    additional: usize,
) -> Result<u64, TransferFailureKind> {
    let additional =
        u64::try_from(additional).map_err(|_| TransferFailureKind::ByteCountOverflow)?;
    let observed = current
        .checked_add(additional)
        .ok_or(TransferFailureKind::ByteCountOverflow)?;
    if contract.admits_partial(observed) {
        Ok(observed)
    } else {
        Err(TransferFailureKind::ByteLimitExceeded {
            limit: contract.limit(),
            observed,
        })
    }
}

fn final_size_failure(contract: TransferByteContract, observed: u64) -> TransferFailureKind {
    match contract {
        TransferByteContract::Exact(expected) => TransferFailureKind::SizeMismatch {
            expected: expected.get(),
            observed,
        },
        TransferByteContract::AtMost(limit) | TransferByteContract::Below(limit) => {
            TransferFailureKind::ByteLimitExceeded {
                limit: limit.get(),
                observed,
            }
        }
    }
}

fn run_writer(
    destination: TransientDestination,
    contract: TransferContract,
    mut receiver: impl Iterator<Item = WriterMessage>,
    cancellation: WriterCancellation,
) -> WriterExit {
    if cancellation.is_cancelled() {
        return WriterExit::Discarded {
            failure: TransferFailureKind::Cancelled,
            destination,
        };
    }
    let mut stage = match destination.create_stage() {
        TransientStageCreateOutcome::Created(stage) => stage,
        TransientStageCreateOutcome::NoEffect { error, destination } => {
            return WriterExit::Discarded {
                failure: TransferFailureKind::StageCreate(error.kind()),
                destination,
            };
        }
        TransientStageCreateOutcome::Pending(obligation) => {
            return WriterExit::CleanupPending {
                failure: TransferFailureKind::StageCreate(obligation.error().kind()),
                state: TransferCleanupState::Creation(obligation),
            };
        }
    };
    if cancellation.is_cancelled() {
        return discard_writer_stage(stage, TransferFailureKind::Cancelled);
    }

    let mut written = 0_u64;
    let mut hashers = WriterHashers::new(&contract.digests);
    let received = stage.batch_validated(|stage| {
        receive_frames(
            stage,
            &contract,
            &mut receiver,
            &cancellation,
            &mut written,
            &mut hashers,
        )
    });
    let (producer_bytes, declared_length) = match received {
        Ok(Ok(finish)) => finish,
        Ok(Err(failure)) => return discard_writer_stage(stage, failure),
        Err(_) if cancellation.is_cancelled() => {
            return discard_writer_stage(stage, TransferFailureKind::Cancelled);
        }
        Err(error) => {
            return discard_writer_stage(stage, TransferFailureKind::StageWrite(error.kind()));
        }
    };
    if producer_bytes != written {
        return discard_writer_stage(
            stage,
            TransferFailureKind::ProducerWorkerMismatch {
                producer: producer_bytes,
                writer: written,
            },
        );
    }
    if let Some(declared) = declared_length
        && declared != written
    {
        return discard_writer_stage(
            stage,
            TransferFailureKind::ContentLengthMismatch {
                declared,
                observed: written,
            },
        );
    }
    if !contract.bytes.admits_final(written) {
        return discard_writer_stage(stage, final_size_failure(contract.bytes, written));
    }
    let digests = match hashers.verify(&contract.digests) {
        Ok(digests) => digests,
        Err(failure) => return discard_writer_stage(stage, failure),
    };
    if cancellation.is_cancelled() {
        return discard_writer_stage(stage, TransferFailureKind::Cancelled);
    }
    let sealed = match stage.seal() {
        Ok(sealed) => sealed,
        Err(failure) => {
            let kind = failure.error().kind();
            return discard_writer_stage(
                failure.into_stage(),
                TransferFailureKind::StageSeal(kind),
            );
        }
    };
    WriterExit::Verified {
        sealed,
        verification: WriterVerification {
            bytes: written,
            declared_length,
            digests,
        },
    }
}

/// Receives frames into the stage until the producer finishes.
fn receive_frames(
    stage: &mut TransientStage,
    contract: &TransferContract,
    receiver: &mut impl Iterator<Item = WriterMessage>,
    cancellation: &WriterCancellation,
    written: &mut u64,
    hashers: &mut WriterHashers,
) -> Result<(u64, Option<u64>), TransferFailureKind> {
    let mut writes = super::WriteBudget::default();
    loop {
        if cancellation.is_cancelled() {
            return Err(TransferFailureKind::Cancelled);
        }
        let Some(message) = receiver.next() else {
            return Err(if cancellation.is_cancelled() {
                TransferFailureKind::Cancelled
            } else {
                TransferFailureKind::ChannelClosed
            });
        };
        if cancellation.is_cancelled() {
            return Err(TransferFailureKind::Cancelled);
        }
        match message {
            WriterMessage::Frame(frame) => {
                *written = admit_bytes(contract.bytes, *written, frame.len())?;
                let started = std::time::Instant::now();
                writes
                    .write_chunk(stage, contract.bytes.limit(), &frame)
                    .map_err(|error| TransferFailureKind::StageWrite(error.kind()))?;
                process_physical_work().observe_io(frame.len() as u64, started.elapsed());
                if cancellation.is_cancelled() {
                    return Err(TransferFailureKind::Cancelled);
                }
                hashers.update(&frame);
            }
            WriterMessage::Finish {
                producer_bytes,
                declared_length,
            } => return Ok((producer_bytes, declared_length)),
        }
    }
}

struct WriterHashers {
    sha1: Option<Sha1>,
    sha512: Option<Sha512>,
}

impl WriterHashers {
    fn new(expected: &ExpectedTransferDigests) -> Self {
        Self {
            sha1: expected.sha1.is_some().then(Sha1::new),
            sha512: expected.sha512.is_some().then(Sha512::new),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        if let Some(hasher) = self.sha1.as_mut() {
            hasher.update(bytes);
        }
        if let Some(hasher) = self.sha512.as_mut() {
            hasher.update(bytes);
        }
    }

    fn verify(
        self,
        expected: &ExpectedTransferDigests,
    ) -> Result<VerifiedTransferDigests, TransferFailureKind> {
        let digests = self.finish();
        if expected.sha1.is_some() && expected.sha1 != digests.sha1 {
            return Err(TransferFailureKind::DigestMismatch(
                TransferDigestAlgorithm::Sha1,
            ));
        }
        if expected.sha512.is_some() && expected.sha512 != digests.sha512 {
            return Err(TransferFailureKind::DigestMismatch(
                TransferDigestAlgorithm::Sha512,
            ));
        }
        Ok(digests)
    }

    fn finish(self) -> VerifiedTransferDigests {
        VerifiedTransferDigests {
            sha1: self.sha1.map(|hasher| hasher.finalize().into()),
            sha512: self.sha512.map(|hasher| hasher.finalize().into()),
        }
    }
}

fn discard_writer_stage(stage: TransientStage, failure: TransferFailureKind) -> WriterExit {
    match stage.discard() {
        TransientDiscardOutcome::Discarded(destination) => WriterExit::Discarded {
            failure,
            destination,
        },
        TransientDiscardOutcome::Pending(obligation) => WriterExit::CleanupPending {
            failure,
            state: TransferCleanupState::Discard(obligation),
        },
    }
}

fn merge_attempt_outcome(producer: ProducerExit, writer: WriterExit) -> AttemptOutcome {
    match writer {
        WriterExit::CleanupPending {
            failure: writer_failure,
            state,
        } => AttemptOutcome::CleanupPending {
            failure: select_attempt_failure(producer, writer_failure),
            state,
        },
        WriterExit::Discarded {
            failure: writer_failure,
            destination,
        } => AttemptOutcome::Discarded {
            failure: select_attempt_failure(producer, writer_failure),
            destination,
        },
        WriterExit::Verified {
            sealed,
            verification,
        } => match producer {
            ProducerExit::Finished => AttemptOutcome::Verified {
                sealed,
                verification,
            },
            ProducerExit::Failed(failure) => match sealed.discard() {
                TransientDiscardOutcome::Discarded(destination) => AttemptOutcome::Discarded {
                    failure,
                    destination,
                },
                TransientDiscardOutcome::Pending(obligation) => AttemptOutcome::CleanupPending {
                    failure,
                    state: TransferCleanupState::Discard(obligation),
                },
            },
        },
    }
}

fn select_attempt_failure(
    producer: ProducerExit,
    writer_failure: TransferFailureKind,
) -> TransferFailureKind {
    match producer {
        ProducerExit::Finished => writer_failure,
        ProducerExit::Failed(_) if writer_failure.is_writer_local() => writer_failure,
        ProducerExit::Failed(producer_failure) => producer_failure,
    }
}

fn merge_panicked_producer(writer: WriterExit) -> AttemptOutcome {
    match writer {
        WriterExit::CleanupPending { state, .. } => AttemptOutcome::CleanupPending {
            failure: TransferFailureKind::WorkerStopped,
            state,
        },
        WriterExit::Discarded { destination, .. } => {
            unsettled_after_destination_cancel(destination.cancel())
        }
        WriterExit::Verified { sealed, .. } => match sealed.discard() {
            TransientDiscardOutcome::Discarded(destination) => {
                unsettled_after_destination_cancel(destination.cancel())
            }
            TransientDiscardOutcome::Pending(obligation) => AttemptOutcome::CleanupPending {
                failure: TransferFailureKind::WorkerStopped,
                state: TransferCleanupState::Discard(obligation),
            },
        },
    }
}

fn unsettled_after_destination_cancel(
    outcome: TransientDestinationCancelOutcome,
) -> AttemptOutcome {
    match outcome {
        TransientDestinationCancelOutcome::Cancelled => {
            AttemptOutcome::Unsettled(TransferFailureKind::WorkerStopped)
        }
        TransientDestinationCancelOutcome::Pending(obligation) => AttemptOutcome::CleanupPending {
            failure: TransferFailureKind::WorkerStopped,
            state: TransferCleanupState::DestinationCancel(obligation),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use axial_fs::{LeafName, RootRevokeOutcome, RootSession, RootSessionAcquireOutcome};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    struct AuthorityDropProbe {
        drops: Arc<AtomicUsize>,
    }

    impl Drop for AuthorityDropProbe {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn authority_probe() -> (
        Arc<AuthorityDropProbe>,
        Arc<AtomicUsize>,
        ManagedTransferAuthority,
    ) {
        let drops = Arc::new(AtomicUsize::new(0));
        let owner = Arc::new(AuthorityDropProbe {
            drops: Arc::clone(&drops),
        });
        let authority = ManagedTransferAuthority::retain(Arc::clone(&owner));
        (owner, drops, authority)
    }

    fn test_authority() -> ManagedTransferAuthority {
        ManagedTransferAuthority::retain(Arc::new(()))
    }

    struct RetainedEffectSettlementProbe {
        settled: AtomicBool,
    }

    impl ManagedTransferEffectAuthority for RetainedEffectSettlementProbe {
        fn require_transfer_effects_settled(&self) -> io::Result<()> {
            if self.settled.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "retained test effect is not settled",
                ))
            }
        }
    }

    #[test]
    fn unsettled_transfer_reuses_its_retained_effect_authority_for_reconciliation() {
        let owner = Arc::new(RetainedEffectSettlementProbe {
            settled: AtomicBool::new(false),
        });
        let authority = ManagedTransferAuthority::retain_with_effect_settlement(Arc::clone(&owner));
        let obligation = TransferUnsettledObligation::for_test(
            TransferFailureReport::single(TransferFailureKind::WorkerStopped),
            authority,
        );

        let obligation = obligation
            .reconcile_retained_effects()
            .expect_err("unsettled retained effect keeps exact authority");
        owner.settled.store(true, Ordering::Release);
        let (report, terminal) = obligation
            .reconcile_retained_effects()
            .expect("settled retained effect releases terminal authority");

        assert_eq!(report.last(), TransferFailureKind::WorkerStopped);
        drop(terminal);
    }

    #[test]
    fn digest_metadata_is_canonicalized_to_typed_bytes() {
        let parsed =
            ExpectedTransferDigests::from_hex(Some(&"A5".repeat(20)), Some(&"0b".repeat(64)))
                .expect("valid typed digests");
        assert_eq!(parsed.expected_sha1(), Some(&[0xa5; 20]));
        assert_eq!(parsed.expected_sha512(), Some(&[0x0b; 64]));
        assert_eq!(
            ExpectedTransferDigests::from_hex(Some("a5"), None),
            Err(TransferDigestParseError::InvalidSha1)
        );
        assert_eq!(
            ExpectedTransferDigests::from_hex(None, Some(&"xy".repeat(64))),
            Err(TransferDigestParseError::InvalidSha512)
        );
    }

    #[test]
    fn authenticated_contracts_require_digest_authority() {
        let one = NonZeroU64::new(1).expect("positive");
        assert_eq!(
            TransferContract::authenticated_exact(one, ExpectedTransferDigests::none()),
            Err(TransferContractError::MissingDigest)
        );
        assert_eq!(
            TransferContract::authenticated_below(one, ExpectedTransferDigests::none()),
            Err(TransferContractError::MissingDigest)
        );
        assert_eq!(
            TransferContract::unauthenticated_at_most(one).bytes(),
            TransferByteContract::AtMost(one)
        );
    }

    #[test]
    fn byte_contracts_keep_exact_at_most_and_below_distinct() {
        let four = NonZeroU64::new(4).expect("positive");
        assert!(TransferByteContract::Exact(four).admits_partial(3));
        assert!(TransferByteContract::Exact(four).admits_final(4));
        assert!(!TransferByteContract::Exact(four).admits_final(3));
        assert!(TransferByteContract::AtMost(four).admits_final(4));
        assert!(!TransferByteContract::AtMost(four).admits_final(5));
        assert!(TransferByteContract::Below(four).admits_final(3));
        assert!(!TransferByteContract::Below(four).admits_partial(4));
        assert_eq!(
            admit_bytes(TransferByteContract::Below(four), 3, 1),
            Err(TransferFailureKind::ByteLimitExceeded {
                limit: 4,
                observed: 4,
            })
        );
        assert_eq!(
            admit_bytes(TransferByteContract::AtMost(four), u64::MAX, 1),
            Err(TransferFailureKind::ByteCountOverflow)
        );
    }

    #[test]
    fn retry_policy_caps_total_attempts_at_eight() {
        let seven = [Duration::from_millis(1); 7];
        let eight = [Duration::from_millis(1); 8];
        let accepted = RetryPolicy::transient(&seven).expect("eight attempts");
        assert_eq!(accepted.delay_after(6), Some(Duration::from_millis(1)));
        assert_eq!(accepted.delay_after(7), None);
        assert!(matches!(
            RetryPolicy::transient(&eight),
            Err(RetryPolicyError::TooManyAttempts)
        ));
        assert!(matches!(
            RetryPolicy::transient(&[Duration::ZERO]),
            Err(RetryPolicyError::ZeroDelay)
        ));
        assert!(matches!(
            RetryPolicy::transient(&[MAX_RETRY_DELAY + Duration::from_nanos(1)]),
            Err(RetryPolicyError::DelayExceedsMaximum)
        ));
        assert!(RetryPolicy::transient(&[MAX_RETRY_DELAY; 4]).is_ok());
        assert!(matches!(
            RetryPolicy::transient(&[MAX_RETRY_DELAY; 5]),
            Err(RetryPolicyError::RetryWindowExceedsMaximum)
        ));
    }

    #[test]
    fn transfer_client_config_requires_positive_bounded_timeouts() {
        let connect = Duration::from_secs(5);
        let idle_read = Duration::from_secs(30);
        let request = Duration::from_secs(60);
        let github = transfer_origin("https://github.com/owner/release");
        let release_assets = transfer_origin("https://release-assets.githubusercontent.com/file");
        let origins = vec![github.clone(), release_assets.clone()];
        let bounded = |connect, idle_read, request| {
            TransferClientConfig::bounded(connect, idle_read, request, origins.clone())
        };
        let config = bounded(connect, idle_read, request).expect("bounded transport config");
        let client = TransferClient::build(config).expect("closed transfer client");
        assert!(client.admits_url(
            &reqwest::Url::parse("https://github.com/other/path").expect("GitHub URL")
        ));
        assert!(
            client.admits_url(
                &reqwest::Url::parse("https://release-assets.githubusercontent.com/asset")
                    .expect("release asset URL")
            )
        );
        assert!(
            !client.admits_url(
                &reqwest::Url::parse("https://example.com/asset").expect("other origin")
            )
        );
        assert!(!client.admits_url(
            &reqwest::Url::parse("http://github.com/downgrade").expect("downgrade URL")
        ));

        for (kind, result) in [
            (
                TransferTimeoutKind::Connect,
                bounded(Duration::ZERO, idle_read, request),
            ),
            (
                TransferTimeoutKind::IdleRead,
                bounded(connect, Duration::ZERO, request),
            ),
            (
                TransferTimeoutKind::Request,
                bounded(connect, idle_read, Duration::ZERO),
            ),
        ] {
            assert_eq!(result, Err(TransferClientConfigError::ZeroTimeout(kind)));
        }
        for (kind, result) in [
            (
                TransferTimeoutKind::Connect,
                bounded(
                    MAX_CONNECT_TIMEOUT + Duration::from_nanos(1),
                    idle_read,
                    MAX_REQUEST_TIMEOUT,
                ),
            ),
            (
                TransferTimeoutKind::IdleRead,
                bounded(
                    connect,
                    MAX_IDLE_READ_TIMEOUT + Duration::from_nanos(1),
                    MAX_REQUEST_TIMEOUT,
                ),
            ),
            (
                TransferTimeoutKind::Request,
                bounded(
                    connect,
                    idle_read,
                    MAX_REQUEST_TIMEOUT + Duration::from_nanos(1),
                ),
            ),
        ] {
            assert_eq!(
                result,
                Err(TransferClientConfigError::TimeoutExceedsMaximum(kind))
            );
        }
        assert_eq!(
            bounded(
                Duration::from_secs(2),
                Duration::from_secs(1),
                Duration::from_secs(1),
            ),
            Err(TransferClientConfigError::TimeoutExceedsRequest(
                TransferTimeoutKind::Connect,
            ))
        );
        assert_eq!(
            bounded(
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(1),
            ),
            Err(TransferClientConfigError::TimeoutExceedsRequest(
                TransferTimeoutKind::IdleRead,
            ))
        );
        assert_eq!(
            TransferClientConfig::bounded(connect, idle_read, request, Vec::new()),
            Err(TransferClientConfigError::MissingOrigins)
        );
        assert_eq!(
            TransferClientConfig::bounded(
                connect,
                idle_read,
                request,
                vec![github.clone(); MAX_TRANSFER_ORIGINS + 1],
            ),
            Err(TransferClientConfigError::TooManyOrigins)
        );
        assert_eq!(
            TransferClientConfig::bounded(
                connect,
                idle_read,
                request,
                vec![github.clone(), github],
            ),
            Err(TransferClientConfigError::DuplicateOrigin)
        );
        assert_eq!(
            TransferOrigin::from_url(
                &reqwest::Url::parse("https://user@example.com/file").expect("userinfo URL")
            ),
            Err(TransferOriginError::UserInfo)
        );
        assert_eq!(
            TransferOrigin::from_url(
                &reqwest::Url::parse("ftp://example.com/file").expect("FTP URL")
            ),
            Err(TransferOriginError::UnsupportedScheme)
        );
        let loopback_http =
            reqwest::Url::parse("http://127.0.0.1:8080/file").expect("loopback HTTP URL");
        assert_eq!(
            TransferOrigin::from_url(&loopback_http),
            Err(TransferOriginError::UnsupportedScheme)
        );
        assert!(TransferOrigin::from_loopback_http_for_test_support(&loopback_http).is_ok());
        let ipv6_loopback_http =
            reqwest::Url::parse("http://[::1]:8080/file").expect("IPv6 loopback HTTP URL");
        assert!(TransferOrigin::from_loopback_http_for_test_support(&ipv6_loopback_http).is_ok());
        assert_eq!(
            TransferOrigin::from_loopback_http_for_test_support(
                &reqwest::Url::parse("http://192.0.2.1/file").expect("remote HTTP URL")
            ),
            Err(TransferOriginError::UnsupportedScheme)
        );
    }

    #[test]
    fn pinned_public_origin_rejects_private_mismatched_and_duplicate_addresses() {
        let origin = || transfer_origin("https://downloads.example.com/file");
        PinnedTransferOrigin::public(
            origin(),
            vec!["1.1.1.1:443".parse().expect("public socket address")],
        )
        .expect("public matching-port pin");
        for (addresses, error) in [
            (Vec::new(), PinnedTransferOriginError::MissingAddresses),
            (
                vec![
                    "1.1.1.1:443".parse().expect("public socket address");
                    MAX_PINNED_ADDRESSES_PER_ORIGIN + 1
                ],
                PinnedTransferOriginError::TooManyAddresses,
            ),
            (
                vec!["1.1.1.1:8443".parse().expect("wrong-port address")],
                PinnedTransferOriginError::AddressPortMismatch,
            ),
            (
                vec!["127.0.0.1:443".parse().expect("loopback address")],
                PinnedTransferOriginError::NonPublicAddress,
            ),
            (
                vec![
                    "1.1.1.1:443".parse().expect("first public address"),
                    "1.1.1.1:443".parse().expect("duplicate public address"),
                ],
                PinnedTransferOriginError::DuplicateAddress,
            ),
        ] {
            assert_eq!(
                PinnedTransferOrigin::public(origin(), addresses),
                Err(error)
            );
        }
        assert_eq!(
            PinnedTransferOrigin::public(
                transfer_origin("https://1.1.1.1/file"),
                vec!["8.8.8.8:443".parse().expect("nonmatching host address")],
            ),
            Err(PinnedTransferOriginError::HostAddressMismatch)
        );
        assert!(
            PinnedTransferOrigin::public(
                transfer_origin("https://[2606:4700:4700::1111]/file"),
                vec![
                    "[2606:4700:4700::1111]:443"
                        .parse()
                        .expect("matching public IPv6 address")
                ],
            )
            .is_ok()
        );
        assert_eq!(
            PinnedTransferOrigin::public(
                transfer_origin("https://[2606:4700:4700::1111]/file"),
                vec![
                    "[2606:4700:4700::1001]:443"
                        .parse()
                        .expect("nonmatching public IPv6 address")
                ],
            ),
            Err(PinnedTransferOriginError::HostAddressMismatch)
        );
        assert_eq!(
            PinnedTransferOrigin::public(
                TransferOrigin::from_loopback_http_for_test_support(
                    &reqwest::Url::parse("http://127.0.0.1:8080/file").expect("loopback test URL"),
                )
                .expect("test-only origin"),
                vec![
                    "1.1.1.1:8080"
                        .parse()
                        .expect("public matching-port address")
                ],
            ),
            Err(PinnedTransferOriginError::TestOnlyOrigin)
        );
    }

    #[test]
    fn pinned_public_address_filter_rejects_every_special_network_class() {
        for raw in [
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.1.2",
            "172.16.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.0.1",
            "198.18.0.1",
            "198.19.255.254",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:7f00:1",
            "::a00:1",
            "::ffff:808:808",
            "::808:808",
            "64:ff9b::808:808",
            "64:ff9b:1::808:808",
            "100::1",
            "fc00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001:db8::1",
            "2001::1",
            "2001:2::1",
            "2001:10::1",
            "2001:20::1",
            "2001:100::1",
            "2002:808:808::1",
            "3fff::1",
            "4000::1",
        ] {
            let address = raw.parse().expect("fixed special address");
            assert!(
                !is_public_transfer_address(address),
                "special address was admitted: {raw}"
            );
        }
        for raw in [
            "1.1.1.1",
            "8.8.8.8",
            "2001:4860:4860::8888",
            "2606:4700:4700::1111",
        ] {
            let address = raw.parse().expect("fixed public address");
            assert!(
                is_public_transfer_address(address),
                "public address was rejected: {raw}"
            );
        }
    }

    #[test]
    fn pinned_public_config_rejects_ambiguous_hosts() {
        let connect = Duration::from_secs(5);
        let idle_read = Duration::from_secs(30);
        let request = Duration::from_secs(60);
        let same_host_default = PinnedTransferOrigin::public(
            transfer_origin("https://downloads.example.com/file"),
            vec!["1.1.1.1:443".parse().expect("default-port pin")],
        )
        .expect("default-port origin pin");
        let same_host_alternate = PinnedTransferOrigin::public(
            transfer_origin("https://downloads.example.com:8443/file"),
            vec!["1.1.1.1:8443".parse().expect("alternate-port pin")],
        )
        .expect("alternate-port origin pin");
        assert_eq!(
            TransferClientConfig::bounded_pinned_public(
                connect,
                idle_read,
                request,
                vec![same_host_default, same_host_alternate],
            ),
            Err(TransferClientConfigError::AmbiguousPinnedHost)
        );
        let pinned = PinnedTransferOrigin::public(
            transfer_origin("https://downloads.example.com/file"),
            vec!["1.1.1.1:443".parse().expect("public socket address")],
        )
        .expect("public matching-port pin");
        let config =
            TransferClientConfig::bounded_pinned_public(connect, idle_read, request, vec![pinned])
                .expect("bounded pinned transport config");
        assert!(TransferClient::build(config).is_ok());
    }

    #[test]
    fn redirect_policy_rejects_cross_origin_and_ninth_redirect() {
        let github = transfer_origin("https://github.com/source");
        let release_assets = transfer_origin("https://release-assets.githubusercontent.com/file");
        let origins = [github, release_assets];
        let originating = reqwest::Url::parse("https://github.com/source").expect("origin URL");
        let same_origin = reqwest::Url::parse("https://github.com/redirect").expect("same origin");
        let cross_origin =
            reqwest::Url::parse("https://release-assets.githubusercontent.com/redirect")
                .expect("configured cross origin");
        assert!(transfer_redirect_admitted(
            &origins,
            true,
            std::slice::from_ref(&originating),
            &same_origin,
        ));
        assert!(!transfer_redirect_admitted(
            &origins,
            true,
            std::slice::from_ref(&originating),
            &cross_origin,
        ));
        assert!(transfer_redirect_admitted(
            &origins,
            false,
            std::slice::from_ref(&originating),
            &cross_origin,
        ));
        assert!(!transfer_redirect_admitted(
            &origins,
            true,
            &[],
            &same_origin,
        ));
        let redirects_below_limit = vec![originating.clone(); MAX_REDIRECTS - 1];
        assert!(transfer_redirect_admitted(
            &origins,
            true,
            &redirects_below_limit,
            &same_origin,
        ));
        let redirects_at_limit = vec![originating; MAX_REDIRECTS];
        assert!(!transfer_redirect_admitted(
            &origins,
            true,
            &redirects_at_limit,
            &same_origin,
        ));
    }

    #[test]
    fn engine_retries_network_and_transient_statuses_only() {
        for failure in [
            TransferFailureKind::Network,
            TransferFailureKind::ProviderStatus(425),
            TransferFailureKind::ProviderStatus(503),
        ] {
            assert!(failure.is_retryable(), "{failure:?}");
        }
        for failure in [
            TransferFailureKind::RequestPolicy,
            TransferFailureKind::ProviderStatus(404),
            TransferFailureKind::DigestMismatch(TransferDigestAlgorithm::Sha1),
        ] {
            assert!(!failure.is_retryable(), "{failure:?}");
        }
    }

    #[test]
    fn cleanup_pending_preserves_the_actual_producer_cause() {
        assert_eq!(
            select_attempt_failure(
                ProducerExit::Failed(TransferFailureKind::Network),
                TransferFailureKind::Cancelled,
            ),
            TransferFailureKind::Network
        );
        assert_eq!(
            select_attempt_failure(
                ProducerExit::Failed(TransferFailureKind::Network),
                TransferFailureKind::StageWrite(io::ErrorKind::WriteZero),
            ),
            TransferFailureKind::StageWrite(io::ErrorKind::WriteZero)
        );
    }

    #[test]
    fn provider_requires_exactly_ok_without_a_range_request() {
        assert_eq!(provider_status_failure(reqwest::StatusCode::OK), None);
        for status in [
            reqwest::StatusCode::CREATED,
            reqwest::StatusCode::NO_CONTENT,
            reqwest::StatusCode::PARTIAL_CONTENT,
        ] {
            assert_eq!(
                provider_status_failure(status),
                Some(TransferFailureKind::ProviderStatus(status.as_u16()))
            );
        }
    }

    #[tokio::test]
    async fn cancellation_owner_drop_wakes_waiters() {
        let (sender, mut cancellation) = transfer_cancellation_channel();
        drop(sender);
        cancellation.cancelled().await;
        assert!(cancellation.is_cancelled());
    }

    #[tokio::test]
    async fn writer_channel_closure_interrupts_a_pending_provider_wait() {
        let (owner, mut cancellation) = transfer_cancellation_channel();
        let (messages, receiver) = tokio::sync::mpsc::channel::<WriterMessage>(1);
        let wait = wait_for_writer(&mut cancellation, &messages, std::future::pending::<()>());
        let close_writer = async move {
            tokio::task::yield_now().await;
            drop(receiver);
        };
        let (result, ()) = tokio::join!(wait, close_writer);
        assert_eq!(result, None);
        assert_eq!(
            wait_interruption(&cancellation, &messages),
            TransferFailureKind::ChannelClosed
        );
        drop(owner);
    }

    #[tokio::test]
    async fn transfer_task_drop_cancels_its_supervisor() {
        let (sender, cancellation) = transfer_cancellation_channel();
        let task_cancellation = cancellation.canceller();
        let mut supervisor_cancellation = cancellation.clone();
        let (authority_owner, authority_drops, authority) = authority_probe();
        let supervisor_authority = authority.retained();
        let supervisor_drops = Arc::clone(&authority_drops);
        let (finished, finished_rx) = tokio::sync::oneshot::channel();
        let join = tokio::spawn(async move {
            supervisor_cancellation.cancelled().await;
            assert_eq!(supervisor_drops.load(Ordering::SeqCst), 0);
            drop(supervisor_authority);
            let _ = finished.send(());
            TransferOutcome::Failed {
                report: TransferFailureReport::single(TransferFailureKind::Cancelled),
                authority: ManagedTransferTerminalAuthority::new(test_authority()),
            }
        });
        let task = TransferTask::<()> {
            cancellation: task_cancellation,
            authority,
            join: Some(join),
        };
        drop(authority_owner);
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        drop(task);
        finished_rx.await.expect("supervisor observed task drop");
        assert_eq!(authority_drops.load(Ordering::SeqCst), 1);
        assert!(cancellation.is_cancelled());
        drop(sender);
    }

    #[tokio::test]
    async fn join_failure_returns_retained_unsettled_authority() {
        let (owner, drops, authority) = authority_probe();
        let (cancellation_owner, cancellation) = transfer_cancellation_channel();
        let task = TransferTask::<()> {
            cancellation: cancellation.canceller(),
            authority,
            join: Some(tokio::spawn(async move {
                panic!("synthetic transfer supervisor failure");
            })),
        };
        drop(owner);
        let outcome = task.join().await;
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        assert!(matches!(&outcome, TransferOutcome::Unsettled(_)));
        drop(outcome);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        drop(cancellation_owner);
    }

    #[tokio::test]
    async fn polled_join_drop_cancels_supervisor_and_settles_authority() {
        let (cancellation_owner, cancellation) = transfer_cancellation_channel();
        let (authority_owner, authority_drops, authority) = authority_probe();
        let supervisor_authority = authority.retained();
        let supervisor_drops = Arc::clone(&authority_drops);
        let mut supervisor_cancellation = cancellation.clone();
        let (finished, finished_rx) = tokio::sync::oneshot::channel();
        let join = tokio::spawn(async move {
            supervisor_cancellation.cancelled().await;
            assert_eq!(supervisor_drops.load(Ordering::SeqCst), 0);
            drop(supervisor_authority);
            let _ = finished.send(());
            TransferOutcome::Failed {
                report: TransferFailureReport::single(TransferFailureKind::Cancelled),
                authority: ManagedTransferTerminalAuthority::new(test_authority()),
            }
        });
        let task = TransferTask::<()> {
            cancellation: cancellation.canceller(),
            authority,
            join: Some(join),
        };
        drop(authority_owner);
        let mut joined = Box::pin(task.join());
        std::future::poll_fn(
            |context| match std::future::Future::poll(joined.as_mut(), context) {
                std::task::Poll::Pending => std::task::Poll::Ready(()),
                std::task::Poll::Ready(_) => {
                    panic!("transfer join unexpectedly settled before cancellation")
                }
            },
        )
        .await;
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        drop(joined);
        finished_rx.await.expect("supervisor observed join drop");
        assert_eq!(authority_drops.load(Ordering::SeqCst), 1);
        drop(cancellation_owner);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn target_cancellation_returns_retained_terminal_authority() {
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("temporary root");
        let session = acquire_test_root(temporary.path());
        let root = session.root().expect("root capability");
        let destination = root
            .admit_transient_destination(
                LeafName::new("cancelled-target").expect("portable destination"),
            )
            .expect("reserve transfer destination");
        let (authority_owner, authority_drops, authority) = authority_probe();
        let target = CreateOnlyTransferTarget::new(destination, authority);
        drop(authority_owner);
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        let outcome = target.cancel();
        assert!(matches!(
            &outcome,
            TransferTargetCancelOutcome::Cancelled(_)
        ));
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        drop(outcome);
        assert_eq!(authority_drops.load(Ordering::SeqCst), 1);
        drop(root);
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    }

    #[test]
    fn content_encoding_accepts_only_absent_or_identity_values() {
        use reqwest::header::{HeaderMap, HeaderValue};

        assert!(headers_have_identity_encoding(&HeaderMap::new()));
        for (value, identity) in [
            ("identity", true),
            ("IDENTITY", true),
            ("identity, identity", true),
            ("gzip", false),
            ("br", false),
            ("deflate", false),
            ("zstd", false),
            ("identity, gzip", false),
            ("", false),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_ENCODING, HeaderValue::from_static(value));
            assert_eq!(
                headers_have_identity_encoding(&headers),
                identity,
                "{value:?}"
            );
        }
    }

    #[test]
    fn requested_digest_combinations_hash_only_requested_algorithms() {
        const BODY: &[u8] = b"digest combinations";
        let none = WriterHashers::new(&ExpectedTransferDigests::none()).finish();
        assert_eq!(none.sha1(), None);
        assert_eq!(none.sha512(), None);

        let mut sha1 = WriterHashers::new(&ExpectedTransferDigests::sha1([0; 20]));
        sha1.update(BODY);
        let sha1 = sha1.finish();
        assert_eq!(sha1.sha1(), Some(&Sha1::digest(BODY).into()));
        assert_eq!(sha1.sha512(), None);

        let mut sha512 = WriterHashers::new(&ExpectedTransferDigests::sha512([0; 64]));
        sha512.update(BODY);
        let sha512 = sha512.finish();
        assert_eq!(sha512.sha1(), None);
        assert_eq!(sha512.sha512(), Some(&Sha512::digest(BODY).into()));

        let mut both = WriterHashers::new(&ExpectedTransferDigests::both([0; 20], [0; 64]));
        both.update(BODY);
        let both = both.finish();
        assert!(both.sha1().is_some());
        assert!(both.sha512().is_some());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn source_transfer_verifies_replays_and_discards_without_publication() {
        const BODY: &[u8] = b"bounded managed source";
        let (url, server) = serve_once(BODY).await;
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("temporary root");
        let session = acquire_test_root(temporary.path());
        let root = session.root().expect("root capability");
        let expected_sha1: [u8; 20] = Sha1::digest(BODY).into();
        let contract = TransferContract::authenticated_exact(
            NonZeroU64::new(BODY.len() as u64).expect("non-empty body"),
            ExpectedTransferDigests::sha1(expected_sha1),
        )
        .expect("authenticated contract");
        let (cancellation_owner, cancellation) = transfer_cancellation_channel();
        let destination = root
            .admit_transient_destination(
                LeafName::new("source-reservation").expect("portable reservation"),
            )
            .expect("reserve source destination");
        let (authority_owner, authority_drops, authority) = authority_probe();
        let task = start_source_transfer(
            test_transfer_client(&url),
            url,
            SourceOnlyTransferTarget::new(destination, authority),
            contract,
            RetryPolicy::none(),
            cancellation,
        );
        drop(authority_owner);
        let mut source = match task.join().await {
            TransferOutcome::Complete(source) => source,
            outcome => panic!("source transfer failed: {outcome:?}"),
        };
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        assert_eq!(source.report().bytes(), BODY.len() as u64);
        let mut first = Vec::new();
        source.read_to_end(&mut first).expect("first read");
        assert_eq!(first, BODY);
        source.seek(SeekFrom::Start(0)).expect("rewind");
        let mut second = Vec::new();
        source.read_to_end(&mut second).expect("second read");
        assert_eq!(second, BODY);
        let discard = source.discard();
        assert!(matches!(
            &discard,
            VerifiedTransferDiscardOutcome::Discarded { .. }
        ));
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        drop(discard);
        assert_eq!(authority_drops.load(Ordering::SeqCst), 1);
        assert_one_identity_request(server);
        drop(cancellation_owner);
        drop(root);
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn create_only_transfer_publishes_through_singleton_batch() {
        const BODY: &[u8] = b"bounded managed publication";
        let (url, server) = serve_once(BODY).await;
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("temporary root");
        let session = acquire_test_root(temporary.path());
        let root = session.root().expect("root capability");
        let leaf = LeafName::new("published-artifact").expect("portable destination");
        let expected_sha1: [u8; 20] = Sha1::digest(BODY).into();
        let contract = TransferContract::authenticated_exact(
            NonZeroU64::new(BODY.len() as u64).expect("non-empty body"),
            ExpectedTransferDigests::sha1(expected_sha1),
        )
        .expect("authenticated contract");
        let (cancellation_owner, cancellation) = transfer_cancellation_channel();
        let destination = root
            .admit_transient_destination(leaf)
            .expect("reserve publication destination");
        let (authority_owner, authority_drops, authority) = authority_probe();
        let task = start_create_only_transfer(
            test_transfer_client(&url),
            url,
            CreateOnlyTransferTarget::new(destination, authority),
            contract,
            RetryPolicy::none(),
            cancellation,
        );
        drop(authority_owner);
        let verified = match task.join().await {
            TransferOutcome::Complete(verified) => verified,
            outcome => panic!("create-only transfer failed: {outcome:?}"),
        };
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        let publication = verified.publish_create_new();
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        let (file, report, authority) = match publication {
            TransferPublicationOutcome::Published {
                file,
                report,
                authority,
            } => (file, report, authority),
            outcome => panic!("create-only publication did not settle: {outcome:?}"),
        };
        assert_eq!(report.bytes(), BODY.len() as u64);
        assert_eq!(
            std::fs::read(temporary.path().join("published-artifact"))
                .expect("read published artifact"),
            BODY
        );
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        drop(authority);
        assert_eq!(authority_drops.load(Ordering::SeqCst), 1);
        assert_one_identity_request(server);
        drop(file);
        drop(cancellation_owner);
        drop(root);
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn authenticated_terminal_failure_discards_stage_and_cancels_destination() {
        const BODY: &[u8] = b"authenticated terminal failure";
        let (url, server) = serve_once(BODY).await;
        let temporary = tempfile::tempdir_in(crate::test_temp_root()).expect("temporary root");
        let session = acquire_test_root(temporary.path());
        let root = session.root().expect("root capability");
        let leaf = LeafName::new("failed-reservation").expect("portable reservation");
        let contract = TransferContract::authenticated_exact(
            NonZeroU64::new(BODY.len() as u64).expect("non-empty body"),
            ExpectedTransferDigests::sha1([0; 20]),
        )
        .expect("authenticated contract");
        let (cancellation_owner, cancellation) = transfer_cancellation_channel();
        let destination = root
            .admit_transient_destination(leaf)
            .expect("reserve failed destination");
        let (authority_owner, authority_drops, authority) = authority_probe();
        let task = start_create_only_transfer(
            test_transfer_client(&url),
            url,
            CreateOnlyTransferTarget::new(destination, authority),
            contract,
            RetryPolicy::none(),
            cancellation,
        );
        drop(authority_owner);
        let (report, authority) = match task.join().await {
            TransferOutcome::Failed { report, authority } => (report, authority),
            outcome => panic!("terminal transfer did not settle: {outcome:?}"),
        };
        assert_eq!(authority_drops.load(Ordering::SeqCst), 0);
        assert_eq!(report.attempts(), 1);
        assert_eq!(
            report.last(),
            TransferFailureKind::DigestMismatch(TransferDigestAlgorithm::Sha1)
        );
        drop(authority);
        assert_eq!(authority_drops.load(Ordering::SeqCst), 1);
        assert!(!temporary.path().join("failed-reservation").exists());
        assert_one_identity_request(server);
        drop(cancellation_owner);
        drop(root);
        assert!(matches!(session.revoke(), RootRevokeOutcome::Revoked));
    }

    fn transfer_origin(url: &str) -> TransferOrigin {
        let url = reqwest::Url::parse(url).expect("origin URL");
        TransferOrigin::from_url(&url).expect("transfer origin")
    }

    #[cfg(target_os = "linux")]
    fn test_transfer_client(url: &reqwest::Url) -> TransferClient {
        let config = TransferClientConfig::bounded(
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(10),
            vec![
                TransferOrigin::from_loopback_http_for_test_support(url)
                    .expect("loopback test server origin"),
            ],
        )
        .expect("bounded test transport");
        TransferClient::build(config).expect("transfer client")
    }

    #[cfg(target_os = "linux")]
    fn acquire_test_root(path: &std::path::Path) -> RootSession {
        match RootSession::acquire(path) {
            RootSessionAcquireOutcome::Acquired(session) => session,
            RootSessionAcquireOutcome::NoEffect(error) => {
                panic!("root acquisition had no effect: {error}")
            }
            RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
                match obligation.reconcile() {
                    RootSessionAcquireOutcome::Acquired(session) => session,
                    RootSessionAcquireOutcome::NoEffect(error) => {
                        panic!("root acquisition reconciliation had no effect: {error}")
                    }
                    RootSessionAcquireOutcome::AppliedUnverified(obligation) => {
                        let error = obligation.error().to_string();
                        let _ = obligation.cleanup();
                        panic!("root acquisition remained indeterminate: {error}")
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    async fn serve_once(body: &'static [u8]) -> (reqwest::Url, crate::http::test_server::Server) {
        use crate::http::test_server::{response, serve};
        let server = serve(vec![response("200 OK", &[], body)]).await;
        let url = reqwest::Url::parse(&server.url("/artifact")).expect("fixture URL");
        (url, server)
    }

    #[cfg(target_os = "linux")]
    fn assert_one_identity_request(server: crate::http::test_server::Server) {
        let requests = server.finish();
        assert!(matches!(&requests[..], [head]
            if head.to_ascii_lowercase().contains("accept-encoding: identity")));
    }
}
