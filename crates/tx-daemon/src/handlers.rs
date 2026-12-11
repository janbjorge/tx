use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast};
use tx_app::{EventsAfter, LogDetail, OsFileStore, Store, handle};
use tx_domain::protocol::{Request, Response, StreamFrame};
use tx_store_sqlite::SqliteStore;

pub(crate) struct DaemonState {
    pub(crate) root: PathBuf,
    pub(crate) store: SqliteStore,
    /// The newest event sequence number sent to subscribers.
    pub(crate) sent_seq: u64,
    pub(crate) shutting_down: bool,
}

impl DaemonState {
    pub(crate) fn open(root: PathBuf, store: SqliteStore) -> Result<Self, String> {
        let sent_seq = stored_seq(&store)?;
        Ok(Self {
            root,
            store,
            sent_seq,
            shutting_down: false,
        })
    }
}

fn stored_seq(store: &SqliteStore) -> Result<u64, String> {
    let snapshot = Store::load_snapshot(store, LogDetail::Summary)?;
    Ok(snapshot.map_or(0, |loaded| loaded.state_seq))
}

/// Send each stored event after `sent_seq` to the subscribers. Every `tx`
/// process writes its events to the store, so the daemon reads them there.
pub(crate) fn publish_stored_events(
    daemon: &mut DaemonState,
    tx_events: &broadcast::Sender<StreamFrame>,
) {
    match Store::events_after(&daemon.store, daemon.sent_seq) {
        Ok(EventsAfter::Events(events)) => {
            for (seq, event) in events {
                let _ = tx_events.send(StreamFrame::Event { seq, event });
                daemon.sent_seq = seq;
            }
        }
        Ok(EventsAfter::Gap) => {
            let Ok(seq) = stored_seq(&daemon.store) else {
                return;
            };
            let missed = seq.saturating_sub(daemon.sent_seq);
            let _ = tx_events.send(StreamFrame::EventsLost { missed });
            daemon.sent_seq = seq;
        }
        Err(_) => {}
    }
}

pub(crate) async fn dispatch(
    state: &Arc<Mutex<DaemonState>>,
    tx_events: &broadcast::Sender<StreamFrame>,
    req: Request,
) -> (Response, bool) {
    let should_shutdown = matches!(req, Request::Shutdown);
    let mut daemon = state.lock().await;
    if should_shutdown {
        return (Response::ok("daemon stopped\n"), true);
    }
    if daemon.shutting_down {
        return (Response::err(3, "daemon is shutting down\n"), false);
    }
    let resp = match OsFileStore::new(&daemon.root) {
        Ok(files) => match handle(files, &mut daemon.store, req) {
            Ok(handled) => handled.response,
            Err(err) => Response::err(3, format!("{err}\n")),
        },
        Err(err) => Response::err(3, format!("{err}\n")),
    };
    // Publish while holding the mutex so frames arrive in strict seq order.
    publish_stored_events(&mut daemon, tx_events);
    (resp, false)
}
