//! Shows the running games on Discord. A game never waits for Discord, and
//! nothing that Discord answers reaches it.
mod activity;
mod ipc;

use activity::{Game, activity};
use axial_app::{
    instances::create::InstanceService,
    launch::session::{SessionManager, SessionPhase},
    settings::{ConfigView, SettingsStore},
};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;

/// How often to look whether Discord is there. After a restart it takes two
/// looks: one finds the old connection closed, the next one connects.
const LOOK_AGAIN: Duration = Duration::from_secs(15);

/// Discord clears the activity itself when Axial ends.
pub fn start(settings: &SettingsStore, instances: Arc<InstanceService>, sessions: SessionManager) {
    let mut settings_changes = settings.subscribe();
    let mut session_changes = sessions.subscribe_changes();
    let (publish, shown) = watch::channel(None);
    tokio::spawn(async move {
        loop {
            let next = current(&settings_changes.borrow_and_update(), &instances, &sessions);
            publish.send_if_modified(|shown| {
                let changed = *shown != next;
                *shown = next;
                changed
            });
            tokio::select! {
                changed = settings_changes.changed() => if changed.is_err() { break },
                changed = session_changes.changed() => if changed.is_err() { break },
            }
        }
    });
    tokio::spawn(run(ipc::candidates(), LOOK_AGAIN, shown));
}

fn current(
    settings: &ConfigView,
    instances: &InstanceService,
    sessions: &SessionManager,
) -> Option<Value> {
    if !settings.discord_rpc_enabled {
        return None;
    }
    let games: Vec<_> = sessions
        .snapshots()
        .into_iter()
        .filter(|session| session.phase == SessionPhase::Starting || session.process_alive)
        .filter_map(|session| {
            let record = instances.registry().get_live(&session.instance_id).ok()?;
            Some(Game {
                running: session.process_alive,
                loader: record.instance.loader_label(),
                minecraft: record.instance.minecraft_version,
                started_at_ms: session.started_at_ms,
            })
        })
        .collect();
    activity(&games)
}

/// Is connected to Discord only while there is something to show.
async fn run(paths: Vec<PathBuf>, look_again: Duration, mut shown: watch::Receiver<Option<Value>>) {
    while shown.has_changed().is_ok() && shown.wait_for(Option::is_some).await.is_ok() {
        if let Err(error) = show(&paths, look_again, &mut shown).await {
            tracing::debug!(%error, "Discord shows no activity");
            tokio::time::sleep(look_again).await;
        }
    }
}

/// Keeps Discord up to date until nothing is left to show. An activity is sent
/// again after a while, because only an answer tells that Discord is still there.
async fn show(
    paths: &[PathBuf],
    look_again: Duration,
    shown: &mut watch::Receiver<Option<Value>>,
) -> Result<(), ipc::Error> {
    let mut client = ipc::Client::connect(paths).await?;
    loop {
        let Some(activity) = shown.borrow_and_update().clone() else {
            break;
        };
        client.set_activity(&activity).await?;
        tokio::select! {
            changed = shown.changed() => if changed.is_err() { break },
            () = tokio::time::sleep(look_again) => {}
        }
    }
    client.clear_and_close().await;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use ipc::{APPLICATION_ID, OP_FRAME, OP_HANDSHAKE, read_frame, write_frame};
    use serde_json::json;
    use tokio::sync::mpsc;

    #[derive(Debug, PartialEq)]
    enum Seen {
        Connected,
        Activity(Value),
        Closed,
    }

    /// A real local Discord peer that records what each connection changes.
    /// The first `failures` connections drop their first command unanswered.
    fn listen(path: &std::path::Path, mut failures: usize) -> mpsc::UnboundedReceiver<Seen> {
        let listener = tokio::net::UnixListener::bind(path).unwrap();
        let (seen, events) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (opcode, handshake) = read_frame(&mut stream).await.unwrap();
                assert_eq!(opcode, OP_HANDSHAKE);
                assert_eq!(handshake, json!({ "v": 1, "client_id": APPLICATION_ID }));
                write_frame(&mut stream, OP_FRAME, &json!({ "evt": "READY" }))
                    .await
                    .unwrap();
                let _ = seen.send(Seen::Connected);
                let mut last = None;
                while let Ok((OP_FRAME, command)) = read_frame(&mut stream).await {
                    let activity = Some(command["args"]["activity"].clone());
                    if activity != last {
                        let _ = seen.send(Seen::Activity(command["args"]["activity"].clone()));
                        last = activity;
                    }
                    if failures > 0 {
                        failures -= 1;
                        break;
                    }
                    let reply = json!({ "nonce": command["nonce"] });
                    write_frame(&mut stream, OP_FRAME, &reply).await.unwrap();
                }
                let _ = seen.send(Seen::Closed);
            }
        });
        events
    }

    async fn expect(events: &mut mpsc::UnboundedReceiver<Seen>, expected: &[Seen]) {
        for expected in expected {
            let seen = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
            assert_eq!(seen.unwrap().as_ref(), Some(expected));
        }
    }

    fn socket() -> (tempfile::TempDir, PathBuf) {
        let directory =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let path = directory.path().join("discord-ipc-0");
        (directory, path)
    }

    fn playing() -> Value {
        json!({ "details": "Playing Minecraft" })
    }

    #[tokio::test]
    async fn absent_or_failed_discord_is_retried_and_shutdown_clears_the_activity() {
        let (_directory, path) = socket();
        let (publish, shown) = watch::channel(Some(playing()));
        let worker = tokio::spawn(run(vec![path.clone()], Duration::from_millis(5), shown));
        tokio::time::sleep(Duration::from_millis(20)).await;
        let mut events = listen(&path, 1);
        let published = [Seen::Connected, Seen::Activity(playing())];
        expect(&mut events, &published).await;
        expect(&mut events, &[Seen::Closed]).await;
        expect(&mut events, &published).await;
        drop(publish);
        worker.await.unwrap();
        expect(&mut events, &[Seen::Activity(Value::Null), Seen::Closed]).await;
    }

    #[tokio::test]
    async fn discord_is_connected_only_while_there_is_something_to_show() {
        let (_directory, path) = socket();
        let mut events = listen(&path, 0);
        let (publish, shown) = watch::channel(None);
        let worker = tokio::spawn(run(vec![path], Duration::from_millis(5), shown));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(events.try_recv().is_err());
        for _ in 0..2 {
            publish.send_replace(Some(playing()));
            expect(&mut events, &[Seen::Connected, Seen::Activity(playing())]).await;
            publish.send_replace(None);
            expect(&mut events, &[Seen::Activity(Value::Null), Seen::Closed]).await;
        }
        drop(publish);
        worker.await.unwrap();
    }
}
