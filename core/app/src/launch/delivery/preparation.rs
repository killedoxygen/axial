//! One optional exchange of opaque preparation data with the bundled client.
//! The child cannot select a key, issue requests or keep a listener alive.
use super::Selection;
use axial_minecraft::download::checkpoints::{Checkpoints, MAX_PREPARED, PreparedStore};
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
};

const CHANNEL: &str = "AXIAL_PREPARATION";

pub struct Exchange<'a> {
    listener: TcpListener,
    key: [u8; 20],
    ticket: String,
    store: &'a dyn PreparedStore,
    _reservation: axial_resource::PhysicalScratchPermit,
}

pub fn configure(command: &mut Command, exchange: Option<&Exchange<'_>>) {
    command.env_remove(CHANNEL);
    if let Some(exchange) = exchange {
        command.env(CHANNEL, &exchange.ticket);
    }
}

/// Keep process supervision authoritative. Exiting cancels an unclaimed ticket
/// or an incomplete transfer without retaining the profile in a detached task.
pub async fn during<T>(exchange: Option<Exchange<'_>>, process: impl Future<Output = T>) -> T {
    tokio::pin!(process);
    if let Some(exchange) = exchange {
        tokio::select! {
            result = &mut process => return result,
            _ = tokio::time::timeout(Duration::from_secs(60), exchange.transfer()) => {}
        }
    }
    process.await
}

impl<'a> Exchange<'a> {
    pub fn open(selection: &Selection, checkpoints: &'a Checkpoints) -> Option<Self> {
        let key = selection.snapshot?;
        let work = axial_resource::process_physical_work();
        if work.under_pressure() {
            return None;
        }
        let store = checkpoints.prepared()?;
        let reservation = work.try_reserve_scratch(MAX_PREPARED as u64).ok()??;
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).ok()?;
        listener.set_nonblocking(true).ok()?;
        let ticket = format!(
            "{}/{}",
            listener.local_addr().ok()?.port(),
            uuid::Uuid::new_v4().simple()
        );
        Some(Self {
            listener: TcpListener::from_std(listener).ok()?,
            key,
            ticket,
            store,
            _reservation: reservation,
        })
    }

    async fn transfer(self) -> std::io::Result<()> {
        // The JVM is starting. Queue the bounded read now, but disclose
        // nothing until the child presents its ticket.
        let snapshot = self.store.load(self.key);
        let (mut socket, _) = self.listener.accept().await?;
        drop(self.listener);
        let mut ticket = vec![0; self.ticket.len()];
        socket.read_exact(&mut ticket).await?;
        if ticket != self.ticket.as_bytes() {
            return Ok(());
        }
        let data = match snapshot {
            Some(rx) => rx.await.unwrap_or_default(),
            None => Vec::new(),
        };
        if data.len() > MAX_PREPARED {
            return Ok(());
        }
        socket.write_u32(data.len() as u32).await?;
        socket.write_all(&data).await?;
        drop(data);
        let size = socket.read_u32().await? as usize;
        if (1..=MAX_PREPARED).contains(&size) {
            let mut update = vec![0; size];
            socket.read_exact(&mut update).await?;
            self.store.publish(self.key, update);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn only_the_paired_child_can_read_or_replace_one_snapshot() {
        let temp =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let checkpoints =
            crate::install::checkpoints::fixture(&temp.path().join("cache.db")).unwrap();
        let store = checkpoints.prepared().unwrap();
        let key = [5; 20];
        store.publish(key, b"initial".to_vec());
        for case in ["wrong ticket", "oversize", "truncated", "complete"] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let work = axial_resource::process_physical_work();
            let exchange = Exchange {
                listener,
                store,
                key,
                ticket: "ticket".to_owned(),
                _reservation: work
                    .reserve_scratch(MAX_PREPARED as u64)
                    .await
                    .unwrap()
                    .unwrap(),
            };
            let (result, observed) = tokio::join!(biased; exchange.transfer(), async {
                if case == "complete" {
                    // This write follows the start of the exchange but
                    // precedes the connection. The queued read must win.
                    store.publish(key, b"later".to_vec());
                }
                let mut stream = TcpStream::connect(address).await.unwrap();
                if case == "wrong ticket" {
                    stream.write_all(b"denied").await.unwrap();
                    let mut data = Vec::new();
                    stream.read_to_end(&mut data).await.unwrap();
                    return data;
                }
                stream.write_all(b"ticket").await.unwrap();
                let mut data = vec![0; stream.read_u32().await.unwrap() as usize];
                stream.read_exact(&mut data).await.unwrap();
                match case {
                    "oversize" => stream.write_u32(u32::MAX).await.unwrap(),
                    "truncated" => stream.write_u32(500).await.unwrap(),
                    _ => {
                        stream.write_u32(3).await.unwrap();
                        stream.write_all(b"new").await.unwrap();
                    }
                }
                data
            });
            let expected: &[u8] = if case == "wrong ticket" {
                b""
            } else {
                b"initial"
            };
            assert_eq!(observed, expected);
            assert_eq!(result.is_err(), case == "truncated");
        }
        let stored = store.load(key).unwrap().await.unwrap();
        drop(checkpoints);
        assert_eq!(stored, b"new");
    }
}
