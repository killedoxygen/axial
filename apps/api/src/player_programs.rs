//! What the player's own programs show: folders and web pages.

use axial_app::resources::folders::FolderError;
#[cfg(not(windows))]
use axial_minecraft::process::leave_own_libraries_out;
use std::{ffi::OsString, io, path::PathBuf};
#[cfg(not(windows))]
use std::{
    process::{Command, Stdio},
    time::Duration,
};

/// Shows a folder in the player's file manager.
pub(crate) async fn open_folder(folder: PathBuf) -> Result<(), FolderError> {
    show(folder.into()).await.map_err(|_| FolderError::Spawn)
}

/// Shows a web page in the player's browser.
pub async fn open_link(url: String) -> io::Result<()> {
    if !url.starts_with("https://") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    show(url.into()).await
}

#[cfg(windows)]
async fn show(target: OsString) -> io::Result<()> {
    tokio::task::spawn_blocking(move || open::that_detached(target)).await?
}

#[cfg(not(windows))]
async fn show(target: OsString) -> io::Result<()> {
    hand_over(open::commands(target)).await
}

/// To the first program that takes it. Some stay until the player closes their
/// window, so one that hasn't failed after a second has taken it.
#[cfg(not(windows))]
async fn hand_over(programs: Vec<Command>) -> io::Result<()> {
    let mut failure = io::ErrorKind::NotFound.into();
    for mut program in programs {
        leave_own_libraries_out(&mut program);
        program
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match tokio::process::Command::from(program).spawn() {
            Ok(mut child) => {
                match tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
                    Ok(Ok(status)) if !status.success() => {
                        failure = io::Error::other(status.to_string());
                    }
                    _ => return Ok(()),
                }
            }
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_that_stays_open_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let closed = folder.path().join("closed");
        let shell = |script: &str| {
            let mut shell = Command::new("/bin/sh");
            shell.current_dir(folder.path()).args(["-c", script]);
            shell
        };
        let missing = || Command::new("/no/such/program");
        assert!(hand_over(vec![missing(), shell("exit 3")]).await.is_err());
        let programs = vec![missing(), shell("exit 3"), shell("sleep 3; touch closed")];
        hand_over(programs).await.unwrap();
        assert!(!closed.exists(), "it only answered when the window closed");
        tokio::time::timeout(Duration::from_secs(20), async {
            while !closed.exists() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the window stays open");
    }
}
