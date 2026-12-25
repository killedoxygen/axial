//! Shared test composition: production owners over an isolated root, and a
//! scripted loopback HTTP server. No test doubles of application owners.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use crate::{
    instances::{
        create::InstanceService,
        directory::{InstanceDirectories, Registry},
    },
    library::{LibraryId, LibraryLifecycle, LibraryOpenOutcome},
    storage::{MetadataStore, Migration, SCHEMA, StorageLimits},
    tasks::{Exclusions, TaskOwner},
};

/// A library, metadata store, instance directories and task owner over one
/// temporary root created under the canonicalized temporary parent.
pub(crate) struct Fixture {
    pub root: tempfile::TempDir,
    pub library: LibraryLifecycle,
    pub storage: Arc<MetadataStore>,
    pub directories: InstanceDirectories,
    pub tasks: TaskOwner,
}

pub(crate) struct Builder {
    tasks: usize,
    schema: &'static [Migration],
    memory: bool,
    limits: StorageLimits,
    prefix: &'static str,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        Self::builder().build()
    }

    pub(crate) fn builder() -> Builder {
        Builder {
            tasks: 16,
            schema: SCHEMA,
            memory: false,
            limits: StorageLimits::default(),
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
    /// Whole-budget fixtures choose their own capacity so unrelated waiters
    /// cannot consume it.
    #[cfg(windows)]
    pub(crate) fn tasks(mut self, capacity: usize) -> Self {
        self.tasks = capacity;
        self
    }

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

    /// Opens the owners over an existing root, as a restarted application does.
    /// The previous owners must be dropped first.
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
        let library = match LibraryLifecycle::open_with_id(root, id) {
            LibraryOpenOutcome::Ready(library) => library,
            other => panic!("isolated test library did not open: {other:?}"),
        };
        let storage = if self.memory {
            MetadataStore::in_memory_with_limits(self.limits)
        } else {
            MetadataStore::open_with_limits(root.join("metadata.sqlite"), self.limits)
        };
        let storage = Arc::new(storage.unwrap());
        storage.migrate(self.schema).unwrap();
        let directories = InstanceDirectories::new(
            Registry::new(storage.clone()),
            library.clone(),
            Exclusions::new(),
        );
        (
            library,
            storage,
            directories,
            TaskOwner::new(self.tasks).unwrap(),
        )
    }
}

const MAX_REQUEST: usize = 2 * 1024 * 1024;
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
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
        }
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push_str(&format!("{name}: {value}\r\n"));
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

/// Answers one connection per scripted reply, in order, on its own thread so
/// paused or blocked test runtimes cannot stall it. Every request is captured.
pub(crate) struct Server {
    pub origin: String,
    thread: JoinHandle<Served>,
}

pub(crate) struct Served {
    pub requests: Vec<Request>,
}

impl Server {
    pub(crate) fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let mut stream = accept(&listener);
                requests.push(read_request(&mut stream));
                respond(&mut stream, reply);
            }
            Served { requests }
        });
        Self { origin, thread }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    pub(crate) fn origins(&self) -> crate::network::OriginPolicy {
        crate::network::OriginPolicy::loopback_for_tests([&self.origin], 0).unwrap()
    }

    /// Joins the server once every scripted reply was served. Call it after the
    /// client finished: it blocks the calling thread.
    pub(crate) fn finish(self) -> Served {
        self.thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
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
    let head = format!(
        "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n",
        reply.status,
        reply.body.len(),
        reply.headers
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(&reply.body).unwrap();
}
