//! What a running game prints.
//!
//! The game writes into two files of its own instead of into pipes. It never
//! waits for Axial then, and an Axial that starts again reads everything from
//! the beginning. The files are private and go with the session.

use super::{
    logs::{LogStream, MAX_OUTPUT_CHUNK_BYTES},
    session::SessionEntry,
};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    process::Command,
    time::{Duration, Instant},
};

const FOLDER: &str = "output";
/// Some mods print without end. What has been read goes at this size.
const MAX_FILE: u64 = 16 << 20;

pub(super) struct Output {
    /// A file that is gone or cannot be read any more costs the log, never the game.
    streams: Vec<Printed>,
    buffer: Box<[u8]>,
    /// When the game last printed something.
    last: Instant,
}

struct Printed {
    stream: LogStream,
    path: PathBuf,
    file: File,
    read: u64,
}

impl Output {
    /// Creates the files of a new session and lets `command` print into them.
    /// Without them the game starts all the same.
    pub(super) fn create(library: &Path, session: &str, command: &mut Command) -> Self {
        let folder = library.join(FOLDER);
        let _ = fs::create_dir(&folder);
        for stream in [LogStream::Stdout, LogStream::Stderr] {
            let mut options = OpenOptions::new();
            // Every write goes to the end, also after the file was emptied.
            options.append(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let target = match options.open(path(&folder, session, stream)) {
                Ok(file) => Stdio::from(file),
                Err(error) => {
                    tracing::warn!(kind = ?error.kind(), "A game starts without its log");
                    Stdio::null()
                }
            };
            match stream {
                LogStream::Stdout => command.stdout(target),
                LogStream::Stderr => command.stderr(target),
            };
        }
        Self::open(library, session)
    }

    pub(super) fn open(library: &Path, session: &str) -> Self {
        let folder = library.join(FOLDER);
        let streams = [LogStream::Stdout, LogStream::Stderr].into_iter();
        let streams = streams.filter_map(|stream| {
            let path = path(&folder, session, stream);
            // Emptying a file needs the right to write.
            let file = OpenOptions::new().read(true).write(true).open(&path);
            Some(Printed {
                stream,
                file: file.ok()?,
                path,
                read: 0,
            })
        });
        Self {
            streams: streams.collect(),
            buffer: vec![0; MAX_OUTPUT_CHUNK_BYTES].into(),
            last: Instant::now(),
        }
    }

    /// Whether nobody can see what the game prints.
    pub(super) fn is_lost(&self) -> bool {
        self.streams.is_empty()
    }

    /// How long the game has printed nothing, as far as anybody can tell.
    pub(super) fn silence(&self) -> Duration {
        if self.is_lost() {
            return Duration::ZERO;
        }
        self.last.elapsed()
    }

    /// Hands everything that the game has printed since the last time to the log.
    pub(super) async fn read(&mut self, entry: &SessionEntry) {
        let mut broken = Vec::new();
        for (index, printed) in self.streams.iter_mut().enumerate() {
            loop {
                match printed.next(&mut self.buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        self.last = Instant::now();
                        entry.output(printed.stream, Some(&self.buffer[..count]));
                    }
                    Err(error) => {
                        tracing::warn!(kind = ?error.kind(), "The output of a game cannot be read any more");
                        broken.push(index);
                        break;
                    }
                }
                // Much can be waiting after a restart.
                tokio::task::yield_now().await;
            }
        }
        for index in broken.into_iter().rev() {
            self.streams.remove(index);
        }
    }

    /// The game is over: reads what is left and removes the files.
    pub(super) async fn finish(mut self, entry: &SessionEntry) {
        self.read(entry).await;
        for stream in [LogStream::Stdout, LogStream::Stderr] {
            entry.output(stream, None);
        }
        for printed in self.streams {
            drop(printed.file);
            // The next start removes what stays.
            let _ = fs::remove_file(printed.path);
        }
    }
}

impl Printed {
    fn next(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.read += count as u64;
        if count == 0 && self.read >= MAX_FILE {
            self.file.set_len(0)?;
            self.file.rewind()?;
            self.read = 0;
        }
        Ok(count)
    }
}

fn path(folder: &Path, session: &str, stream: LogStream) -> PathBuf {
    folder.join(match stream {
        LogStream::Stdout => format!("{session}.out"),
        LogStream::Stderr => format!("{session}.err"),
    })
}

/// Removes the files of every session but these.
pub(super) fn clean(library: &Path, sessions: &[String]) {
    let entries = fs::read_dir(library.join(FOLDER)).into_iter().flatten();
    for entry in entries.flatten() {
        let path = entry.path();
        let session = path.file_stem().and_then(OsStr::to_str);
        if !sessions.iter().any(|kept| Some(kept.as_str()) == session) {
            let _ = fs::remove_file(path);
        }
    }
}
