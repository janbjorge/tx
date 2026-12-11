use crate::framing::{PROTOCOL_VERSION, encode_frame};
use crate::handlers::{DaemonState, attach_persistence_error, dispatch};
use crate::socket::{bind_daemon_listener, db_path_for_root, socket_path_for_root};
use crate::writer::StorageWriter;
use anyhow::{Result, anyhow};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, Interest};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc};
use tx_app::{LogDetail, OsFileStore, Workspace};
use tx_domain::protocol::{Request, Response, StreamFrame};
use tx_store_sqlite::SqliteStore;

const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 512;
const MAX_REQUEST_FRAME_BYTES: usize = 16 * 1024 * 1024;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(25);
const HALF_CLOSED_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
struct ClientLimits {
    max_request_bytes: usize,
    read_timeout: Duration,
    write_timeout: Duration,
}

const DEFAULT_CLIENT_LIMITS: ClientLimits = ClientLimits {
    max_request_bytes: MAX_REQUEST_FRAME_BYTES,
    read_timeout: REQUEST_READ_TIMEOUT,
    write_timeout: CLIENT_WRITE_TIMEOUT,
};

enum RequestLineOutcome {
    Eof,
    Line(String),
    TooLarge,
    InvalidUtf8,
    TimedOut,
}

struct ShutdownReply {
    write_half: tokio::net::unix::OwnedWriteHalf,
    response: Response,
}

async fn write_frame_with_timeout(
    write_half: &mut tokio::net::unix::OwnedWriteHalf,
    bytes: &[u8],
    timeout: Duration,
) -> Result<()> {
    tokio::time::timeout(timeout, async {
        write_half.write_all(bytes).await?;
        write_half.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| anyhow!("client write timed out"))??;
    Ok(())
}

async fn write_response_with_timeout(
    write_half: &mut tokio::net::unix::OwnedWriteHalf,
    resp: &Response,
    timeout: Duration,
) -> Result<()> {
    let bytes = encode_frame(resp)?;
    write_frame_with_timeout(write_half, &bytes, timeout).await
}

async fn write_response(
    write_half: &mut tokio::net::unix::OwnedWriteHalf,
    resp: &Response,
) -> Result<()> {
    write_response_with_timeout(write_half, resp, CLIENT_WRITE_TIMEOUT).await
}

async fn read_bounded_line<Reader>(
    reader: &mut BufReader<Reader>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<RequestLineOutcome>
where
    Reader: AsyncRead + Unpin,
{
    let mut raw_bytes = Vec::new();
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let read_result = tokio::time::timeout(timeout, async {
        reader.take(limit).read_until(b'\n', &mut raw_bytes).await
    })
    .await;

    let Ok(bytes_read_result) = read_result else {
        return Ok(RequestLineOutcome::TimedOut);
    };
    let bytes_read = bytes_read_result?;
    if bytes_read == 0 {
        return Ok(RequestLineOutcome::Eof);
    }
    if raw_bytes.len() > max_bytes {
        return Ok(RequestLineOutcome::TooLarge);
    }
    // A reply, not an error: a dropped connection leaves the client with no cause.
    let Ok(line) = String::from_utf8(raw_bytes) else {
        return Ok(RequestLineOutcome::InvalidUtf8);
    };
    Ok(RequestLineOutcome::Line(line))
}

fn open_daemon_state(
    root: &Path,
    db_path: &Path,
) -> Result<(Arc<Mutex<DaemonState>>, Arc<StorageWriter>)> {
    let store = OsFileStore::new(root).map_err(|err| anyhow!(err))?;
    let mut workspace = Workspace::new(store);

    let sqlite = SqliteStore::open(db_path)?;
    if let Some(snapshot) = sqlite.load_snapshot(LogDetail::Full)? {
        workspace.restore_snapshot(snapshot);
    }
    let ordered_sessions = sqlite.load_client_sessions()?;
    let writer = Arc::new(StorageWriter::spawn(sqlite));
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        workspace,
        ordered_sessions,
    )));
    Ok((state, writer))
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
    // Bind socket before opening SQLite so losing concurrent daemons exit without DB contention.
    let Some(bound) = bind_daemon_listener(&sock_path).await? else {
        return Ok(());
    };

    let (state, writer) = match open_daemon_state(&root, &db_path) {
        Ok(opened) => opened,
        Err(err) => {
            let _ = fs::remove_file(&sock_path);
            drop(bound);
            return Err(err);
        }
    };
    let (tx_events, _) = broadcast::channel::<StreamFrame>(event_capacity.max(1));
    let (shutdown_tx, mut shutdown_rx) = mpsc::unbounded_channel::<ShutdownReply>();

    tokio::pin!(shutdown_signal);

    let first_shutdown = loop {
        tokio::select! {
            reply = shutdown_rx.recv() => break reply,
            () = &mut shutdown_signal => break None,
            res = bound.listener.accept() => {
                let Ok((stream, _)) = res else {
                    tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                    continue;
                };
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

    // Fence off already-accepted client tasks before flushing SQLite.
    let mut daemon = state.lock().await;
    daemon.shutting_down = true;
    drop(daemon);

    // The process lock stays held until the flush ends, so a new daemon cannot
    // start yet. The client retry window must outlast the flush.
    let _ = fs::remove_file(&sock_path);
    writer.flush();
    let flush_error = writer.last_error();
    drop(bound);
    shutdown_rx.close();

    if let Some(mut reply) = first_shutdown {
        if let Some(err) = &flush_error {
            attach_persistence_error(&mut reply.response, false, err);
            reply.response.exit_code = 3;
        }
        let _ = write_response(&mut reply.write_half, &reply.response).await;
    }
    while let Ok(mut extra) = shutdown_rx.try_recv() {
        let _ = write_response(&mut extra.write_half, &extra.response).await;
    }
    // A lost final flush means staged work is gone: exit non-zero so the caller notices.
    if let Some(err) = flush_error {
        return Err(anyhow!("final sqlite flush failed: {err}"));
    }
    Ok(())
}

// A mismatched daemon stops, so the client can start one of its own version.
fn hello_reply(client_version: &str) -> (Response, bool) {
    if client_version == PROTOCOL_VERSION {
        return (
            Response::ok(format!("tx daemon {PROTOCOL_VERSION}\n")),
            false,
        );
    }
    let text = format!(
        "tx daemon {PROTOCOL_VERSION} does not match client {client_version}; daemon stopped\n"
    );
    (Response::err(3, text), true)
}

async fn handle_client(
    stream: UnixStream,
    state: Arc<Mutex<DaemonState>>,
    writer: Arc<StorageWriter>,
    tx_events: broadcast::Sender<StreamFrame>,
    shutdown_tx: mpsc::UnboundedSender<ShutdownReply>,
) -> Result<()> {
    handle_client_with_limits(
        stream,
        state,
        writer,
        tx_events,
        shutdown_tx,
        DEFAULT_CLIENT_LIMITS,
    )
    .await
}

async fn handle_client_with_limits(
    stream: UnixStream,
    state: Arc<Mutex<DaemonState>>,
    writer: Arc<StorageWriter>,
    tx_events: broadcast::Sender<StreamFrame>,
    shutdown_tx: mpsc::UnboundedSender<ShutdownReply>,
    limits: ClientLimits,
) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let line = match read_bounded_line(&mut reader, limits.max_request_bytes, limits.read_timeout)
        .await?
    {
        RequestLineOutcome::Eof | RequestLineOutcome::TimedOut => return Ok(()),
        RequestLineOutcome::InvalidUtf8 => {
            let resp = Response::err(3, "invalid utf-8 in request\n");
            write_response_with_timeout(&mut write_half, &resp, limits.write_timeout).await?;
            return Ok(());
        }
        RequestLineOutcome::TooLarge => {
            let resp = Response::err(3, "request frame exceeds maximum size\n");
            let _ = write_response_with_timeout(&mut write_half, &resp, limits.write_timeout).await;
            return Ok(());
        }
        RequestLineOutcome::Line(parsed_line) => parsed_line,
    };

    let req: Request = match serde_json::from_str(&line) {
        Ok(parsed) => parsed,
        Err(err) => {
            let resp = Response::err(3, format!("invalid protocol request: {err}\n"));
            write_response_with_timeout(&mut write_half, &resp, limits.write_timeout).await?;
            return Ok(());
        }
    };

    if matches!(req, Request::Subscribe) {
        // Attach receiver and read state_seq under the same lock so seq order has no gap.
        let (rx, initial_seq) = {
            let daemon = state.lock().await;
            (tx_events.subscribe(), daemon.workspace.state_seq())
        };
        drop(state);
        drop(writer);
        drop(tx_events);
        stream_events_with_reader(
            initial_seq,
            rx,
            Some(reader),
            write_half,
            limits.write_timeout,
        )
        .await;
        return Ok(());
    }

    let (resp, should_shutdown) = match &req {
        Request::Hello { version } => hello_reply(version),
        _ => dispatch(&state, &writer, &tx_events, req).await,
    };

    if should_shutdown {
        // Hand the reply stream to run_daemon; Err means shutdown already finished cleanup.
        let reply = ShutdownReply {
            write_half,
            response: resp,
        };
        if let Err(mpsc::error::SendError(mut pending)) = shutdown_tx.send(reply) {
            write_response_with_timeout(
                &mut pending.write_half,
                &pending.response,
                limits.write_timeout,
            )
            .await?;
        }
        return Ok(());
    }

    write_response_with_timeout(&mut write_half, &resp, limits.write_timeout).await?;
    Ok(())
}

async fn peer_write_closed(write_half: &tokio::net::unix::OwnedWriteHalf) -> bool {
    match tokio::time::timeout(
        Duration::from_millis(5),
        write_half.ready(Interest::WRITABLE),
    )
    .await
    {
        Ok(Ok(ready)) => ready.is_write_closed(),
        Ok(Err(_)) => true,
        Err(_) => false,
    }
}

async fn wait_for_peer_disconnect(
    reader: &mut Option<BufReader<tokio::net::unix::OwnedReadHalf>>,
    read_eof: &mut bool,
    write_half: &tokio::net::unix::OwnedWriteHalf,
) {
    let mut scratch = [0_u8; 64];
    loop {
        if let Some(active_reader) = reader.as_mut()
            && !*read_eof
        {
            match active_reader.read(&mut scratch).await {
                Ok(0) => {
                    if peer_write_closed(write_half).await {
                        return;
                    }
                    // Client half-closed its write side while keeping its read half open.
                    *read_eof = true;
                }
                Ok(_) => {}
                Err(_) => return,
            }
        } else if reader.is_some() {
            tokio::time::sleep(HALF_CLOSED_POLL_INTERVAL).await;
            if peer_write_closed(write_half).await {
                return;
            }
        } else {
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
pub(crate) async fn stream_events(
    initial_seq: u64,
    rx: broadcast::Receiver<StreamFrame>,
    write_half: tokio::net::unix::OwnedWriteHalf,
) {
    stream_events_with_reader(initial_seq, rx, None, write_half, CLIENT_WRITE_TIMEOUT).await;
}

async fn stream_events_with_reader(
    initial_seq: u64,
    mut rx: broadcast::Receiver<StreamFrame>,
    mut reader: Option<BufReader<tokio::net::unix::OwnedReadHalf>>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
    write_timeout: Duration,
) {
    let started = StreamFrame::SubscriptionStarted { seq: initial_seq };
    let Ok(started_bytes) = encode_frame(&started) else {
        return;
    };
    if write_frame_with_timeout(&mut write_half, &started_bytes, write_timeout)
        .await
        .is_err()
    {
        return;
    }

    let mut read_eof = false;
    loop {
        let received = tokio::select! {
            received = rx.recv() => received,
            () = wait_for_peer_disconnect(&mut reader, &mut read_eof, &write_half) => break,
        };
        match received {
            Ok(frame) => {
                let Ok(bytes) = encode_frame(&frame) else {
                    continue;
                };
                if write_frame_with_timeout(&mut write_half, &bytes, write_timeout)
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                let lost = StreamFrame::EventsLost { missed };
                if let Ok(bytes) = encode_frame(&lost) {
                    let _ = write_frame_with_timeout(&mut write_half, &bytes, write_timeout).await;
                }
                break;
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestFixture {
        root: PathBuf,
        state: Arc<Mutex<DaemonState>>,
        writer: Arc<StorageWriter>,
        tx_events: broadcast::Sender<StreamFrame>,
        shutdown_tx: mpsc::UnboundedSender<ShutdownReply>,
        _shutdown_rx: mpsc::UnboundedReceiver<ShutdownReply>,
    }

    impl Drop for TestFixture {
        fn drop(&mut self) {
            self.writer.flush();
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn make_fixture(label: &str) -> TestFixture {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "tx-server-test-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create test root");
        let db_path = root.join("state.db");
        let store = OsFileStore::new(&root).expect("create file store");
        let workspace = Workspace::new(store);
        let sqlite = SqliteStore::open(&db_path).expect("open sqlite store");
        let writer = Arc::new(StorageWriter::spawn(sqlite));
        let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
            workspace,
            Vec::new(),
        )));
        let (tx_events, _) = broadcast::channel::<StreamFrame>(16);
        let (shutdown_tx, shutdown_rx) = mpsc::unbounded_channel();
        TestFixture {
            root,
            state,
            writer,
            tx_events,
            shutdown_tx,
            _shutdown_rx: shutdown_rx,
        }
    }

    #[tokio::test]
    async fn idle_disconnected_subscriber_exits_and_releases_receiver() {
        let fixture = make_fixture("idle-sub");
        let (client_stream, server_stream) = UnixStream::pair().expect("unix stream pair");
        let task = tokio::spawn(handle_client(
            server_stream,
            Arc::clone(&fixture.state),
            Arc::clone(&fixture.writer),
            fixture.tx_events.clone(),
            fixture.shutdown_tx.clone(),
        ));

        let (client_read, mut client_write) = client_stream.into_split();
        let bytes = encode_frame(&Request::Subscribe).expect("encode subscribe");
        client_write
            .write_all(&bytes)
            .await
            .expect("write subscribe");
        client_write.flush().await.expect("flush subscribe");

        let mut reader = BufReader::new(client_read);
        let mut started_line = String::new();
        reader
            .read_line(&mut started_line)
            .await
            .expect("read subscription started");
        assert!(started_line.contains("subscription_started"));
        assert_eq!(fixture.tx_events.receiver_count(), 1);

        drop(reader);
        drop(client_write);

        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            fixture.tx_events.receiver_count(),
            0,
            "disconnected idle subscriber must drop its broadcast receiver"
        );
        assert!(
            task.is_finished(),
            "disconnected idle subscriber task must exit"
        );
    }

    #[tokio::test]
    async fn oversize_request_frame_is_rejected_with_exit_3_before_json_parsing() {
        let fixture = make_fixture("oversize");
        let (client_stream, server_stream) = UnixStream::pair().expect("unix stream pair");
        let limits = ClientLimits {
            max_request_bytes: 64,
            read_timeout: Duration::from_secs(1),
            write_timeout: Duration::from_secs(1),
        };
        let task = tokio::spawn(handle_client_with_limits(
            server_stream,
            Arc::clone(&fixture.state),
            Arc::clone(&fixture.writer),
            fixture.tx_events.clone(),
            fixture.shutdown_tx.clone(),
            limits,
        ));

        let (client_read, mut client_write) = client_stream.into_split();
        let payload = vec![b'a'; 128];
        client_write
            .write_all(&payload)
            .await
            .expect("write oversize payload");
        client_write.flush().await.expect("flush oversize payload");

        let mut reader = BufReader::new(client_read);
        let mut response_line = String::new();
        let read_len =
            tokio::time::timeout(Duration::from_secs(1), reader.read_line(&mut response_line))
                .await
                .expect("response read timed out")
                .expect("read response");
        assert!(read_len > 0, "expected error response for oversize frame");

        let response: Response = serde_json::from_str(&response_line).expect("parse response json");
        assert_eq!(response.exit_code, 3);
        assert!(
            response
                .output
                .contains("request frame exceeds maximum size"),
            "expected oversize frame error, got: {:?}",
            response.output
        );

        let _ = task.await;
    }

    #[tokio::test]
    async fn idle_client_without_newline_does_not_hang_forever() {
        let fixture = make_fixture("idle-client");
        let (client_stream, server_stream) = UnixStream::pair().expect("unix stream pair");
        let limits = ClientLimits {
            max_request_bytes: 64,
            read_timeout: Duration::from_millis(50),
            write_timeout: Duration::from_secs(1),
        };
        let task = tokio::spawn(handle_client_with_limits(
            server_stream,
            Arc::clone(&fixture.state),
            Arc::clone(&fixture.writer),
            fixture.tx_events.clone(),
            fixture.shutdown_tx.clone(),
            limits,
        ));

        let (_client_read, mut client_write) = client_stream.into_split();
        client_write
            .write_all(b"{\"op\":")
            .await
            .expect("write partial frame");
        client_write.flush().await.expect("flush partial frame");

        let finished = tokio::time::timeout(Duration::from_millis(300), task).await;
        assert!(
            finished.is_ok(),
            "idle client without newline must time out instead of hanging"
        );
    }

    #[tokio::test]
    async fn half_closed_subscriber_receives_events_and_exits_after_read_half_drops() {
        let fixture = make_fixture("half-closed-sub");
        let (client_stream, server_stream) = UnixStream::pair().expect("unix stream pair");
        let task = tokio::spawn(handle_client(
            server_stream,
            Arc::clone(&fixture.state),
            Arc::clone(&fixture.writer),
            fixture.tx_events.clone(),
            fixture.shutdown_tx.clone(),
        ));

        let (client_read, mut client_write) = client_stream.into_split();
        let bytes = encode_frame(&Request::Subscribe).expect("encode subscribe");
        client_write
            .write_all(&bytes)
            .await
            .expect("write subscribe");
        client_write.flush().await.expect("flush subscribe");

        let mut reader = BufReader::new(client_read);
        let mut started_line = String::new();
        reader
            .read_line(&mut started_line)
            .await
            .expect("read subscription started");
        assert!(started_line.contains("subscription_started"));

        // Drop only the write half, matching tx-tui and tests.rs subscriber behavior.
        drop(client_write);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(fixture.tx_events.receiver_count(), 1);

        let _ = fixture.tx_events.send(StreamFrame::Event {
            seq: 1,
            event: tx_domain::protocol::Event::TxReverted {
                tx_id: 1,
                actor: "bot".into(),
            },
        });
        let mut event_line = String::new();
        let read_len =
            tokio::time::timeout(Duration::from_secs(1), reader.read_line(&mut event_line))
                .await
                .expect("event read timed out")
                .expect("read event");
        assert!(read_len > 0);
        assert!(event_line.contains("\"seq\":1"));

        drop(reader);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(fixture.tx_events.receiver_count(), 0);
        assert!(task.is_finished());
    }

    #[tokio::test]
    async fn read_bounded_line_accepts_frame_within_limit() {
        let (mut client_stream, server_stream) = UnixStream::pair().expect("unix stream pair");
        client_stream
            .write_all(b"{\"op\":\"status\"}\n")
            .await
            .expect("write request");
        client_stream.flush().await.expect("flush request");

        let mut reader = BufReader::new(server_stream);
        let outcome = read_bounded_line(&mut reader, 64, Duration::from_secs(1))
            .await
            .expect("read bounded line");
        assert!(matches!(
            outcome,
            RequestLineOutcome::Line(ref text) if text == "{\"op\":\"status\"}\n"
        ));
    }

    #[tokio::test]
    async fn run_daemon_binds_socket_before_sqlite_and_cleans_up_on_db_error() {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("tx-server-bind-order-{}-{seq}", std::process::id()));
        fs::create_dir_all(&root).expect("create test root");
        let sock_path = socket_path_for_root(&root).expect("socket path");
        let db_path = db_path_for_root(&root).expect("db path");
        let _ = fs::remove_file(&sock_path);
        let _ = fs::remove_dir_all(&db_path);
        // Make db_path a directory so SqliteStore::open fails if reached.
        fs::create_dir_all(&db_path).expect("create blocking db directory");

        // 1. When another daemon already owns the socket, exit Ok(()) without touching SQLite.
        let active_listener =
            tokio::net::UnixListener::bind(&sock_path).expect("bind existing daemon socket");
        let losing_result = run_daemon_with_signal(root.clone(), std::future::pending()).await;
        assert!(
            losing_result.is_ok(),
            "losing daemon should exit Ok(()) on socket bind before opening SQLite: {losing_result:?}"
        );
        drop(active_listener);
        let _ = fs::remove_file(&sock_path);

        // 2. When socket bind succeeds but SQLite open fails, clean up sock_path before returning Err.
        let failed_result = run_daemon_with_signal(root.clone(), std::future::pending()).await;
        assert!(failed_result.is_err(), "expected SqliteStore::open error");
        assert!(
            !sock_path.exists(),
            "socket file must be removed when SqliteStore::open fails after binding"
        );

        let _ = fs::remove_dir_all(&db_path);
        let _ = fs::remove_dir_all(&root);
    }
}
