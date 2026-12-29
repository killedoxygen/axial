//! Runs one contained tool at a time ahead of Play.

use axial_minecraft::process::{self, OwnedProcess, SpawnError};
use std::{
    io,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

/// Whether work ahead of Play has to give way.
pub(crate) type Stop = Arc<dyn Fn() -> bool + Send + Sync>;

const MAX_OUTPUT: u64 = 100 << 20;
/// Only ends a tool that hangs. A slow computer can need several minutes for a large pack.
const LIMIT: Duration = Duration::from_secs(1200);

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}

/// Works on up to four of these at a time and keeps their order.
pub(crate) fn several<T: Send, R: Send>(items: Vec<T>, work: impl Fn(T) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get().min(4));
    let items = Mutex::new(items.into_iter().enumerate());
    let next = || items.lock().unwrap_or_else(PoisonError::into_inner).next();
    let some = || -> Vec<_> {
        let mine = std::iter::from_fn(next);
        mine.map(|(i, item)| (i, work(item))).collect()
    };
    let mut done: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..cores).map(|_| scope.spawn(some)).collect();
        let done = threads.into_iter().map(|thread| thread.join());
        done.flat_map(|some| some.expect("one of several failed"))
            .collect()
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, one)| one).collect()
}

/// Ends the tool and all that it started when Axial is gone, however that happened: the pipe closes then.
const GUARD: &str = r#"exec 3<&0; { read -r _; kill -9 0; } <&3 3<&- >/dev/null 2>&1 & exec "$0" "$@" </dev/null 3<&-"#;

/// A Java that cannot outlive Axial. Windows ends the whole job by itself.
pub(super) fn java(program: &Path) -> Command {
    if cfg!(windows) {
        return process::java(program);
    }
    let mut command = process::java(Path::new("/bin/sh"));
    command.args(["-c", GUARD]).arg(program);
    command.stdin(Stdio::piped());
    command
}

/// What the tool printed. Every way out settles its whole process tree first.
pub(super) async fn run(command: Command, stop: &Stop) -> io::Result<Vec<u8>> {
    let began = Instant::now();
    let (mut process, mut output) = match OwnedProcess::spawn(command) {
        Ok(started) => started,
        Err(SpawnError::BeforeSpawn(error)) => return Err(error),
        Err(SpawnError::Unsettled(mut process, error)) => {
            process.settle().await;
            return Err(error);
        }
    };
    let _guard = output.stdin.take();
    let outcome = tokio::select! {
        outcome = async {
            let (printed, reported) = tokio::join!(collect(output.stdout), collect(output.stderr));
            let status = process.wait().await?;
            let printed = printed?;
            if status.is_some_and(|status| status.success()) {
                return Ok(printed);
            }
            // The shell found no such program, so the tool never said anything.
            if status.is_some_and(|status| matches!(status.code(), Some(126 | 127))) {
                return Err(io::ErrorKind::NotFound.into());
            }
            // The VM splits its own reports over both.
            let report = [reported.unwrap_or_default(), printed].join(&b'\n');
            tracing::info!(
                code = status.and_then(|status| status.code()),
                reason = reason(&String::from_utf8_lossy(&report)),
                "A preparation tool failed"
            );
            Err(io::Error::other("a preparation tool refused"))
        } => outcome,
        () = async {
            while !stop() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        } => Err(io::ErrorKind::Interrupted.into()),
        () = tokio::time::sleep(LIMIT) => Err(io::ErrorKind::TimedOut.into()),
    };
    process.settle().await;
    tracing::debug!(
        elapsed_ms = began.elapsed().as_millis() as u64,
        done = outcome.is_ok(),
        "A preparation tool ended"
    );
    outcome
}

/// Whether the tool itself said no. Anything else can go better the next time.
pub(super) fn is_verdict(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Other
}

async fn collect(mut pipe: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    (&mut pipe).take(MAX_OUTPUT).read_to_end(&mut kept).await?;
    // A tool must not block on a pipe that nobody reads.
    tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await?;
    Ok(kept)
}

/// The code of a refusal with the failure behind it, the type of an unexpected failure, or what
/// the VM says about its own. The rest of a report can name private folders.
pub(super) fn reason(report: &str) -> String {
    // The VM names the missing file first.
    const MISSING: &str = "CDS dump aborted";
    let words = |text| str::split(text, |c: char| !c.is_ascii_alphanumeric() && c != '_');
    let code = words(report).find(|word| {
        word.len() > 5
            && word.contains('_')
            && word.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
    });
    // The log before it can show failures that nobody minded.
    let last = report
        .rfind("Exception in thread")
        .map_or(0, |at| at + "Exception ".len());
    let failure =
        |word: &&str| word.ends_with("Exception") || word.len() > 5 && word.ends_with("Error");
    let refusal = code.map(|code| {
        let behind = report.split_once(code).map_or("", |(_, behind)| behind);
        let cause = words(behind).find(failure);
        cause.map_or(code.into(), |cause| format!("{code} {cause}"))
    });
    refusal
        .or_else(|| vm_reason(report))
        .or_else(|| report.contains(MISSING).then(|| MISSING.into()))
        .or_else(|| words(&report[last..]).find(failure).map(str::to_owned))
        .unwrap_or_else(|| "UNKNOWN".into())
}

/// The VM tells the reason on the line after it announced an error. A path ends what is safe to keep.
fn vm_reason(report: &str) -> Option<String> {
    let mut lines = report.lines();
    lines.find(|line| {
        line.starts_with("An error has occurred") || line.starts_with("Error occurred")
    })?;
    let safe = lines
        .next()?
        .split_whitespace()
        .take_while(|word| !word.contains(['/', '\\', ':', '\'', '"', '=']))
        .collect::<Vec<_>>()
        .join(" ");
    (!safe.is_empty()).then_some(safe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_names_no_folder() {
        for (report, expected) in [
            (
                "java.lang.IllegalStateException: /home/name",
                "IllegalStateException",
            ),
            (
                "[WARN] java.lang.ClassNotFoundException: a.Mod\nException in thread \"main\" java.lang.IllegalStateException\n",
                "IllegalStateException",
            ),
            ("Error: UNBOUND_SOURCE a mod.jar", "UNBOUND_SOURCE"),
            (
                "INVALID_INPUT (NullPointerException)",
                "INVALID_INPUT NullPointerException",
            ),
            (
                "An error has occurred while processing class list file C:\\name\\classes.lst 9:1.\n\
                 AppCDS custom class loaders not supported on this platform\n",
                "AppCDS custom class loaders not supported on this platform",
            ),
            (
                "Error occurred during initialization of VM\n\
                 Unable to create shared archive file C:\\First Last\\image: (error = 3).\n",
                "Unable to create shared archive file",
            ),
            (
                "Error occurred during initialization of VM\n/home/name\n",
                "UNKNOWN",
            ),
            (
                "Error occurred during initialization of VM\n\n\
                 os::stat error 2 (ENOENT). CDS dump aborted (path was \"/home/name/a%20b.jar\").\n",
                "CDS dump aborted",
            ),
            ("Could not open /home/name", "UNKNOWN"),
        ] {
            assert_eq!(reason(report), expected);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_tool_ends_with_its_owner() {
        let mut command = java(Path::new("/bin/sh"));
        command.args(["-c", "sleep 120 & echo \"$1\"; wait", "tool", "a \"b\" $c"]);
        let Ok((mut process, mut output)) = OwnedProcess::spawn(command) else {
            panic!("fixture spawn");
        };
        let group = i32::try_from(process.pid().unwrap()).unwrap();
        let mut printed = [0; 9];
        output.stdout.read_exact(&mut printed).await.unwrap();
        assert_eq!(&printed, b"a \"b\" $c\n");
        // What the system does with everything that belonged to Axial.
        drop(output.stdin.take());
        let status = process.wait().await.unwrap().unwrap();
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9)
        );
        while unsafe { libc::kill(-group, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_missing_tool_is_no_verdict() {
        let stop: Stop = Arc::new(|| false);
        let error = run(java(Path::new("/missing")), &stop).await.unwrap_err();
        assert!(!is_verdict(&error));
        let mut failing = java(Path::new("/bin/sh"));
        failing.args(["-c", "exit 1"]);
        assert!(is_verdict(&run(failing, &stop).await.unwrap_err()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_stopped_tool_leaves_no_process() {
        let folder = tempfile::tempdir().unwrap();
        let started = folder.path().join("started");
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "echo $$ > \"$0.new\" && mv \"$0.new\" \"$0\"; sleep 120 & wait",
            ])
            .arg(&started);
        let file = started.clone();
        let stop: Stop = Arc::new(move || file.exists());
        let error = run(command, &stop).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let id: i32 = std::fs::read_to_string(started)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(-id, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }
}
