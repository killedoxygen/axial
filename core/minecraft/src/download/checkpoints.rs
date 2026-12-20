//! Download progress is disposable. Only the original transfer contract can
//! authenticate a completed file. The store never sees a URL or destination.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::oneshot;

pub const BLOCK: usize = 256 << 10;

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
pub struct Artifact {
    pub sha1: [u8; 20],
    pub size: u64,
}

impl Artifact {
    pub(crate) fn exact(size: Option<u64>, sha1: Option<&str>) -> Option<Self> {
        Some(Self {
            size: size.filter(|&n| n > 0)?,
            sha1: super::decode_sha1(sha1?)?,
        })
    }
}

pub const MAX_PREPARED: usize = 6 << 20;

/// Opaque derived data, isolated from authenticated downloads and never used
/// as file evidence. The runtime has its own schema and input fingerprints.
pub trait PreparedStore: Send + Sync {
    fn load(&self, client: [u8; 20]) -> Option<oneshot::Receiver<Vec<u8>>>;
    fn publish(&self, client: [u8; 20], bytes: Vec<u8>);
}

pub trait CheckpointStore: Send + Sync {
    fn has_progress(&self, _artifact: Artifact) -> bool {
        false
    }
    fn request(&self, artifact: Artifact, offset: u64) -> Option<oneshot::Receiver<Vec<u8>>>;
    fn save(&self, artifact: Artifact, offset: u64, bytes: &[u8]);
    fn prepared(&self) -> Option<&dyn PreparedStore> {
        None
    }
    fn close(&self);
}

/// One bounded, disposable set of untrusted prefixes. Publication always
/// uses the foreground install's own manifest, size and digest.
pub struct DownloadDraft {
    #[cfg(feature = "test-support")]
    pub(super) test_endpoints: Option<super::InstallTestEndpoints>,
    limit: u64,
    buffers: Mutex<Buffers>,
}

#[derive(Default)]
struct Buffers {
    // One anonymous allocation avoids per-file page rounding and returns
    // the whole draft to the OS on cancellation, even on caching allocators.
    storage: Option<memmap2::MmapMut>,
    files: HashMap<Artifact, std::ops::Range<usize>>,
    reserved: u64,
}

impl DownloadDraft {
    pub fn new(limit: u64) -> Self {
        Self {
            #[cfg(feature = "test-support")]
            test_endpoints: None,
            buffers: Mutex::default(),
            limit: limit.min(isize::MAX as u64),
        }
    }

    #[cfg(feature = "test-support")]
    pub fn with_test_endpoints(mut self, endpoints: Option<super::InstallTestEndpoints>) -> Self {
        self.test_endpoints = endpoints;
        self
    }

    pub fn buffered_bytes(&self) -> usize {
        let buffers = self.buffers.lock().unwrap();
        buffers.files.values().map(ExactSizeIterator::len).sum()
    }

    pub(crate) async fn collect(
        &self,
        checkpoints: &Checkpoints,
        artifact: Artifact,
        request: impl FnOnce() -> Option<reqwest::RequestBuilder>,
    ) {
        use crate::http;
        if checkpoints.has_progress(artifact) {
            return;
        }
        // Keep room for small files even if the client is larger than the budget.
        let size = artifact.size.min(self.limit / 2);
        {
            let mut buffers = self.buffers.lock().unwrap();
            let charge = size.saturating_add(256); // include the map entry and allocation
            if size == 0
                || charge > self.limit - buffers.reserved
                || buffers.files.len() >= 8192
                || buffers.files.contains_key(&artifact)
            {
                return;
            }
            if buffers.storage.is_none() {
                let Ok(storage) = memmap2::MmapMut::map_anon(self.limit as usize) else {
                    buffers.reserved = self.limit;
                    return;
                };
                buffers.storage = Some(storage);
            }
            let start = buffers.reserved as usize;
            buffers.reserved += charge;
            buffers.files.insert(artifact, start..start);
        }
        let Some(request) = request() else { return };
        let read = async {
            let mut body = http::send(request, artifact.size).await?;
            let mut received = 0;
            while let Some(chunk) = body.chunk().await? {
                let mut buffers = self.buffers.lock().unwrap();
                let Buffers { storage, files, .. } = &mut *buffers;
                let Some(range) = files.get_mut(&artifact) else {
                    break;
                };
                let chunk = chunk.as_ref();
                let n = chunk.len().min(size as usize - range.len());
                let end = range.end + n;
                storage.as_mut().unwrap()[range.end..end].copy_from_slice(&chunk[..n]);
                range.end = end;
                received = range.len() as u64;
                if received == size {
                    break;
                }
            }
            Ok::<_, http::FetchError>(received)
        };
        // A broken connection can still leave a resumable prefix.
        let _ = super::client::download(read, |bytes| *bytes, http::FetchError::is_retryable).await;
    }
}

impl crate::runtime::ManagedRuntimeCache {
    pub fn with_draft(mut self, draft: Option<&Arc<DownloadDraft>>) -> Self {
        self.checkpoints.draft = draft.map(Arc::downgrade).unwrap_or_default();
        self
    }
}

#[derive(Clone, Default)]
pub struct Checkpoints {
    draft: Weak<DownloadDraft>,
    store: Option<Arc<dyn CheckpointStore>>,
    pub(super) staging: bool,
}

impl Checkpoints {
    pub fn new(store: impl CheckpointStore + 'static) -> Self {
        Self {
            store: Some(Arc::new(store)),
            ..Self::default()
        }
    }

    fn has_progress(&self, artifact: Artifact) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| store.has_progress(artifact))
    }

    pub async fn fetch(
        &self,
        client: &reqwest::Client,
        url: &str,
        limit: u64,
        expected: crate::http::Expected,
    ) -> Result<crate::http::Fetched, crate::http::FetchError> {
        crate::http::fetch_progress(
            client,
            url,
            limit,
            expected,
            &mut Vec::new(),
            self.for_source(expected, limit),
        )
        .await
    }

    pub fn prepared(&self) -> Option<&dyn PreparedStore> {
        self.store.as_ref()?.prepared()
    }

    pub(crate) fn close(&self) {
        if let Some(store) = &self.store {
            store.close();
        }
    }

    pub(crate) fn for_source(
        &self,
        expected: crate::http::Expected,
        limit: u64,
    ) -> Option<Progress<'_>> {
        let artifact = Artifact {
            sha1: expected.sha1?,
            size: expected.size?,
        };
        if self.store.is_none() && self.draft.strong_count() == 0 {
            return None;
        }
        (artifact.size != 0 && artifact.size <= limit).then_some(Progress {
            artifact,
            checkpoints: self,
            staging: self.staging,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Progress<'a> {
    pub(crate) staging: bool,
    artifact: Artifact,
    checkpoints: &'a Checkpoints,
}

impl Progress<'_> {
    pub(crate) fn take_draft(self) -> Option<Vec<u8>> {
        let draft = self.checkpoints.draft.upgrade()?;
        let mut buffers = draft.buffers.lock().ok()?;
        let range = buffers.files.remove(&self.artifact)?;
        if range.len() < BLOCK && range.len() as u64 != self.artifact.size {
            return None;
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(range.len()).ok()?;
        bytes.extend_from_slice(&buffers.storage.as_ref()?[range]);
        if buffers.files.is_empty() {
            buffers.storage = None;
        }
        Some(bytes)
    }

    pub async fn read(self, offset: u64) -> Option<Vec<u8>> {
        let remaining = self.artifact.size.checked_sub(offset)?;
        if remaining == 0 {
            return None;
        }
        let store = self.checkpoints.store.as_ref()?;
        let bytes = store.request(self.artifact, offset)?.await.ok()?;
        (bytes.len() as u64 == remaining.min(BLOCK as u64)).then_some(bytes)
    }

    /// The frame writer admits the origin and reserves the first block.
    /// An unusable prefix falls back to the ordinary streaming transfer.
    pub async fn restore(
        self,
        client: &reqwest::Client,
        url: &reqwest::Url,
    ) -> Option<(Vec<u8>, u64, axial_resource::PhysicalScratchPermit)> {
        use sha1::Digest;
        let (mut bytes, from_disk) = match self.take_draft() {
            Some(bytes) => (bytes, false),
            None => (self.read(0).await?, true),
        };
        let size = self.artifact.size;
        let reservation = axial_resource::process_physical_work()
            .try_reserve_scratch(size)
            .ok()??;
        bytes
            .try_reserve_exact(usize::try_from(size).ok()?.checked_sub(bytes.len())?)
            .ok()?;
        if from_disk {
            while let Some(block) = self.read(bytes.len() as u64).await {
                bytes.extend_from_slice(&block);
            }
        }
        let offset = bytes.len() as u64;
        if offset < size {
            let response = client
                .get(url.clone())
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .header(reqwest::header::RANGE, format!("bytes={offset}-"))
                .send()
                .await
                .ok()?;
            if !crate::http::exact_suffix(&response, offset, size) {
                return None;
            }
            let mut body = crate::http::admit(response, size - offset).ok()?;
            while let Some(chunk) = body.chunk().await.ok()? {
                bytes.extend_from_slice(chunk.as_ref());
            }
        }
        if bytes.len() as u64 != size || sha1::Sha1::digest(&bytes)[..] != self.artifact.sha1 {
            return None;
        }
        // A draft can end mid-block. A suffix alone is not a reusable checkpoint.
        if from_disk {
            for (index, block) in bytes[offset as usize..].chunks(BLOCK).enumerate() {
                self.save(offset + (index * BLOCK) as u64, block);
            }
        }
        Some((bytes, size - offset, reservation))
    }

    pub fn save(self, offset: u64, bytes: &[u8]) {
        if let Some(store) = &self.checkpoints.store
            && offset < self.artifact.size
            && bytes.len() as u64 == (self.artifact.size - offset).min(BLOCK as u64)
        {
            store.save(self.artifact, offset, bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{
        self,
        test_server::{response, serve},
    };
    use sha1::{Digest, Sha1};

    #[derive(Default)]
    struct Blocks(Mutex<Vec<u64>>);

    impl CheckpointStore for Blocks {
        fn request(&self, _: Artifact, _: u64) -> Option<oneshot::Receiver<Vec<u8>>> {
            None
        }

        fn save(&self, _: Artifact, offset: u64, _: &[u8]) {
            self.0.lock().unwrap().push(offset);
        }

        fn close(&self) {}
    }

    #[tokio::test]
    async fn draft_is_single_use_and_rechecked_against_the_current_manifest() {
        let bytes = [vec![42; BLOCK], b"end".to_vec()].concat();
        let size = bytes.len() as u64;
        let sha1 = Sha1::digest(&bytes).into();
        let artifact = Artifact { size, sha1 };
        let expected = http::Expected {
            size: Some(size),
            sha1: Some(sha1),
        };
        let full = response("200 OK", &[], &bytes);
        let suffix = response(
            "206 Partial Content",
            &[("Content-Range", "bytes 262144-262146/262147")],
            b"end",
        );
        let corrupt = vec![7; bytes.len()];
        for (initial, next, transferred) in [
            (bytes.as_slice(), vec![], 0),
            (&bytes[..BLOCK], vec![suffix], 3),
            (&bytes[..BLOCK], vec![full.clone()], size),
            (
                &bytes[..BLOCK],
                vec![response("400 Bad Request", &[], b""), full.clone()],
                size,
            ),
            (&corrupt, vec![full.clone()], size),
        ] {
            let count = next.len() + 1;
            let server = serve(
                std::iter::once(response("200 OK", &[], initial))
                    .chain(next)
                    .collect(),
            )
            .await;
            let url = server.url("/client");
            let draft = Arc::new(DownloadDraft::new(2 * size));
            let blocks = Arc::new(Blocks::default());
            let checkpoints = Checkpoints {
                store: Some(blocks.clone()),
                draft: Arc::downgrade(&draft),
                staging: false,
            };
            draft
                .collect(&checkpoints, artifact, || {
                    Some(http::loopback_client().get(&url))
                })
                .await;
            let changed = http::Expected {
                sha1: Some([9; 20]),
                ..expected
            };
            let other = checkpoints.for_source(changed, size).unwrap();
            assert!(other.take_draft().is_none());
            let result = checkpoints
                .fetch(http::loopback_client(), &url, size, expected)
                .await;
            let requests = server.finish();
            let fetched = result.unwrap();
            assert_eq!(fetched.bytes, bytes);
            assert_eq!(fetched.transferred, transferred);
            if transferred > 0 {
                assert_eq!(*blocks.0.lock().unwrap(), [0, BLOCK as u64]);
            }
            assert_eq!(requests.len(), count);
            if count == 3 {
                assert!(!requests[2].to_lowercase().contains("range:"));
            }
            if initial.len() == BLOCK {
                assert!(requests[1].to_lowercase().contains("range: bytes=262144-"));
            }
            assert_eq!(draft.buffered_bytes(), 0);
        }
    }
}
