use crate::framing::encode_frame;
use crate::handlers::{DaemonState, dispatch};
use crate::socket::{bind_daemon_listener, db_path_for_root, socket_path_for_root};
use crate::storage::{SqliteStore, StorageWriter};
use anyhow::{Result, anyhow};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc};
use tx_app::{OsFileStore, Workspace};
use tx_domain::protocol::{Request, Response, StreamFrame};

const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 512;

struct ShutdownReply {
    write_half: tokio::net::unix::OwnedWriteHalf,
    response: Response,
}

async fn write_response(
    write_half: &mut tokio::net::unix::OwnedWriteHalf,
    resp: &Response,
) -> Result<()> {
    let bytes = encode_frame(resp)?;
    write_half.write_all(&bytes).await?;
    write_half.flush().await?;
    Ok(())
}

#[cfg(unix)]
async fn wait_for_termination_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    // Keep a SIGHUP handler registered so closing a launching terminal does not stop the daemon.
    let _sighup = signal(SignalKind::hangup()).ok();
    let mut sigterm = signal(SignalKind::terminate()).ok();
    let mut sigint = signal(SignalKind::interrupt()).ok();

    match (&mut sigterm, &mut sigint) {
        (Some(term), Some(interrupt)) => {
            tokio::select! {
                _ = term.recv() => {}
                _ = interrupt.recv() => {}
            }
        }
        (Some(term), None) => {
            let _ = term.recv().await;
        }
        (None, Some(interrupt)) => {
            let _ = interrupt.recv().await;
        }
        (None, None) => std::future::pending::<()>().await,
    }
}

#[cfg(not(unix))]
async fn wait_for_termination_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

pub async fn run_daemon(root: PathBuf) -> Result<()> {
    run_daemon_with_options(
        root,
        wait_for_termination_signal(),
        DEFAULT_EVENT_CHANNEL_CAPACITY,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn run_daemon_with_signal<Sig>(root: PathBuf, shutdown_signal: Sig) -> Result<()>
where
    Sig: std::future::Future<Output = ()>,
{
    run_daemon_with_options(root, shutdown_signal, DEFAULT_EVENT_CHANNEL_CAPACITY).await
}

async fn run_daemon_with_options<Sig>(
    root: PathBuf,
    shutdown_signal: Sig,
    event_capacity: usize,
) -> Result<()>
where
    Sig: std::future::Future<Output = ()>,
{
    let sock_path = socket_path_for_root(&root)?;
    let db_path = db_path_for_root(&root)?;
    let store = OsFileStore::new(&root).map_err(|err| anyhow!(err))?;
    let mut ws = Workspace::new(store);

    let sqlite = SqliteStore::open(&db_path)?;
    if let Some(snapshot) = sqlite.load_snapshot()? {
        ws.restore_snapshot(snapshot);
    }
    let client_sessions = sqlite.load_client_sessions()?;
    let writer = Arc::new(StorageWriter::spawn(sqlite));

    let state = Arc::new(Mutex::new(DaemonState {
        workspace: ws,
        client_sessions,
    }));
    let (tx_events, _) = broadcast::channel::<StreamFrame>(event_capacity.max(1));
    let (shutdown_tx, mut shutdown_rx) = mpsc::unbounded_channel::<ShutdownReply>();

    let Some(listener) = bind_daemon_listener(&sock_path).await? else {
        return Ok(());
    };

    tokio::pin!(shutdown_signal);

    let first_shutdown = loop {
        tokio::select! {
            reply = shutdown_rx.recv() => {
                break reply;
            }
            () = &mut shutdown_signal => {
                break None;
            }
            res = listener.accept() => {
                let Ok((stream, _)) = res else { continue };
                let state = Arc::clone(&state);
                let writer = Arc::clone(&writer);
                let tx_events = tx_events.clone();
                let shutdown_tx = shutdown_tx.clone();
                tokio::spawn(async move {
                    let _ = handle_client(stream, state, writer, tx_events, shutdown_tx).await;
                });
            }
        }
    };

    // Unlink socket and flush SQLite before replying so clients see clean state on return.
    drop(listener);
    let _ = fs::remove_file(&sock_path);
    writer.flush();
    shutdown_rx.close();

    if let Some(mut reply) = first_shutdown {
        let _ = write_response(&mut reply.write_half, &reply.response).await;
    }
    while let Ok(mut extra) = shutdown_rx.try_recv() {
        let _ = write_response(&mut extra.write_half, &extra.response).await;
    }
    Ok(())
}

async fn handle_client(
    stream: UnixStream,
    state: Arc<Mutex<DaemonState>>,
    writer: Arc<StorageWriter>,
    tx_events: broadcast::Sender<StreamFrame>,
    shutdown_tx: mpsc::UnboundedSender<ShutdownReply>,
) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    if reader.read_line(&mut line).await? == 0 {
        return Ok(());
    }

    let req: Request = match serde_json::from_str(&line) {
        Ok(parsed) => parsed,
        Err(err) => {
            let resp = Response::err(3, format!("invalid protocol request: {err}\n"));
            write_response(&mut write_half, &resp).await?;
            return Ok(());
        }
    };

    if matches!(req, Request::Subscribe) {
        // Attach receiver and read state_seq under the same lock so seq order has no gap.
        let (rx, initial_seq) = {
            let daemon = state.lock().await;
            (tx_events.subscribe(), daemon.workspace.state_seq())
        };
        drop(tx_events);
        stream_events(initial_seq, rx, write_half).await;
        return Ok(());
    }

    let (resp, should_shutdown) = dispatch(&state, &writer, &tx_events, req).await;

    if should_shutdown {
        // Hand the reply stream to run_daemon; Err means shutdown already finished cleanup.
        let reply = ShutdownReply {
            write_half,
            response: resp,
        };
        if let Err(mpsc::error::SendError(mut pending)) = shutdown_tx.send(reply) {
            write_response(&mut pending.write_half, &pending.response).await?;
        }
        return Ok(());
    }

    write_response(&mut write_half, &resp).await?;
    Ok(())
}

pub(crate) async fn stream_events(
    initial_seq: u64,
    mut rx: broadcast::Receiver<StreamFrame>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
) {
    let started = StreamFrame::SubscriptionStarted { seq: initial_seq };
    let Ok(started_bytes) = encode_frame(&started) else {
        return;
    };
    if write_half.write_all(&started_bytes).await.is_err() {
        return;
    }
    let _ = write_half.flush().await;

    loop {
        match rx.recv().await {
            Ok(frame) => {
                let Ok(bytes) = encode_frame(&frame) else {
                    continue;
                };
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                let lost = StreamFrame::EventsLost { missed };
                if let Ok(bytes) = encode_frame(&lost) {
                    let _ = write_half.write_all(&bytes).await;
                    let _ = write_half.flush().await;
                }
                break;
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}
