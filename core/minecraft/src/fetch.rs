//! The one downloader. Everything Axial gets from the internet comes through here:
//! HTTPS only, the system's proxy, one size limit per answer, one retry rule and one
//! limit for downloads at a time. Dropping a future stops the download.

use axial_resource::process_physical_work;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, RANGE};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::sync::{Semaphore, SemaphorePermit};

pub const USER_AGENT: &str = concat!("axial/", env!("CARGO_PKG_VERSION"));
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_millis(1_500),
    Duration::from_millis(4_000),
];
const MAX_REDIRECTS: usize = 10;
const DOWNLOADS: u32 = 64;
const DOWNLOADS_WHILE_PLAYING: u32 = 8;
const BLOCK: usize = 256 << 10;

/// What every Axial client has in common. Redirects stay on HTTPS.
pub fn builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(DOWNLOADS as usize)
        .pool_idle_timeout(Duration::from_secs(120))
        .tcp_keepalive(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if attempt.url().scheme() == "https" {
                attempt.follow()
            } else {
                attempt.error("a redirect must use HTTPS")
            }
        }))
}

fn client_for(url: &str) -> Result<(&'static Client, Url), FetchError> {
    let mut url = Url::parse(url).map_err(|_| FetchError::Refused)?;
    if !url.username().is_empty() || url.password().is_some() || url.host_str().is_none() {
        return Err(FetchError::Refused);
    }
    #[cfg(any(test, feature = "test-support"))]
    if is_loopback(&url) {
        static LOOPBACK: OnceLock<Client> = OnceLock::new();
        let client = LOOPBACK.get_or_init(|| builder().no_proxy().build().expect("client"));
        return Ok((client, url));
    }
    // Old versions name addresses from before their servers spoke HTTPS.
    if url.scheme() == "http" {
        let _ = url.set_scheme("https");
    }
    if url.scheme() != "https" {
        return Err(FetchError::Refused);
    }
    static CLIENT: OnceLock<Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| builder().https_only(true).build().expect("client"));
    Ok((client, url))
}

/// Test servers speak plain HTTP on this machine.
#[cfg(any(test, feature = "test-support"))]
pub fn is_loopback(url: &Url) -> bool {
    url.scheme() == "http"
        && url
            .host_str()
            .and_then(|host| host.trim_matches(['[', ']']).parse().ok())
            .is_some_and(|address: std::net::IpAddr| address.is_loopback())
}

/// The error never holds the address, which can carry a secret.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("the address is not allowed")]
    Refused,
    #[error("the request failed")]
    Request(#[source] reqwest::Error),
    #[error("the answer is larger than {limit} bytes")]
    TooLarge { limit: u64 },
    #[error("the answer has {observed} bytes instead of {expected}")]
    WrongSize { expected: u64, observed: u64 },
    #[error("the answer does not match its published hash")]
    WrongHash,
    #[error("the file could not be written")]
    File(#[from] io::Error),
}

impl From<reqwest::Error> for FetchError {
    fn from(error: reqwest::Error) -> Self {
        Self::Request(error.without_url())
    }
}

impl FetchError {
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Request(error) => error.status().map(|status| status.as_u16()),
            _ => None,
        }
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Request(error) if error.is_timeout())
    }

    /// Whether the same request can succeed a moment later.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Request(error) => match error.status() {
                Some(status) => matches!(status.as_u16(), 408 | 425 | 429 | 500..=599),
                None => !error.is_redirect() && !error.is_builder(),
            },
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hash {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
    Sha512([u8; 64]),
}

impl Hash {
    /// The kind of hash follows from its length.
    pub fn from_hex(value: &str) -> Option<Self> {
        let bytes = hex::decode(value.trim()).ok()?;
        match bytes.len() {
            20 => bytes.try_into().ok().map(Self::Sha1),
            32 => bytes.try_into().ok().map(Self::Sha256),
            64 => bytes.try_into().ok().map(Self::Sha512),
            _ => None,
        }
    }

    fn hasher(self) -> Hasher {
        match self {
            Self::Sha1(_) => Hasher::Sha1(Sha1::new()),
            Self::Sha256(_) => Hasher::Sha256(Sha256::new()),
            Self::Sha512(_) => Hasher::Sha512(Sha512::new()),
        }
    }

    pub fn matches(self, bytes: &[u8]) -> bool {
        let mut hasher = self.hasher();
        hasher.update(bytes);
        hasher.finish() == self
    }
}

#[derive(Clone)]
enum Hasher {
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512),
}

impl Hasher {
    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(hasher) => hasher.update(bytes),
            Self::Sha256(hasher) => hasher.update(bytes),
            Self::Sha512(hasher) => hasher.update(bytes),
        }
    }

    fn finish(self) -> Hash {
        match self {
            Self::Sha1(hasher) => Hash::Sha1(hasher.finalize().into()),
            Self::Sha256(hasher) => Hash::Sha256(hasher.finalize().into()),
            Self::Sha512(hasher) => Hash::Sha512(hasher.finalize().into()),
        }
    }
}

/// Something to download: at most `limit` bytes, and what is known about them.
#[derive(Clone, Debug)]
pub struct Want {
    pub url: String,
    pub limit: u64,
    pub size: Option<u64>,
    pub hash: Option<Hash>,
}

impl Want {
    pub fn new(url: impl Into<String>, limit: u64) -> Self {
        Self {
            url: url.into(),
            limit,
            size: None,
            hash: None,
        }
    }

    pub fn size(mut self, size: Option<u64>) -> Self {
        self.size = size;
        self
    }

    pub fn hash(mut self, hash: impl Into<Option<Hash>>) -> Self {
        self.hash = hash.into();
        self
    }

    fn check(&self, observed: u64, hasher: Option<Hasher>) -> Result<(), FetchError> {
        if let Some(expected) = self.size.filter(|size| *size != observed) {
            return Err(FetchError::WrongSize { expected, observed });
        }
        if hasher.map(Hasher::finish) != self.hash {
            return Err(FetchError::WrongHash);
        }
        Ok(())
    }
}

/// One request, for what a person is waiting to see.
pub async fn get(want: &Want) -> Result<Vec<u8>, FetchError> {
    let (client, url) = client_for(&want.url)?;
    answer(client.get(url), want).await
}

/// One question to a service that answers in JSON.
pub async fn post(want: &Want, body: &serde_json::Value) -> Result<Vec<u8>, FetchError> {
    let (client, url) = client_for(&want.url)?;
    answer(client.post(url).json(body), want).await
}

async fn answer(request: RequestBuilder, want: &Want) -> Result<Vec<u8>, FetchError> {
    let bytes = read(request.send().await?, want.limit).await?;
    let mut hasher = want.hash.map(Hash::hasher);
    if let Some(hasher) = &mut hasher {
        hasher.update(&bytes);
    }
    want.check(bytes.len() as u64, hasher)?;
    Ok(bytes)
}

/// The body of a successful answer. `limit` counts what it unpacks to.
pub async fn read(response: Response, limit: u64) -> Result<Vec<u8>, FetchError> {
    let mut response = response.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if (bytes.len() + chunk.len()) as u64 > limit {
            return Err(FetchError::TooLarge { limit });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// `get`, as one of the downloads and with new tries after a passing failure.
pub async fn fetch(want: &Want) -> Result<Vec<u8>, FetchError> {
    let mut tries = 0;
    loop {
        let slot = slot().await;
        let result = get(want).await;
        drop(slot);
        if !again(&result, &mut tries).await {
            return result;
        }
    }
}

/// Downloads into the file `part` and checks it; the caller moves it to its place. What
/// an earlier try left in `part` is continued. `progress` gets the bytes that were added,
/// or taken back when the file starts again.
pub async fn download(want: &Want, part: &Path, progress: impl Fn(i64)) -> Result<(), FetchError> {
    let counted = AtomicI64::new(0);
    let count = |have: u64| progress(have as i64 - counted.swap(have as i64, Relaxed));
    let mut tries = 0;
    loop {
        let slot = slot().await;
        let result = transfer(want, part, &count).await;
        drop(slot);
        if !again(&result, &mut tries).await {
            return result;
        }
    }
}

async fn transfer(want: &Want, part: &Path, count: &impl Fn(u64)) -> Result<(), FetchError> {
    let (client, url) = client_for(&want.url)?;
    let mut file = tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(part)
        .await?;
    let mut hasher = want.hash.map(Hash::hasher);
    let mut have = 0;
    // Without a size and a hash nobody could tell whether two halves belong together.
    if let (Some(size), Some(hasher)) = (want.size, &mut hasher) {
        let mut block = vec![0; BLOCK];
        while let read @ 1.. = file.read(&mut block).await? {
            hasher.update(&block[..read]);
            have += read as u64;
        }
        if have >= size {
            if want.check(have, hasher.clone().into()).is_ok() {
                count(have);
                return Ok(());
            }
            have = 0;
        }
    }
    let request = |from: u64| {
        // A packed answer has no byte positions to continue from.
        let request = client.get(url.clone()).header(ACCEPT_ENCODING, "identity");
        if from == 0 {
            request
        } else {
            request.header(RANGE, format!("bytes={from}-"))
        }
    };
    let mut response = request(have).send().await?;
    if have > 0 && !continues(&response, have) {
        have = 0;
        if response.status() != StatusCode::OK {
            response = request(0).send().await?;
        }
    }
    let mut response = response.error_for_status()?;
    if have == 0 {
        file.set_len(0).await?;
        file.rewind().await?;
        hasher = want.hash.map(Hash::hasher);
    }
    count(have);
    let mut file = BufWriter::with_capacity(BLOCK, file);
    let received = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                have += chunk.len() as u64;
                if have > want.limit {
                    break Err(FetchError::TooLarge { limit: want.limit });
                }
                if let Some(hasher) = &mut hasher {
                    hasher.update(&chunk);
                }
                file.write_all(&chunk).await?;
                count(have);
            }
            Ok(None) => break Ok(()),
            Err(error) => break Err(error.into()),
        }
    };
    // What came before a break is where the next try goes on.
    file.flush().await?;
    received?;
    let file = file.into_inner();
    let checked = want.check(have, hasher);
    if checked.is_err() {
        file.set_len(0).await?;
        count(0);
    } else {
        let file = file.into_std().await;
        tokio::task::spawn_blocking(move || axial_fs::hand_over(&file))
            .await
            .map_err(io::Error::from)??;
    }
    checked
}

fn continues(response: &Response, from: u64) -> bool {
    response.status() == StatusCode::PARTIAL_CONTENT
        && response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|range| range.to_str().ok())
            .is_some_and(|range| range.starts_with(&format!("bytes {from}-")))
}

/// Waits, if another try can help.
async fn again<T>(result: &Result<T, FetchError>, tries: &mut usize) -> bool {
    let is_passing = result.as_ref().is_err_and(FetchError::is_transient);
    let Some(delay) = RETRY_DELAYS.get(*tries).filter(|_| is_passing) else {
        return false;
    };
    *tries += 1;
    tokio::time::sleep(*delay).await;
    true
}

/// A place among the downloads. While a game runs, each takes the room of several.
async fn slot() -> SemaphorePermit<'static> {
    static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(DOWNLOADS as usize));
    let size = if process_physical_work().has_running_activity() {
        DOWNLOADS / DOWNLOADS_WHILE_PLAYING
    } else {
        1
    };
    SLOTS.acquire_many(size).await.expect("downloads stay open")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{response, serve};

    fn want(url: String, bytes: &[u8]) -> Want {
        Want::new(url, 1 << 20)
            .size(Some(bytes.len() as u64))
            .hash(Hash::Sha1(Sha1::digest(bytes).into()))
    }

    #[tokio::test]
    async fn an_answer_over_the_limit_is_refused_also_when_it_only_unpacks_to_it() {
        use std::io::Write;
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        packed.write_all(&[0; 100_000]).unwrap();
        let packed = packed.finish().unwrap();
        assert!(packed.len() < 1_000);
        let server = serve(vec![
            response("200 OK", &[], &[0; 1_001]),
            response("200 OK", &[("Content-Encoding", "gzip")], &packed),
            response("200 OK", &[("Content-Encoding", "gzip")], &packed),
        ])
        .await;
        for _ in 0..2 {
            let refused = get(&Want::new(server.url("/"), 1_000)).await;
            assert!(matches!(
                refused,
                Err(FetchError::TooLarge { limit: 1_000 })
            ));
        }
        let read = get(&Want::new(server.url("/"), 100_000)).await.unwrap();
        assert_eq!(read, [0; 100_000]);
    }

    #[tokio::test]
    async fn only_https_is_asked_and_followed() {
        for refused in ["ftp://127.0.0.1/", "https://a:b@example.com/"] {
            let refused = get(&Want::new(refused, 1)).await;
            assert!(matches!(refused, Err(FetchError::Refused)));
        }
        let (_, old) = client_for("http://files.minecraftforge.net/maven/").unwrap();
        assert_eq!(old.as_str(), "https://files.minecraftforge.net/maven/");
        let target = serve(vec![response("200 OK", &[], b"plain")]).await;
        let location = target.url("/");
        let server = serve(vec![response("302 Found", &[("Location", &location)], b"")]).await;
        let error = get(&Want::new(server.url("/"), 100)).await.unwrap_err();
        assert!(matches!(&error, FetchError::Request(error) if error.is_redirect()));
        assert!(!format!("{error:?}").contains(&server.origin));
        assert!(target.finish().is_empty());
    }

    #[tokio::test]
    async fn a_broken_download_goes_on_where_it_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let part = folder.path().join("part");
        let bytes: Vec<u8> = (0..200_000_u32).map(|n| n as u8).collect();
        let cut = |from: usize, to: usize| {
            let range = format!("bytes {from}-{}/{}", bytes.len() - 1, bytes.len());
            let length = (bytes.len() - from).to_string();
            let head: &[(&str, &str)] = &[("Content-Range", &range), ("Content-Length", &length)];
            let status = if from == 0 {
                "200 OK"
            } else {
                "206 Partial Content"
            };
            response(
                status,
                if from == 0 { &head[1..] } else { head },
                &bytes[from..to],
            )
        };
        let server = serve(vec![
            cut(0, 60_000),
            cut(60_000, 90_000),
            cut(90_000, 200_000),
        ])
        .await;
        let done = AtomicI64::new(0);
        download(&want(server.url("/"), &bytes), &part, |added| {
            done.fetch_add(added, Relaxed);
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), bytes);
        assert_eq!(done.into_inner(), bytes.len() as i64);
        let requests = server.finish();
        assert!(requests[2].contains("range: bytes=90000-"), "{requests:?}");
    }

    #[tokio::test]
    async fn a_changed_file_starts_again_and_a_wrong_one_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let part = folder.path().join("part");
        std::fs::write(&part, b"old half").unwrap();
        let server = serve(vec![
            response("416 Range Not Satisfiable", &[], b""),
            response("200 OK", &[], b"the new file"),
            response("200 OK", &[], b"the bad file"),
        ])
        .await;
        let new = want(server.url("/"), b"the new file");
        download(&new, &part, |_| ()).await.unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), b"the new file");

        std::fs::remove_file(&part).unwrap();
        let wrong = download(&new, &part, |_| ()).await;
        assert!(matches!(wrong, Err(FetchError::WrongHash)));
        assert_eq!(std::fs::read(&part).unwrap(), b"");
    }
}
