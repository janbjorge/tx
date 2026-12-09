mod storage;

use anyhow::{Context, Result, anyhow};
use std::fs;
use std::io::{BufRead, BufReader as StdBufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use storage::{SqliteStore, StorageWriter};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, Notify, broadcast};
use tx_app::{OsFileStore, Workspace};
use tx_domain::buffer::sha256_hex;
use tx_domain::protocol::{Event, Request, Response};

pub fn socket_path_for_root(root: &Path) -> Result<PathBuf> {
    let canonical = fs::canonicalize(root)
        .with_context(|| format!("cannot canonicalize workspace root {}", root.display()))?;
    let hash = sha256_hex(canonical.to_string_lossy().as_bytes());
    let short = &hash[..16];

    let base_dir = if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".cache").join("tx")
    } else {
        std::env::temp_dir().join("tx")
    };
    fs::create_dir_all(&base_dir)?;
    Ok(base_dir.join(format!("{short}.sock")))
}

pub fn db_path_for_root(root: &Path) -> Result<PathBuf> {
    let mut path = socket_path_for_root(root)?;
    path.set_extension("db");
    Ok(path)
}

async fn bind_daemon_listener(sock_path: &Path) -> Result<Option<UnixListener>> {
    match UnixListener::bind(sock_path) {
        Ok(listener) => Ok(Some(listener)),
        Err(err) if err.kind() == ErrorKind::AddrInUse => {
            if UnixStream::connect(sock_path).await.is_ok() {
                return Ok(None);
            }
            let _ = fs::remove_file(sock_path);
            match UnixListener::bind(sock_path) {
                Ok(listener) => Ok(Some(listener)),
                Err(retry_err) if retry_err.kind() == ErrorKind::AddrInUse => Ok(None),
                Err(retry_err) => Err(retry_err)
                    .with_context(|| format!("failed to bind {}", sock_path.display())),
            }
        }
        Err(err) => Err(err).with_context(|| format!("failed to bind {}", sock_path.display())),
    }
}

pub async fn run_daemon(root: PathBuf) -> Result<()> {
    let sock_path = socket_path_for_root(&root)?;
    let db_path = db_path_for_root(&root)?;
    let store = OsFileStore::new(&root).map_err(|err| anyhow!(err))?;
    let mut ws = Workspace::new(store);

    let sqlite = SqliteStore::open(&db_path)?;
    if let Some(snapshot) = sqlite.load_snapshot()? {
        ws.restore_snapshot(snapshot);
    }
    let writer = Arc::new(StorageWriter::spawn(sqlite));

    let state = Arc::new(Mutex::new(ws));
    let (tx_events, _) = broadcast::channel::<Event>(512);
    let shutdown = Arc::new(Notify::new());

    let Some(listener) = bind_daemon_listener(&sock_path).await? else {
        return Ok(());
    };

    loop {
        tokio::select! {
            () = shutdown.notified() => {
                break;
            }
            res = listener.accept() => {
                let Ok((stream, _)) = res else { continue };
                let state = Arc::clone(&state);
                let writer = Arc::clone(&writer);
                let tx_events = tx_events.clone();
                let shutdown = Arc::clone(&shutdown);
                tokio::spawn(async move {
                    let _ = handle_client(stream, state, writer, tx_events, shutdown).await;
                });
            }
        }
    }

    writer.flush();
    let _ = fs::remove_file(&sock_path);
    Ok(())
}

async fn handle_client(
    stream: UnixStream,
    state: Arc<Mutex<Workspace<OsFileStore>>>,
    writer: Arc<StorageWriter>,
    tx_events: broadcast::Sender<Event>,
    shutdown: Arc<Notify>,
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
            let mut bytes = serde_json::to_vec(&resp)?;
            bytes.push(b'\n');
            write_half.write_all(&bytes).await?;
            return Ok(());
        }
    };

    if matches!(req, Request::Subscribe) {
        stream_events(tx_events.subscribe(), write_half).await;
        return Ok(());
    }

    let (resp, events, should_shutdown) = dispatch(&state, &writer, req).await;

    for event in events {
        let _ = tx_events.send(event);
    }

    let mut bytes = serde_json::to_vec(&resp)?;
    bytes.push(b'\n');
    write_half.write_all(&bytes).await?;
    write_half.flush().await?;

    if should_shutdown {
        shutdown.notify_one();
    }

    Ok(())
}

async fn stream_events(
    mut rx: broadcast::Receiver<Event>,
    mut write_half: tokio::net::unix::OwnedWriteHalf,
) {
    loop {
        match rx.recv().await {
            Ok(event) => {
                let Ok(mut bytes) = serde_json::to_vec(&event) else {
                    continue;
                };
                bytes.push(b'\n');
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

fn should_persist(req: &Request) -> bool {
    matches!(
        req,
        Request::Find { .. }
            | Request::Peek { .. }
            | Request::Batch { .. }
            | Request::Undo { .. }
            | Request::Commit { .. }
            | Request::Reload { .. }
            | Request::Stats { reset: true, .. }
    )
}

async fn dispatch(
    state: &Arc<Mutex<Workspace<OsFileStore>>>,
    writer: &StorageWriter,
    req: Request,
) -> (Response, Vec<Event>, bool) {
    let persist = should_persist(&req);
    let mut ws = state.lock().await;
    let (resp, events, should_shutdown) = match req {
        Request::Find {
            pattern,
            paths,
            max,
            actor,
        } => {
            let (resp, events) = ws.find(&pattern, &paths, max, &actor);
            (resp, events, false)
        }
        Request::Peek {
            path,
            start,
            end,
            block,
            actor,
        } => {
            let (resp, events) = ws.peek(&path, start, end, block, &actor);
            (resp, events, false)
        }
        Request::Batch {
            ops,
            actor,
            intent,
            diff,
            expect_subs,
        } => {
            let (resp, events) = ws.apply_batch_expecting(&ops, &actor, &intent, diff, expect_subs);
            (resp, events, false)
        }
        Request::Status { json } => (ws.status(json), vec![], false),
        Request::Log { limit, json, by } => (ws.log(limit, json, by.as_deref()), vec![], false),
        Request::Agents { json } => (ws.agents(json), vec![], false),
        Request::Diff { path, tx_id, by } => (
            ws.diff(path.as_deref(), tx_id, by.as_deref()),
            vec![],
            false,
        ),
        Request::Undo { tx_id, actor } => {
            let (resp, events) = ws.undo(tx_id, &actor);
            (resp, events, false)
        }
        Request::Commit { paths, actor, json } => {
            let (resp, events) = ws.commit(&paths, &actor, json);
            (resp, events, false)
        }
        Request::ExportPatch { by } => (ws.diff(None, None, by.as_deref()), vec![], false),
        Request::ExportTar { out_path, by } => {
            (ws.export_tar(&out_path, by.as_deref()), vec![], false)
        }
        Request::Reload { paths } => {
            let (resp, events) = ws.reload(&paths);
            (resp, events, false)
        }
        Request::Stats { json, by, reset } => {
            let (resp, events) = ws.stats(json, by.as_deref(), reset);
            (resp, events, false)
        }
        Request::Shutdown => (Response::ok("daemon stopped\n"), vec![], true),
        Request::Subscribe => unreachable!(),
    };
    if persist {
        writer.enqueue(ws.snapshot());
    }
    (resp, events, should_shutdown)
}

const MAX_CONNECT_ATTEMPTS: usize = 60;

fn retry_delay_ms(attempt: usize) -> u64 {
    match attempt {
        0..=4 => 2,
        5..=9 => 5,
        10..=19 => 10,
        _ => 25,
    }
}

fn spawn_daemon(root: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("cannot locate current tx binary")?;
    let canonical = fs::canonicalize(root)?;
    // Agent tool runners kill the whole process group when a shell call ends.
    // A separate group keeps the daemon and its session metrics alive across calls.
    Command::new(exe)
        .arg("__daemon")
        .arg("--root")
        .arg(&canonical)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("failed to auto-spawn tx daemon")?;
    Ok(())
}

pub fn connect_or_spawn_blocking(root: &Path) -> Result<StdUnixStream> {
    let sock_path = socket_path_for_root(root)?;
    if let Ok(stream) = StdUnixStream::connect(&sock_path) {
        return Ok(stream);
    }

    spawn_daemon(root)?;

    for attempt in 0..MAX_CONNECT_ATTEMPTS {
        std::thread::sleep(Duration::from_millis(retry_delay_ms(attempt)));
        if let Ok(stream) = StdUnixStream::connect(&sock_path) {
            return Ok(stream);
        }
    }

    Err(anyhow!(
        "timed out waiting for tx daemon at {}",
        sock_path.display()
    ))
}

pub fn send_request_blocking(root: &Path, req: &Request) -> Result<Response> {
    let mut stream = connect_or_spawn_blocking(root)?;
    let mut bytes = serde_json::to_vec(req)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    stream.flush()?;

    let mut reader = StdBufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let resp: Response = serde_json::from_str(&line).context("invalid response from tx daemon")?;
    Ok(resp)
}

pub async fn connect_or_spawn(root: &Path) -> Result<UnixStream> {
    let sock_path = socket_path_for_root(root)?;
    if let Ok(stream) = UnixStream::connect(&sock_path).await {
        return Ok(stream);
    }

    spawn_daemon(root)?;

    for attempt in 0..MAX_CONNECT_ATTEMPTS {
        tokio::time::sleep(Duration::from_millis(retry_delay_ms(attempt))).await;
        if let Ok(stream) = UnixStream::connect(&sock_path).await {
            return Ok(stream);
        }
    }

    Err(anyhow!(
        "timed out waiting for tx daemon at {}",
        sock_path.display()
    ))
}

pub async fn send_request(root: &Path, req: &Request) -> Result<Response> {
    let stream = connect_or_spawn(root).await?;
    let (read_half, mut write_half) = stream.into_split();
    let mut bytes = serde_json::to_vec(req)?;
    bytes.push(b'\n');
    write_half.write_all(&bytes).await?;
    write_half.flush().await?;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let resp: Response = serde_json::from_str(&line).context("invalid response from tx daemon")?;
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tx_domain::protocol::EditOp;

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempWorkspace {
        dir: PathBuf,
    }

    impl TempWorkspace {
        fn new(tag: &str) -> Self {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("tx-daemon-test-{tag}-{}-{seq}", std::process::id()));
            fs::create_dir_all(&dir).expect("create temp workspace");
            Self { dir }
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            if let Ok(sock) = socket_path_for_root(&self.dir) {
                let _ = fs::remove_file(sock);
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn retry_delay_steps_up_from_2ms_to_25ms() {
        assert_eq!(retry_delay_ms(0), 2);
        assert_eq!(retry_delay_ms(4), 2);
        assert_eq!(retry_delay_ms(5), 5);
        assert_eq!(retry_delay_ms(10), 10);
        assert_eq!(retry_delay_ms(20), 25);
    }

    async fn subscribe_to_socket(sock_path: &Path) -> BufReader<tokio::net::unix::OwnedReadHalf> {
        let mut connected = None;
        for attempt in 0..MAX_CONNECT_ATTEMPTS {
            if let Ok(stream) = UnixStream::connect(sock_path).await {
                connected = Some(stream);
                break;
            }
            tokio::time::sleep(Duration::from_millis(retry_delay_ms(attempt))).await;
        }
        let sub_stream = connected.expect("connect subscriber to daemon");
        let (sub_read, mut sub_write) = sub_stream.into_split();
        let mut sub_bytes = serde_json::to_vec(&Request::Subscribe).expect("encode subscribe");
        sub_bytes.push(b'\n');
        sub_write.write_all(&sub_bytes).await.expect("write sub");
        BufReader::new(sub_read)
    }

    async fn read_events(
        sub_reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
        count: usize,
    ) -> Vec<Event> {
        let mut received = Vec::with_capacity(count);
        for _ in 0..count {
            let mut line = String::new();
            let read_len =
                tokio::time::timeout(Duration::from_secs(2), sub_reader.read_line(&mut line))
                    .await
                    .expect("event timeout")
                    .expect("read event line");
            assert!(read_len > 0);
            let event: Event = serde_json::from_str(&line).expect("parse event");
            received.push(event);
        }
        received
    }

    fn upper_beta_batch() -> Request {
        Request::Batch {
            ops: vec![EditOp::Replace {
                path: "demo.txt".into(),
                version: 1,
                start: Some(2),
                end: Some(2),
                start_match: Some("beta".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "BETA\n".into(),
            }],
            actor: "bot-a".into(),
            intent: "upper beta".into(),
            diff: false,
            expect_subs: None,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn daemon_streams_events_and_shuts_down_cleanly() {
        let workspace = TempWorkspace::new("events");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");

        let daemon_root = workspace.dir.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
        let mut sub_reader = subscribe_to_socket(&sock_path).await;

        let peek_resp = send_request(
            &workspace.dir,
            &Request::Peek {
                path: "demo.txt".into(),
                start: Some(1),
                end: Some(3),
                block: None,
                actor: "bot-a".into(),
            },
        )
        .await
        .expect("send peek");
        assert_eq!(peek_resp.exit_code, 0);

        let batch_resp = send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("send batch");
        assert_eq!(batch_resp.exit_code, 0);
        assert!(!batch_resp.output.contains("--- a/demo.txt"));
        assert!(!batch_resp.output.contains("-beta"));

        let received = read_events(&mut sub_reader, 4).await;
        assert!(matches!(received[0], Event::Focus { .. }));
        assert!(matches!(received[1], Event::StatsUpdated { .. }));
        let Event::TxApplied { tx } = &received[2] else {
            panic!("expected TxApplied, got {:?}", received[2]);
        };
        assert!(tx.diff.contains("--- a/demo.txt\n+++ b/demo.txt\n"));
        assert!(tx.diff.contains("-beta\n+BETA\n"));
        assert!(matches!(received[3], Event::StatsUpdated { .. }));

        let stats_resp = send_request(
            &workspace.dir,
            &Request::Stats {
                json: true,
                by: None,
                reset: false,
            },
        )
        .await
        .expect("send stats");
        assert_eq!(stats_resp.exit_code, 0);
        let parsed: serde_json::Value =
            serde_json::from_str(&stats_resp.output).expect("valid stats json");
        assert_eq!(parsed["totals"]["peeks"], 1);
        assert_eq!(parsed["totals"]["edits"], 1);

        let shutdown_resp = send_request(&workspace.dir, &Request::Shutdown)
            .await
            .expect("send shutdown");
        assert_eq!(shutdown_resp.exit_code, 0);
        daemon_task
            .await
            .expect("join daemon")
            .expect("daemon clean exit");
        assert!(!sock_path.exists());
    }
}
