//! Runs one contained tool at a time ahead of Play.

use super::delivery::enrollment::Stop;
use axial_minecraft::process::{OwnedProcess, SpawnError};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

const MAX_OUTPUT: u64 = 100 << 20;

pub(super) fn java(program: &Path) -> Command {
    let mut command = Command::new(program);
    for key in super::jvm::ENVIRONMENT {
        command.env_remove(key);
    }
    command
}

/// What the tool printed. Every way out settles its whole process tree first.
pub(super) async fn run(command: Command, limit: Duration, stop: &Stop) -> io::Result<Vec<u8>> {
    let began = Instant::now();
    let (mut process, output) = match OwnedProcess::spawn(command) {
        Ok(started) => started,
        Err(SpawnError::BeforeSpawn(error)) => return Err(error),
        Err(SpawnError::Unsettled(mut process, _, error)) => {
            process.settle().await;
            return Err(error);
        }
    };
    let outcome = tokio::select! {
        outcome = async {
            let (printed, reported) = tokio::join!(collect(output.stdout), collect(output.stderr));
            let status = process.wait().await?;
            let printed = printed?;
            if status.success() {
                return Ok(printed);
            }
            let reported = reported.unwrap_or_default();
            tracing::debug!(
                code = status.code(),
                reason = reason(&String::from_utf8_lossy(&reported)),
                "A preparation tool failed"
            );
            Err(io::Error::other("a preparation tool refused"))
        } => outcome,
        () = async {
            while !stop() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        } => Err(io::ErrorKind::Interrupted.into()),
        () = tokio::time::sleep(limit) => Err(io::ErrorKind::TimedOut.into()),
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

/// The code of a refusal, or the type of an unexpected failure. The rest of a report can name private folders.
pub(super) fn reason(report: &str) -> String {
    let mut words = report.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let code = words.clone().find(|word| {
        word.len() > 5
            && word.contains('_')
            && word.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
    });
    let failure = |word: &&str| word.ends_with("Exception") || word.ends_with("Error");
    code.or_else(|| words.find(failure))
        .unwrap_or("UNKNOWN")
        .to_owned()
}
