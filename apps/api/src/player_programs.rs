//! What the player's own programs show: folders and web pages.

use axial_app::resources::folders::{AdmittedFolder, FolderError, FolderOpener, FolderProcess};
use axial_minecraft::process::leave_own_libraries_out;
use std::{
    io,
    process::{Child, Command, Stdio},
};

pub struct PlatformFolderOpener;

impl FolderOpener for PlatformFolderOpener {
    fn spawn(&self, folder: &AdmittedFolder) -> Result<Box<dyn FolderProcess>, FolderError> {
        let path = folder.checked_path()?;
        let mut command = Command::new(if cfg!(target_os = "windows") {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else {
            "xdg-open"
        });
        // The absolute projection is one argument. No shell or user-authored
        // executable, switches, URL, or path participates in this command.
        command
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        leave_own_libraries_out(&mut command);
        command
            .spawn()
            .map(|child| Box::new(PlatformFolderProcess(child)) as Box<dyn FolderProcess>)
            .map_err(|_| FolderError::Spawn)
    }
}

struct PlatformFolderProcess(Child);

impl FolderProcess for PlatformFolderProcess {
    fn try_wait(&mut self) -> io::Result<bool> {
        self.0.try_wait().map(|status| status.is_some())
    }

    fn terminate(&mut self) -> io::Result<()> {
        if self.0.try_wait()?.is_some() {
            return Ok(());
        }
        self.0.kill()
    }
}

/// Shows a web page in the player's browser.
pub async fn open_link(url: String) -> io::Result<()> {
    if !url.starts_with("https://") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(move || open::that_detached(url)).await?
    }
    #[cfg(not(windows))]
    {
        let failing = std::time::Duration::from_secs(1);
        let mut failure = io::ErrorKind::NotFound.into();
        for mut command in open::commands(url) {
            leave_own_libraries_out(&mut command);
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match tokio::process::Command::from(command).spawn() {
                // Some of these programs stay for as long as the browser is open.
                Ok(mut child) => match tokio::time::timeout(failing, child.wait()).await {
                    Ok(Ok(status)) if !status.success() => {
                        failure = io::Error::other(status.to_string());
                    }
                    _ => return Ok(()),
                },
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }
}
