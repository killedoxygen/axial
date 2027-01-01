//! A second Axial with the same profile asks the open one to show its window, and ends.

use std::{
    fs,
    future::Future,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use uuid::Uuid;

/// Where the open Axial listens, and what only somebody who can read the profile knows.
const FILE: &str = ".axial-open";
/// How long one question may take.
const ANSWER: Duration = Duration::from_secs(2);

/// Answers later starts. `show` returns once the window is in front.
pub async fn listen<F>(profile: &Path, show: impl Fn() -> F) -> io::Result<()>
where
    F: Future<Output = bool>,
{
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let secret = Uuid::new_v4().simple().to_string();
    let place = format!("{} {secret}", listener.local_addr()?.port());
    axial_fs::write(&profile.join(FILE), place.as_bytes())?;
    loop {
        let (mut stream, _) = crate::accept(&listener).await;
        let mut asked = [0; 32];
        let read = timeout(ANSWER, stream.read_exact(&mut asked)).await;
        if matches!(read, Ok(Ok(_))) && asked == secret.as_bytes() && show().await {
            let _ = stream.write_all(b"1").await;
        }
    }
}

/// Whether the open Axial has shown its window.
pub(crate) fn ask(profile: &Path) -> bool {
    let answered = || {
        let place = fs::read_to_string(profile.join(FILE)).ok()?;
        let (port, secret) = place.split_once(' ')?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port.parse().ok()?));
        let mut stream = TcpStream::connect_timeout(&address, ANSWER).ok()?;
        stream.set_read_timeout(Some(ANSWER)).ok()?;
        stream.write_all(secret.as_bytes()).ok()?;
        stream.read_exact(&mut [0]).ok()
    };
    answered().is_some()
}
