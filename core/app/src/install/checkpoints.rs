//! A bounded, profile-local download cache. The writer groups small assets
//! into transactions and drops optional writes when it cannot keep up.
use axial_minecraft::download::checkpoints::{
    Artifact, BLOCK, CheckpointStore, Checkpoints, MAX_PREPARED, PreparedStore,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
};
use tokio::sync::oneshot;

pub fn open(
    profile: &crate::profile::Profile,
    library: crate::library::LibraryLifecycle,
) -> Checkpoints {
    Store::open(&profile.root().join("downloads.sqlite"), move || {
        library
            .admit_application_root()
            .ok()?
            .directory()
            .ok()?
            .available_bytes()
    })
    .map(Checkpoints::new)
    .unwrap_or_default()
}

enum Command {
    Load([u8; 20], oneshot::Sender<Vec<u8>>),
    Publish([u8; 20], Vec<u8>),
    Read(Artifact, u64, oneshot::Sender<Vec<u8>>),
    Save(Artifact, u64, Vec<u8>),
}

/// A negative hint avoids a database round trip for every missing asset on
/// clean installs. False positives only cost a normal verified lookup.
struct Index {
    words: Box<[AtomicU64]>,
    ready: AtomicBool,
}

impl Index {
    fn insert(&self, key: &[u8; 20]) {
        let (word, bit) = self.position(key);
        word.fetch_or(bit, Relaxed);
    }

    fn position(&self, key: &[u8; 20]) -> (&AtomicU64, u64) {
        let slot = u16::from_be_bytes([key[0], key[1]]) as usize;
        (&self.words[slot % self.words.len()], 1 << (key[2] % 64))
    }

    fn missing(&self, key: &[u8; 20]) -> bool {
        let (word, bit) = self.position(key);
        self.ready.load(std::sync::atomic::Ordering::Acquire) && word.load(Relaxed) & bit == 0
    }
}

struct Store {
    worker: Mutex<Option<(SyncSender<Command>, JoinHandle<()>)>>,
    index: Arc<Index>,
}

impl Store {
    fn open(path: &Path, available: impl Fn() -> Option<u64> + Send + 'static) -> Option<Self> {
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .ok()?;
        db.busy_timeout(std::time::Duration::ZERO).ok()?;
        db.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
            .ok()?;
        db.pragma_update(None, "trusted_schema", false).ok()?;
        const ID: i64 = 0x41584432;
        let id: i64 = db
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .ok()?;
        if id == 0 {
            let tx = db.transaction().ok()?;
            if tx
                .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                    row.get::<_, i64>(0)
                })
                .ok()?
                != 0
            {
                return None;
            }
            tx.execute_batch(
                "CREATE TABLE blocks (
                id INTEGER PRIMARY KEY, digest BLOB NOT NULL, size INTEGER NOT NULL,
                offset INTEGER NOT NULL, checksum BLOB NOT NULL, data BLOB NOT NULL,
                UNIQUE (digest,size,offset), CHECK(length(data) BETWEEN 1 AND 262144)) STRICT;",
            )
            .ok()?;
            tx.execute_batch(
                "CREATE TABLE prepared (
                id INTEGER PRIMARY KEY, client BLOB NOT NULL UNIQUE,
                checksum BLOB NOT NULL, data BLOB NOT NULL) STRICT;",
            )
            .ok()?;
            tx.pragma_update(None, "application_id", ID).ok()?;
            tx.commit().ok()?;
        } else if id != ID {
            return None;
        }
        let page_size: u64 = db
            .pragma_query_value(None, "page_size", |r| r.get(0))
            .ok()?;
        let limit = (384_u64 << 20).checked_div(page_size)?;
        let pages: u64 = db
            .pragma_update_and_check(None, "max_page_count", limit, |r| r.get(0))
            .ok()?;
        if pages > limit {
            return None;
        }
        db.pragma_update(None, "synchronous", "NORMAL").ok()?;
        db.pragma_update(None, "cache_size", -2048).ok()?;
        let (sender, receiver) = mpsc::sync_channel(32);
        let index = Arc::new(Index {
            words: (0..4096).map(|_| AtomicU64::new(0)).collect(),
            ready: AtomicBool::new(id == 0),
        });
        let hints = Arc::clone(&index);
        let join = std::thread::Builder::new()
            .name("download-cache".into())
            .spawn(move || {
                let _ = serve(db, receiver, limit, hints, available);
            })
            .ok()?;
        Some(Self {
            worker: Mutex::new(Some((sender, join))),
            index,
        })
    }

    fn send(&self, command: Command) -> Option<()> {
        self.worker.lock().ok()?.as_ref()?.0.try_send(command).ok()
    }
}

impl PreparedStore for Store {
    fn load(&self, client: [u8; 20]) -> Option<oneshot::Receiver<Vec<u8>>> {
        let (tx, rx) = oneshot::channel();
        self.send(Command::Load(client, tx))?;
        Some(rx)
    }

    fn publish(&self, client: [u8; 20], bytes: Vec<u8>) {
        if (1..=MAX_PREPARED).contains(&bytes.len()) {
            let _ = self.send(Command::Publish(client, bytes));
        }
    }
}

impl CheckpointStore for Store {
    fn has_progress(&self, artifact: Artifact) -> bool {
        let (word, bit) = self.index.position(&artifact.sha1);
        word.load(Relaxed) & bit != 0
    }

    fn prepared(&self) -> Option<&dyn PreparedStore> {
        Some(self)
    }

    fn request(&self, artifact: Artifact, offset: u64) -> Option<oneshot::Receiver<Vec<u8>>> {
        let (tx, rx) = oneshot::channel();
        if self.index.missing(&artifact.sha1) {
            return None;
        }
        self.send(Command::Read(artifact, offset, tx))?;
        Some(rx)
    }

    fn save(&self, artifact: Artifact, offset: u64, bytes: &[u8]) {
        // Preserve progress on large transfers. Avoid duplicating tiny
        // complete files when local storage is already struggling.
        if artifact.size <= BLOCK as u64 && axial_resource::process_physical_work().storage_slow() {
            return;
        }
        if bytes.len() <= BLOCK {
            self.index.insert(&artifact.sha1);
            let _ = self.send(Command::Save(artifact, offset, bytes.to_vec()));
        }
    }

    fn close(&self) {
        if let Some((sender, join)) = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            drop(sender);
            let _ = join.join();
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.close();
    }
}

fn serve(
    mut db: Connection,
    commands: Receiver<Command>,
    limit: u64,
    hints: Arc<Index>,
    available: impl Fn() -> Option<u64>,
) -> rusqlite::Result<()> {
    // Drop optional writes first. Leave room for the rest of the install and WAL.
    let mut next = std::time::Instant::now();
    let mut writable = false;
    let mut can_write = || {
        if std::time::Instant::now() >= next {
            writable = available()
                .is_some_and(|free| axial_minecraft::download::has_install_space(free, 512 << 20));
            next = std::time::Instant::now() + std::time::Duration::from_millis(500);
        }
        writable
    };
    let mut initialize = !hints.ready.load(Relaxed);
    while let Ok(first) = commands.recv() {
        if initialize && matches!(first, Command::Read(..)) {
            let mut query = db.prepare(
                "SELECT digest FROM blocks WHERE offset=0 AND length(digest)=20 LIMIT 32769",
            )?;
            let mut count = 0;
            for key in query.query_map([], |r| r.get::<_, [u8; 20]>(0))? {
                hints.insert(&key?);
                count += 1;
            }
            hints
                .ready
                .store(count <= 32768, std::sync::atomic::Ordering::Release);
            initialize = false;
        }
        let mut batch = Vec::new();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(12);
        let mut next = Some(first);
        let mut pending = 0;
        while let Some(command) = next {
            match command {
                Command::Load(client, reply) => {
                    let record = db
                        .query_row(
                            "SELECT data,checksum FROM prepared WHERE client=?1
                        AND length(data) BETWEEN 1 AND ?2 AND length(checksum)=32",
                            params![client, MAX_PREPARED],
                            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
                        )
                        .optional()?;
                    if let Some((bytes, checksum)) = record
                        && Sha256::digest(&bytes)[..] == checksum
                    {
                        let _ = reply.send(bytes);
                    }
                }
                Command::Publish(client, bytes) => {
                    if !can_write() {
                        break;
                    }
                    let tx = db.transaction()?;
                    tx.execute(
                        "INSERT OR REPLACE INTO prepared(client,checksum,data) VALUES (?1,?2,?3)",
                        params![client, &Sha256::digest(&bytes)[..], bytes],
                    )?;
                    tx.execute("DELETE FROM prepared WHERE id NOT IN (SELECT id FROM prepared ORDER BY id DESC LIMIT 4)", [])?;
                    tx.commit()?;
                    break;
                }
                Command::Read(key, offset, reply) => {
                    let bytes = db.prepare_cached("SELECT data,checksum FROM blocks
                        WHERE digest=?1 AND size=?2 AND offset=?3 AND length(data)<=?4 AND length(checksum)=32")?
                        .query_row(params![key.sha1, key.size, offset, BLOCK], |r| {
                            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
                        }).optional()?;
                    if let Some((bytes, checksum)) = bytes
                        && Sha256::digest(&bytes)[..] == checksum
                    {
                        let _ = reply.send(bytes);
                    }
                }
                Command::Save(key, offset, bytes) => {
                    pending += bytes.len();
                    batch.push((key, offset, bytes));
                }
            }
            if batch.len() >= 128 || pending >= 2 << 20 || std::time::Instant::now() >= until {
                break;
            }
            next = commands
                .recv_timeout(until.saturating_duration_since(std::time::Instant::now()))
                .ok();
        }
        if batch.is_empty() || !can_write() {
            continue;
        }
        let writing = std::time::Instant::now();
        let tx = db.transaction()?;
        let used: u64 = tx.query_row(
            "SELECT page_count-freelist_count FROM pragma_page_count,pragma_freelist_count",
            [],
            |r| r.get(0),
        )?;
        if used > limit * 9 / 10 {
            tx.execute(
                "DELETE FROM blocks WHERE id IN (SELECT id FROM blocks ORDER BY id LIMIT 256)",
                [],
            )?;
        }
        {
            let mut save = tx.prepare_cached("INSERT OR REPLACE INTO blocks(digest,size,offset,checksum,data) VALUES (?1,?2,?3,?4,?5)")?;
            for (key, offset, bytes) in batch {
                save.execute(params![
                    key.sha1,
                    key.size,
                    offset,
                    &Sha256::digest(&bytes)[..],
                    bytes
                ])?;
            }
        }
        tx.commit()?;
        axial_resource::process_physical_work().observe_io(pending as u64, writing.elapsed());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn open_fixture(profile: &crate::profile::Profile) -> Checkpoints {
    Checkpoints::new(
        Store::open(&profile.root().join("downloads.sqlite"), || Some(u64::MAX)).unwrap(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axial_minecraft::http::{Expected, loopback_client};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn a_low_volume_keeps_checkpoint_reads_but_sheds_new_writes() {
        let temp =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let path = temp.path().join("downloads.sqlite");
        let store = Store::open(&path, || Some(u64::MAX)).unwrap();
        store.publish([1; 20], vec![7; 10]);
        store.close();
        let store = Store::open(&path, || Some(0)).unwrap();
        store.publish([2; 20], vec![9; 10]);
        store.save(
            Artifact {
                sha1: [3; 20],
                size: 12,
            },
            0,
            &[9; 12],
        );
        let old = store.load([1; 20]).unwrap().await;
        let new = store.load([2; 20]).unwrap().await;
        store.close();
        let blocks: i64 = Connection::open(path)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM blocks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(old.unwrap(), vec![7; 10]);
        assert!(new.is_err());
        assert_eq!(blocks, 0);
    }

    #[tokio::test]
    async fn snapshots_are_disposable_and_isolated_by_client() {
        let temp =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let db = temp.path().join("downloads.sqlite");
        let store = Store::open(&db, || Some(u64::MAX)).unwrap();
        for key in 0..5 {
            store.publish([key; 20], vec![key; 37]);
        }
        store.close();
        Connection::open(&db)
            .unwrap()
            .execute(
                "UPDATE prepared SET checksum=zeroblob(32) WHERE client=?1",
                [[3_u8; 20]],
            )
            .unwrap();
        let reopened = Store::open(&db, || Some(u64::MAX)).unwrap();
        let mut results = Vec::new();
        for key in 0..5 {
            results.push(reopened.load([key; 20]).unwrap().await.ok());
        }
        reopened.close();
        assert_eq!(
            results,
            [
                None,
                Some(vec![1; 37]),
                Some(vec![2; 37]),
                None,
                Some(vec![4; 37])
            ]
        );
    }

    #[tokio::test]
    async fn restart_fetches_only_the_missing_suffix_and_reauthenticates_complete_hits() {
        let temp =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let db = temp.path().join("downloads.sqlite");
        let body = [vec![b'a'; BLOCK], b"end".to_vec()].concat();
        let size = body.len() as u64;
        let sha1 = sha1::Sha1::digest(&body).into();
        let expected = Expected {
            size: Some(size),
            sha1: Some(sha1),
        };
        let open = || Checkpoints::new(Store::open(&db, || Some(u64::MAX)).unwrap());
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", server.local_addr().unwrap());
        let worker = tokio::spawn(async move {
            let mut requests = Vec::new();
            for suffix in [false, true] {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut buf = vec![0; 4096];
                let len = socket.read(&mut buf).await.unwrap();
                requests.push(String::from_utf8_lossy(&buf[..len]).to_ascii_lowercase());
                if suffix {
                    socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 262144-262146/262147\r\nContent-Length: 3\r\nConnection: close\r\n\r\nend").await.unwrap();
                } else {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 262147\r\nConnection: close\r\n\r\n").await.unwrap();
                    socket.write_all(&vec![b'a'; BLOCK]).await.unwrap();
                }
            }
            requests
        });
        let interrupted = open().fetch(loopback_client(), &url, size, expected).await;
        let resumed = open().fetch(loopback_client(), &url, size, expected).await;
        let requests = worker.await.unwrap();
        let hit = open().fetch(loopback_client(), &url, size, expected).await;
        let corrupt = Store::open(&db, || Some(u64::MAX)).unwrap();
        corrupt.save(Artifact { sha1, size }, 0, &vec![b'z'; BLOCK]);
        corrupt.close();
        let untrusted = open().fetch(loopback_client(), &url, size, expected).await;
        assert!(interrupted.is_err());
        assert!(requests[1].contains("range: bytes=262144-"));
        let resumed = resumed.unwrap();
        let hit = hit.unwrap();
        assert_eq!(resumed.transferred, 3);
        assert_eq!(hit.transferred, 0);
        assert_eq!(resumed.bytes, body);
        assert_eq!(hit.bytes, body);
        assert!(untrusted.is_err());
    }
}
