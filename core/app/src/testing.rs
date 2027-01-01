//! What the tests share: the real services in a temporary folder, and a
//! loopback server.

use sha2::{Digest, Sha512};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use tokio::sync::{mpsc, oneshot};

use crate::{
    content::{
        model::{CanonicalId, ContentDependency, ContentKind, FileRef, ProviderId},
        provenance::ManifestEntry,
    },
    instances::{
        create::InstanceService,
        directory::{InstanceDirectories, Registry},
    },
    library::{LibraryId, LibraryLifecycle},
    storage::{MetadataStore, SCHEMA},
    tasks::{Exclusions, TaskOwner},
};

/// The record of a file with these bytes that Axial installed.
pub(crate) fn recorded(
    project: &str,
    version: &str,
    kind: ContentKind,
    filename: &str,
    bytes: &[u8],
    dependencies: Vec<ContentDependency>,
) -> ManifestEntry {
    ManifestEntry::managed(
        CanonicalId::for_project(ProviderId::Modrinth, project),
        ProviderId::Modrinth,
        project.into(),
        version.into(),
        kind,
        &FileRef {
            url: format!("https://cdn.example.com/{filename}"),
            filename: filename.into(),
            sha1: None,
            sha512: Some(hex::encode(Sha512::digest(bytes))),
            size: Some(bytes.len() as u64),
            primary: true,
        },
        dependencies,
        None,
    )
    .unwrap()
}

/// An archive with these files, such as a mod or a pack.
pub(crate) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// Axial refuses a path with a link in it, and on a Mac the usual temporary folder has one.
pub(crate) fn temp_dir() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

/// The services over one temporary folder.
pub(crate) struct Fixture {
    pub root: tempfile::TempDir,
    pub library: LibraryLifecycle,
    pub storage: Arc<MetadataStore>,
    pub directories: InstanceDirectories,
    pub tasks: TaskOwner,
}

pub(crate) struct Builder {
    memory: bool,
    prefix: &'static str,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        Self::builder().build()
    }

    pub(crate) fn builder() -> Builder {
        Builder {
            memory: false,
            prefix: ".tmp",
        }
    }

    pub(crate) fn instances(&self) -> InstanceService {
        InstanceService::new(self.directories.clone(), self.tasks.clone())
    }

    #[cfg(unix)]
    pub(crate) async fn create_instance(&self, name: &str) -> crate::instances::model::Instance {
        crate::instances::create::tests::create(&self.instances(), name).await
    }
}

impl Builder {
    /// Keeps metadata in memory instead of `metadata.sqlite` under the root.
    pub(crate) fn in_memory(mut self) -> Self {
        self.memory = true;
        self
    }

    /// Names the root, e.g. to put spaces or non-ASCII text in every path.
    pub(crate) fn prefix(mut self, prefix: &'static str) -> Self {
        self.prefix = prefix;
        self
    }

    pub(crate) fn build(self) -> Fixture {
        let root = tempfile::Builder::new()
            .prefix(self.prefix)
            .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
            .unwrap();
        let (library, storage, directories, tasks) = self.open(root.path(), LibraryId::new());
        Fixture {
            root,
            library,
            storage,
            directories,
            tasks,
        }
    }

    /// Opens the folder again, as after a restart. Drop the old services first.
    pub(crate) fn reopen(self, fixture: Fixture) -> Fixture {
        let Fixture {
            root,
            library,
            storage,
            directories,
            tasks,
        } = fixture;
        let id = library.admit().unwrap().library_id();
        drop((library, storage, directories, tasks));
        let (library, storage, directories, tasks) = self.open(root.path(), id);
        Fixture {
            root,
            library,
            storage,
            directories,
            tasks,
        }
    }

    fn open(
        self,
        root: &Path,
        id: LibraryId,
    ) -> (
        LibraryLifecycle,
        Arc<MetadataStore>,
        InstanceDirectories,
        TaskOwner,
    ) {
        let library = LibraryLifecycle::open_with_id(root, id).unwrap();
        let storage = if self.memory {
            MetadataStore::in_memory()
        } else {
            MetadataStore::open(root.join("metadata.sqlite"))
        };
        let storage = Arc::new(storage.unwrap());
        storage.migrate(SCHEMA).unwrap();
        let directories = InstanceDirectories::new(
            Registry::new(storage.clone()),
            library.clone(),
            Exclusions::new(),
        );
        (library, storage, directories, TaskOwner::new(16))
    }
}

const MAX_REQUEST: usize = 2 * 1024 * 1024;
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
    gate: Option<oneshot::Receiver<()>>,
}

impl Reply {
    pub(crate) fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self::status(200, body)
    }

    pub(crate) fn json(value: serde_json::Value) -> Self {
        Self::ok(value.to_string()).header("Content-Type", "application/json")
    }

    pub(crate) fn status(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: String::new(),
            body: body.into(),
            gate: None,
        }
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push_str(&format!("{name}: {value}\r\n"));
        self
    }

    /// Sends the reply only once the test opens the gate.
    pub(crate) fn held_until(mut self, gate: oneshot::Receiver<()>) -> Self {
        self.gate = Some(gate);
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub line: String,
    pub body: Vec<u8>,
}

impl Request {
    pub(crate) fn path(&self) -> &str {
        self.line.split(' ').nth(1).unwrap_or_default()
    }
}

/// Answers one connection with each reply, in order, on a thread of its own, so
/// that a paused test can't stop it. Keeps every request.
pub(crate) struct Server {
    pub origin: String,
    requests: mpsc::UnboundedReceiver<Request>,
    thread: JoinHandle<()>,
}

pub(crate) struct Served {
    pub requests: Vec<Request>,
}

impl Server {
    pub(crate) fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (received, requests) = mpsc::unbounded_channel();
        let thread = std::thread::spawn(move || {
            for reply in replies {
                let mut stream = accept(&listener);
                let _ = received.send(read_request(&mut stream));
                respond(&mut stream, reply);
            }
        });
        Self {
            origin,
            requests,
            thread,
        }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    /// The next request, as soon as it is here and before it is answered.
    pub(crate) async fn request(&mut self) -> Request {
        self.requests.recv().await.unwrap()
    }

    /// Waits until every reply was used and returns the requests that were not
    /// taken before. It blocks, so call it after the client is done.
    pub(crate) fn finish(mut self) -> Served {
        self.thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        Served {
            requests: std::iter::from_fn(|| self.requests.try_recv().ok()).collect(),
        }
    }
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + ACCEPT_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(ACCEPT_TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(ACCEPT_TIMEOUT)).unwrap();
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "scripted request was not received"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("scripted accept failed: {error}"),
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Request {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let read = stream.read(&mut chunk).unwrap();
        assert!(read > 0, "request ended before it was complete");
        bytes.extend_from_slice(&chunk[..read]);
        assert!(bytes.len() <= MAX_REQUEST, "request exceeds its bound");
        let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        if bytes.len() >= end + 4 + length {
            return Request {
                line: head.lines().next().unwrap_or_default().to_owned(),
                body: bytes[end + 4..end + 4 + length].to_vec(),
            };
        }
    }
}

fn respond(stream: &mut TcpStream, reply: Reply) {
    if let Some(gate) = reply.gate {
        gate.blocking_recv().unwrap();
    }
    let head = format!(
        "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
        reply.status,
        reply.body.len(),
        reply.headers
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(&reply.body).unwrap();
}
