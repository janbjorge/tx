mod storage;

use anyhow::{Context, Result, anyhow};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader as StdBufReader, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use storage::{PersistDelta, SqliteStore, StorageWriter};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, broadcast, mpsc};
use tx_app::{OsFileStore, TxRecord, Workspace};
use tx_domain::buffer::sha256_hex;
use tx_domain::protocol::{Event, Request, Response, StreamFrame};

fn current_uid() -> Option<u32> {
    static CACHED_UID: OnceLock<Option<u32>> = OnceLock::new();
    *CACHED_UID.get_or_init(|| {
        // Avoid unsafe libc::getuid by reading kernel-assigned ownership on a private probe file.
        let probe = std::env::temp_dir().join(format!("tx-uid-probe-{}", std::process::id()));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&probe)
            .ok()?;
        let uid = file.metadata().ok().map(|meta| meta.uid());
        let _ = fs::remove_file(&probe);
        uid
    })
}

fn socket_base_dir(home: Option<&str>, xdg_runtime_dir: Option<&str>) -> PathBuf {
    if let Some(home_dir) = home
        && !home_dir.is_empty()
    {
        return PathBuf::from(home_dir).join(".cache").join("tx");
    }
    if let Some(runtime_dir) = xdg_runtime_dir
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("tx");
    }
    if let Some(uid) = current_uid() {
        return std::env::temp_dir().join(format!("tx-{uid}"));
    }
    std::env::temp_dir().join("tx")
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(anyhow!(
                    "refusing to use symlink as socket directory {}",
                    dir.display()
                ));
            }
            if !meta.is_dir() {
                return Err(anyhow!(
                    "socket directory path is not a directory {}",
                    dir.display()
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("failed to create socket directory {}", dir.display()))?;
        }
        Err(err) => {
            return Err(err)
                .with_context(|| format!("failed to inspect socket directory {}", dir.display()));
        }
    }

    let meta = fs::symlink_metadata(dir)
        .with_context(|| format!("failed to inspect socket directory {}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(anyhow!(
            "refusing to use non-directory socket path {}",
            dir.display()
        ));
    }
    if let Some(uid) = current_uid()
        && meta.uid() != uid
    {
        return Err(anyhow!(
            "socket directory {} is not owned by current user",
            dir.display()
        ));
    }
    // Setting 0o700 also fails with EPERM if another non-root user owns the directory.
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("failed to secure socket directory {}", dir.display()))
}

fn tighten_socket_permissions(sock_path: &Path) -> Result<()> {
    fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to secure socket {}", sock_path.display()))
}

pub fn socket_path_for_root(root: &Path) -> Result<PathBuf> {
    let canonical = fs::canonicalize(root)
        .with_context(|| format!("cannot canonicalize workspace root {}", root.display()))?;
    let hash = sha256_hex(canonical.to_string_lossy().as_bytes());
    let short = &hash[..16];

    let home = std::env::var("HOME").ok();
    let xdg_runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
    let base_dir = socket_base_dir(home.as_deref(), xdg_runtime_dir.as_deref());
    ensure_private_dir(&base_dir)?;
    Ok(base_dir.join(format!("{short}.sock")))
}

pub fn db_path_for_root(root: &Path) -> Result<PathBuf> {
    let mut path = socket_path_for_root(root)?;
    path.set_extension("db");
    Ok(path)
}

async fn bind_daemon_listener(sock_path: &Path) -> Result<Option<UnixListener>> {
    match UnixListener::bind(sock_path) {
        Ok(listener) => {
            tighten_socket_permissions(sock_path)?;
            Ok(Some(listener))
        }
        Err(err) if err.kind() == ErrorKind::AddrInUse => {
            if UnixStream::connect(sock_path).await.is_ok() {
                return Ok(None);
            }
            let _ = fs::remove_file(sock_path);
            match UnixListener::bind(sock_path) {
                Ok(listener) => {
                    tighten_socket_permissions(sock_path)?;
                    Ok(Some(listener))
                }
                Err(retry_err) if retry_err.kind() == ErrorKind::AddrInUse => Ok(None),
                Err(retry_err) => Err(retry_err)
                    .with_context(|| format!("failed to bind {}", sock_path.display())),
            }
        }
        Err(err) => Err(err).with_context(|| format!("failed to bind {}", sock_path.display())),
    }
}

trait FramePayload {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>>;
}

impl FramePayload for Request {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

impl FramePayload for Response {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

impl FramePayload for Event {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

impl FramePayload for StreamFrame {
    fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

fn encode_frame<Payload: FramePayload>(value: &Payload) -> Result<Vec<u8>> {
    let mut bytes = value
        .to_json_vec()
        .context("failed to encode protocol frame")?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn decode_response(line: &str) -> Result<Response> {
    if line.trim().is_empty() {
        return Err(anyhow!(
            "invalid response from tx daemon: empty response (daemon closed connection)"
        ));
    }
    serde_json::from_str(line).context("invalid response from tx daemon")
}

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

const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 512;
const MAX_SESSION_ID_LEN: usize = 64;
const MAX_CLIENT_STATE_BYTES: usize = 65_536;

struct DaemonState {
    workspace: Workspace<OsFileStore>,
    client_sessions: BTreeMap<String, serde_json::Value>,
}

fn validate_session_id(session: &str) -> Result<(), String> {
    if session.is_empty() || session.len() > MAX_SESSION_ID_LEN {
        return Err(format!(
            "session id must be 1..={MAX_SESSION_ID_LEN} characters"
        ));
    }
    if !session.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("session id must contain only printable ASCII characters".into());
    }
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
async fn run_daemon_with_signal<Sig>(root: PathBuf, shutdown_signal: Sig) -> Result<()>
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

async fn stream_events(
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

fn insert_actor_metrics(delta: &mut PersistDelta, ws: &Workspace<OsFileStore>, actor: &str) {
    let Some(totals) = ws.metrics.by_actor().get(actor) else {
        return;
    };
    let peeked = ws
        .metrics
        .peeked_paths()
        .get(actor)
        .cloned()
        .unwrap_or_default();
    delta
        .upsert_metrics
        .insert(actor.to_string(), (totals.clone(), peeked));
}

fn actor_metrics_delta(ws: &Workspace<OsFileStore>, actor: &str) -> PersistDelta {
    let mut delta = PersistDelta::default();
    insert_actor_metrics(&mut delta, ws, actor);
    delta
}

fn find_tx_record(ws: &Workspace<OsFileStore>, tx_id: u64) -> Option<&TxRecord> {
    let index = ws.tx_log.binary_search_by_key(&tx_id, |rec| rec.id).ok()?;
    ws.tx_log.get(index)
}

fn batch_delta(ws: &Workspace<OsFileStore>, actor: &str, exit_code: i32) -> PersistDelta {
    if exit_code == 0 {
        let mut delta = PersistDelta {
            next_tx_id: Some(ws.next_tx_id()),
            ..PersistDelta::default()
        };
        if let Some(record) = ws.tx_log.last() {
            delta.upsert_tx_log.insert(record.id, record.clone());
            for file in &record.files {
                if let Some(buf) = ws.buffers.get(file) {
                    delta.upsert_buffers.insert(file.clone(), buf.clone());
                }
            }
        }
        insert_actor_metrics(&mut delta, ws, actor);
        return delta;
    }
    if exit_code == 2 {
        return actor_metrics_delta(ws, actor);
    }
    PersistDelta::default()
}

fn undo_delta(ws: &Workspace<OsFileStore>, events: &[Event], exit_code: i32) -> PersistDelta {
    if exit_code != 0 {
        return PersistDelta::default();
    }
    let mut delta = PersistDelta::default();
    for event in events {
        let Event::TxReverted { tx_id, .. } = event else {
            continue;
        };
        let Some(record) = find_tx_record(ws, *tx_id) else {
            continue;
        };
        delta.upsert_tx_log.insert(record.id, record.clone());
        for file in &record.files {
            if let Some(buf) = ws.buffers.get(file) {
                delta.upsert_buffers.insert(file.clone(), buf.clone());
            }
        }
    }
    delta
}

fn commit_delta(ws: &Workspace<OsFileStore>, events: &[Event], actor: &str) -> PersistDelta {
    let mut delta = PersistDelta::default();
    for event in events {
        let Event::Committed { files, tx_ids, .. } = event else {
            continue;
        };
        for file in files {
            let rel = PathBuf::from(file);
            if let Some(buf) = ws.buffers.get(&rel) {
                delta.upsert_buffers.insert(rel, buf.clone());
            }
        }
        for &tx_id in tx_ids {
            if let Some(record) = find_tx_record(ws, tx_id) {
                delta.upsert_tx_log.insert(record.id, record.clone());
            }
        }
        insert_actor_metrics(&mut delta, ws, actor);
    }
    delta
}

fn reload_delta(
    ws: &Workspace<OsFileStore>,
    persisted_before: Vec<PathBuf>,
    events: &[Event],
    exit_code: i32,
) -> PersistDelta {
    if exit_code != 0 {
        return PersistDelta::default();
    }
    let mut delta = PersistDelta::default();
    for rel in persisted_before {
        let should_delete = match ws.buffers.get(&rel) {
            None => true,
            Some(buf) => !buf.is_dirty() && buf.history.is_empty(),
        };
        if should_delete {
            delta.delete_buffers.insert(rel);
        }
    }
    for event in events {
        let Event::TxReverted { tx_id, .. } = event else {
            continue;
        };
        if let Some(record) = find_tx_record(ws, *tx_id) {
            delta.upsert_tx_log.insert(record.id, record.clone());
        }
    }
    delta
}

fn apply_metrics_request(
    ws: &mut Workspace<OsFileStore>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    match req {
        Request::Find {
            pattern,
            paths,
            max,
            actor,
        } => {
            let (resp, events) = ws.find(&pattern, &paths, max, &actor);
            let delta = if resp.exit_code == 0 {
                actor_metrics_delta(ws, &actor)
            } else {
                PersistDelta::default()
            };
            (resp, events, delta)
        }
        Request::Peek {
            path,
            start,
            end,
            block,
            actor,
        } => {
            let (resp, events) = ws.peek(&path, start, end, block, &actor);
            let delta = if resp.exit_code == 0 {
                actor_metrics_delta(ws, &actor)
            } else {
                PersistDelta::default()
            };
            (resp, events, delta)
        }
        Request::Stats { json, by, reset } => {
            let (resp, events) = ws.stats(json, by.as_deref(), reset);
            let delta = if reset {
                PersistDelta {
                    reset_metrics: true,
                    ..PersistDelta::default()
                }
            } else {
                PersistDelta::default()
            };
            (resp, events, delta)
        }
        _ => unreachable!(),
    }
}

fn apply_request(
    ws: &mut Workspace<OsFileStore>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    match req {
        Request::Find { .. } | Request::Peek { .. } | Request::Stats { .. } => {
            apply_metrics_request(ws, req)
        }
        Request::Batch {
            ops,
            actor,
            intent,
            diff,
            expect_subs,
        } => {
            let (resp, events) = ws.apply_batch_expecting(&ops, &actor, &intent, diff, expect_subs);
            let delta = batch_delta(ws, &actor, resp.exit_code);
            (resp, events, delta)
        }
        Request::Undo { tx_id, actor } => {
            let (resp, events) = ws.undo(tx_id, &actor);
            let delta = undo_delta(ws, &events, resp.exit_code);
            (resp, events, delta)
        }
        Request::Commit { paths, actor, json } => {
            let (resp, events) = ws.commit(&paths, &actor, json);
            let delta = commit_delta(ws, &events, &actor);
            (resp, events, delta)
        }
        Request::Reload { paths } => apply_reload(ws, &paths),
        other => apply_read_only_request(ws, other),
    }
}

fn apply_reload(
    ws: &mut Workspace<OsFileStore>,
    paths: &[String],
) -> (Response, Vec<Event>, PersistDelta) {
    let mut persisted_before = Vec::new();
    for (rel, buf) in &ws.buffers {
        if buf.is_dirty() || !buf.history.is_empty() {
            persisted_before.push(rel.clone());
        }
    }
    let (resp, events) = ws.reload(paths);
    let delta = reload_delta(ws, persisted_before, &events, resp.exit_code);
    (resp, events, delta)
}

fn apply_read_only_request(
    ws: &Workspace<OsFileStore>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    let resp = match req {
        Request::Status { json } => ws.status(json),
        Request::Log { limit, json, by } => ws.log(limit, json, by.as_deref()),
        Request::Agents { json } => ws.agents(json),
        Request::Diff { path, tx_id, by } => ws.diff(path.as_deref(), tx_id, by.as_deref()),
        Request::ExportPatch { by } => ws.diff(None, None, by.as_deref()),
        Request::ExportTar { out_path, by } => ws.export_tar(&out_path, by.as_deref()),
        Request::NetDiff { by } => ws.net_diff(by.as_deref()),
        Request::GetStagedFile { path } => ws.get_staged_file(&path),
        Request::Shutdown => Response::ok("daemon stopped\n"),
        _ => unreachable!(),
    };
    (resp, vec![], PersistDelta::default())
}

fn attach_persistence_error(resp: &mut Response, json: bool, err: &str) {
    if let Some(serde_json::Value::Object(map)) = resp.data.as_mut() {
        map.insert(
            "persistence_error".into(),
            serde_json::Value::String(err.to_string()),
        );
    }
    if json {
        if let Some(data) = resp.data.as_ref() {
            resp.output = serde_json::to_string_pretty(data).unwrap_or_default() + "\n";
        }
        return;
    }
    resp.output.push_str("warning: persistence failed: ");
    resp.output.push_str(err);
    resp.output.push('\n');
}

fn apply_snapshot(
    daemon: &DaemonState,
    session: Option<&str>,
    limit: usize,
    by: Option<&str>,
) -> Response {
    let mut view = daemon.workspace.snapshot_view(limit, by);
    if let Some(session_id) = session {
        if let Err(err) = validate_session_id(session_id) {
            return Response::err(3, format!("{err}\n"));
        }
        view.client_state = daemon.client_sessions.get(session_id).cloned();
    }
    let payload = serde_json::to_value(&view).unwrap_or(serde_json::Value::Null);
    Response::ok_with_data(format!("snapshot seq {}\n", view.state_seq), payload)
}

fn apply_put_client_state(
    daemon: &mut DaemonState,
    session: String,
    state: serde_json::Value,
) -> (Response, PersistDelta) {
    if let Err(err) = validate_session_id(&session) {
        return (
            Response::err(3, format!("{err}\n")),
            PersistDelta::default(),
        );
    }
    let encoded_len = serde_json::to_vec(&state).map_or(usize::MAX, |bytes| bytes.len());
    if encoded_len > MAX_CLIENT_STATE_BYTES {
        return (
            Response::err(
                3,
                format!("client state exceeds {MAX_CLIENT_STATE_BYTES} byte limit\n"),
            ),
            PersistDelta::default(),
        );
    }
    daemon
        .client_sessions
        .insert(session.clone(), state.clone());
    let mut delta = PersistDelta::default();
    delta.upsert_client_sessions.insert(session, state);
    (Response::ok("client state saved\n"), delta)
}

fn populate_observation_delta(
    ws: &Workspace<OsFileStore>,
    events: &[Event],
    delta: &mut PersistDelta,
) {
    if events.is_empty() {
        return;
    }
    delta.state_seq = Some(ws.state_seq());
    let mut saw_focus = false;
    let mut saw_conflict = false;
    for event in events {
        match event {
            Event::Focus { .. } => saw_focus = true,
            Event::Conflict { .. } => saw_conflict = true,
            _ => {}
        }
    }
    if saw_focus {
        delta.last_focus = ws.last_focus().cloned();
    }
    if saw_conflict {
        delta.replace_conflicts = Some(ws.recent_conflicts().to_vec());
    }
}

async fn dispatch(
    state: &Arc<Mutex<DaemonState>>,
    writer: &StorageWriter,
    tx_events: &broadcast::Sender<StreamFrame>,
    req: Request,
) -> (Response, bool) {
    let should_shutdown = matches!(req, Request::Shutdown);
    let status_json = match req {
        Request::Status { json } => Some(json),
        _ => None,
    };
    let (mut resp, delta) = {
        let mut daemon = state.lock().await;
        match req {
            Request::Snapshot { session, limit, by } => (
                apply_snapshot(&daemon, session.as_deref(), limit, by.as_deref()),
                PersistDelta::default(),
            ),
            Request::PutClientState { session, state } => {
                apply_put_client_state(&mut daemon, session, state)
            }
            other => {
                let start_seq = daemon.workspace.state_seq();
                let (resp, events, mut delta) = apply_request(&mut daemon.workspace, other);
                populate_observation_delta(&daemon.workspace, &events, &mut delta);
                // Broadcast while holding the mutex so frames arrive in strict seq order.
                for (offset, event) in events.into_iter().enumerate() {
                    let seq = start_seq.saturating_add(u64::try_from(offset).unwrap_or(0) + 1);
                    let _ = tx_events.send(StreamFrame::Event { seq, event });
                }
                (resp, delta)
            }
        }
    };
    if !delta.is_empty() {
        writer.enqueue_delta(delta);
    }
    if let Some(json) = status_json
        && let Some(err) = writer.last_error()
    {
        attach_persistence_error(&mut resp, json, &err);
    }
    (resp, should_shutdown)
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

fn send_request_on_blocking_stream(mut stream: StdUnixStream, req: &Request) -> Result<Response> {
    let bytes = encode_frame(req)?;
    stream.write_all(&bytes)?;
    stream.flush()?;

    let mut reader = StdBufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    decode_response(&line)
}

pub fn send_request_blocking(root: &Path, req: &Request) -> Result<Response> {
    let stream = connect_or_spawn_blocking(root)?;
    send_request_on_blocking_stream(stream, req)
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

async fn send_request_on_stream(stream: UnixStream, req: &Request) -> Result<Response> {
    let (read_half, mut write_half) = stream.into_split();
    let bytes = encode_frame(req)?;
    write_half.write_all(&bytes).await?;
    write_half.flush().await?;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    decode_response(&line)
}

pub async fn send_request(root: &Path, req: &Request) -> Result<Response> {
    let stream = connect_or_spawn(root).await?;
    send_request_on_stream(stream, req).await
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

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn socket_dir_and_listener_enforce_private_permissions() {
        let workspace = TempWorkspace::new("perms");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
        let base_dir = sock_path.parent().expect("socket parent dir");
        let dir_mode = fs::metadata(base_dir)
            .expect("base dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode,
            0o700,
            "socket base dir {} should be 0o700, got {dir_mode:#o}",
            base_dir.display()
        );

        let local_sock = workspace.dir.join("test.sock");
        let _listener = bind_daemon_listener(&local_sock)
            .await
            .expect("bind listener")
            .expect("bound listener");
        let sock_mode = fs::metadata(&local_sock)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            sock_mode,
            0o600,
            "socket {} should be 0o600, got {sock_mode:#o}",
            local_sock.display()
        );
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_creates_0700_and_tightens_permissive_dir() {
        let workspace = TempWorkspace::new("private-dir");
        let fresh_dir = workspace.dir.join("nested").join("tx");
        ensure_private_dir(&fresh_dir).expect("create private dir");

        let created_mode = fs::metadata(&fresh_dir)
            .expect("created dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(created_mode, 0o700);

        fs::set_permissions(&fresh_dir, fs::Permissions::from_mode(0o755))
            .expect("loosen permissions");
        ensure_private_dir(&fresh_dir).expect("tighten existing dir");

        let tightened_mode = fs::metadata(&fresh_dir)
            .expect("tightened dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(tightened_mode, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_dir_rejects_symlink_and_regular_file() {
        let workspace = TempWorkspace::new("reject-non-dir");
        let target_dir = workspace.dir.join("real");
        fs::create_dir_all(&target_dir).expect("create target dir");

        let symlink_path = workspace.dir.join("link");
        std::os::unix::fs::symlink(&target_dir, &symlink_path).expect("create symlink");
        assert!(ensure_private_dir(&symlink_path).is_err());

        let file_path = workspace.dir.join("regular-file");
        fs::write(&file_path, "not a dir").expect("write regular file");
        assert!(ensure_private_dir(&file_path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn socket_base_dir_prefers_home_then_xdg_then_uid_temp() {
        assert_eq!(
            socket_base_dir(Some("/custom/home"), Some("/run/user/1000")),
            PathBuf::from("/custom/home/.cache/tx")
        );
        assert_eq!(
            socket_base_dir(Some(""), Some("/run/user/1000")),
            PathBuf::from("/run/user/1000/tx")
        );
        let fallback = socket_base_dir(None, None);
        let uid = current_uid().expect("resolve current uid");
        assert_eq!(fallback, std::env::temp_dir().join(format!("tx-{uid}")));
    }

    async fn read_stream_frame(
        sub_reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    ) -> Option<StreamFrame> {
        let mut line = String::new();
        let read_len =
            tokio::time::timeout(Duration::from_secs(2), sub_reader.read_line(&mut line))
                .await
                .expect("stream frame timeout")
                .expect("read stream frame line");
        if read_len == 0 {
            return None;
        }
        let frame: StreamFrame = serde_json::from_str(&line).expect("parse stream frame");
        Some(frame)
    }

    async fn subscribe_to_socket(
        sock_path: &Path,
    ) -> (BufReader<tokio::net::unix::OwnedReadHalf>, u64) {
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
        let sub_bytes = encode_frame(&Request::Subscribe).expect("encode subscribe");
        sub_write.write_all(&sub_bytes).await.expect("write sub");
        let mut reader = BufReader::new(sub_read);
        let first = read_stream_frame(&mut reader)
            .await
            .expect("expected SubscriptionStarted frame");
        let StreamFrame::SubscriptionStarted { seq } = first else {
            panic!("expected SubscriptionStarted, got {first:?}");
        };
        (reader, seq)
    }

    async fn read_events(
        sub_reader: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
        start_seq: u64,
        count: usize,
    ) -> Vec<Event> {
        let mut received = Vec::with_capacity(count);
        let mut expected_seq = start_seq + 1;
        for _ in 0..count {
            let frame = read_stream_frame(sub_reader)
                .await
                .expect("expected StreamFrame::Event");
            let StreamFrame::Event { seq, event } = frame else {
                panic!("expected Event frame, got {frame:?}");
            };
            assert_eq!(seq, expected_seq, "events must arrive with consecutive seq");
            expected_seq += 1;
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
        let (mut sub_reader, initial_seq) = subscribe_to_socket(&sock_path).await;
        assert_eq!(initial_seq, 0);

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

        let received = read_events(&mut sub_reader, initial_seq, 4).await;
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

    async fn wait_for_socket(sock_path: &Path) {
        for attempt in 0..MAX_CONNECT_ATTEMPTS {
            if sock_path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(retry_delay_ms(attempt))).await;
        }
        panic!(
            "timed out waiting for daemon socket {}",
            sock_path.display()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn shutdown_unlinks_socket_and_flushes_sqlite_before_replying() {
        let workspace = TempWorkspace::new("shutdown-sync");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
        let db_path = db_path_for_root(&workspace.dir).expect("db path");

        let daemon_root = workspace.dir.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
        wait_for_socket(&sock_path).await;

        let batch_resp = send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("send batch");
        assert_eq!(batch_resp.exit_code, 0);

        let client_root = workspace.dir.clone();
        let check_sock = sock_path.clone();
        let check_db = db_path.clone();
        tokio::task::spawn_blocking(move || {
            let shutdown_resp =
                send_request_blocking(&client_root, &Request::Shutdown).expect("send shutdown");
            assert_eq!(shutdown_resp.exit_code, 0);

            assert!(
                !check_sock.exists(),
                "socket {} still exists immediately after shutdown reply",
                check_sock.display()
            );
            let snapshot = SqliteStore::open(&check_db)
                .expect("open sqlite after shutdown")
                .load_snapshot()
                .expect("load snapshot after shutdown")
                .expect("snapshot flushed before shutdown reply");
            assert_eq!(snapshot.next_tx_id, 2);
            assert_eq!(snapshot.tx_log.len(), 1);
        })
        .await
        .expect("join shutdown client");

        daemon_task
            .await
            .expect("join daemon")
            .expect("daemon clean exit");
    }

    async fn send_on_stream(stream: UnixStream, req: &Request) -> Response {
        send_request_on_stream(stream, req)
            .await
            .expect("send request")
    }

    #[tokio::test(flavor = "current_thread")]
    async fn concurrent_shutdown_requests_both_reply_cleanly() {
        let workspace = TempWorkspace::new("concurrent-shutdown");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
        let db_path = db_path_for_root(&workspace.dir).expect("db path");

        let daemon_root = workspace.dir.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
        wait_for_socket(&sock_path).await;

        let batch_resp = send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("send batch");
        assert_eq!(batch_resp.exit_code, 0);

        let stream_one = UnixStream::connect(&sock_path).await.expect("connect one");
        let stream_two = UnixStream::connect(&sock_path).await.expect("connect two");

        let (resp_one, resp_two) = tokio::join!(
            send_on_stream(stream_one, &Request::Shutdown),
            send_on_stream(stream_two, &Request::Shutdown),
        );
        assert_eq!(resp_one.exit_code, 0);
        assert_eq!(resp_two.exit_code, 0);
        assert!(!sock_path.exists());

        let snapshot = SqliteStore::open(&db_path)
            .expect("open sqlite")
            .load_snapshot()
            .expect("load snapshot")
            .expect("snapshot exists");
        assert_eq!(snapshot.next_tx_id, 2);
        assert_eq!(snapshot.tx_log.len(), 1);

        daemon_task
            .await
            .expect("join daemon")
            .expect("daemon clean exit");
    }

    struct FailingFrame;

    impl FramePayload for FailingFrame {
        fn to_json_vec(&self) -> serde_json::Result<Vec<u8>> {
            let bad_map = std::collections::BTreeMap::from([((1_u8, 2_u8), 3_u8)]);
            serde_json::to_vec(&bad_map)
        }
    }

    #[test]
    fn encode_frame_writes_newline_delimited_json_for_protocol_types() {
        let req_bytes = encode_frame(&Request::Status { json: true }).expect("encode request");
        assert_eq!(req_bytes.last(), Some(&b'\n'));
        assert!(!req_bytes[..req_bytes.len() - 1].contains(&b'\n'));
        let parsed_req: Request =
            serde_json::from_slice(&req_bytes[..req_bytes.len() - 1]).expect("parse request");
        assert!(matches!(parsed_req, Request::Status { json: true }));

        let resp_bytes = encode_frame(&Response::ok("ready\n")).expect("encode response");
        assert_eq!(resp_bytes.last(), Some(&b'\n'));
        assert!(!resp_bytes[..resp_bytes.len() - 1].contains(&b'\n'));
        let parsed_resp =
            decode_response(std::str::from_utf8(&resp_bytes).expect("utf8 response frame"))
                .expect("decode encoded response");
        assert_eq!(parsed_resp.exit_code, 0);
        assert_eq!(parsed_resp.output, "ready\n");

        let event = Event::Focus {
            actor: "bot-a".into(),
            path: "demo.txt".into(),
            start: 1,
            end: 2,
            action: "peek".into(),
        };
        let event_bytes = encode_frame(&event).expect("encode event");
        assert_eq!(event_bytes.last(), Some(&b'\n'));
        assert!(!event_bytes[..event_bytes.len() - 1].contains(&b'\n'));
        let parsed_event: Event =
            serde_json::from_slice(&event_bytes[..event_bytes.len() - 1]).expect("parse event");
        assert!(matches!(parsed_event, Event::Focus { .. }));
    }

    #[test]
    fn encode_frame_reports_serialization_failure() {
        let err = encode_frame(&FailingFrame).expect_err("non-string map key must fail");
        assert!(err.to_string().contains("failed to encode protocol frame"));
    }

    #[test]
    fn decode_response_accepts_valid_frames_and_rejects_empty_or_invalid() {
        let valid_line = r#"{"exit_code":0,"output":"ok\n","data":{"count":2}}"#;
        let parsed = decode_response(&format!("{valid_line}\n")).expect("decode valid");
        assert_eq!(parsed.exit_code, 0);
        assert_eq!(parsed.output, "ok\n");
        assert_eq!(parsed.data, Some(serde_json::json!({"count": 2})));

        for empty in ["", "\n", "   \r\n"] {
            let err = decode_response(empty).expect_err("empty response must fail");
            let msg = err.to_string();
            assert!(msg.contains("invalid response from tx daemon"));
            assert!(msg.contains("empty response"));
        }

        for bad in [
            r#"{"exit_code":0,"output":"truncated"#,
            "not valid json\n",
            r#"{"exit_code":"wrong-type","output":""}"#,
        ] {
            let err = decode_response(bad).expect_err("invalid response must fail");
            assert!(err.to_string().contains("invalid response from tx daemon"));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn blocking_and_async_clients_reject_empty_truncated_and_invalid_responses() {
        let req = Request::Status { json: false };
        for payload in [b"".as_slice(), br#"{"exit_code":0"#, b"not-json\n"] {
            let (client_blocking, mut peer_blocking) =
                StdUnixStream::pair().expect("blocking socket pair");
            let blocking_writer = std::thread::spawn(move || {
                let mut reader = StdBufReader::new(&peer_blocking);
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                if !payload.is_empty() {
                    let _ = peer_blocking.write_all(payload);
                    let _ = peer_blocking.flush();
                }
            });
            let blocking_err = send_request_on_blocking_stream(client_blocking, &req)
                .expect_err("blocking client must reject malformed response");
            blocking_writer.join().expect("join blocking peer");
            assert!(
                blocking_err
                    .to_string()
                    .contains("invalid response from tx daemon")
            );

            let (client_async, mut peer_async) = UnixStream::pair().expect("async socket pair");
            let async_writer = tokio::spawn(async move {
                let (peer_read, mut peer_write) = peer_async.split();
                let mut reader = BufReader::new(peer_read);
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line).await;
                if !payload.is_empty() {
                    let _ = peer_write.write_all(payload).await;
                    let _ = peer_write.flush().await;
                }
            });
            let async_err = send_request_on_stream(client_async, &req)
                .await
                .expect_err("async client must reject malformed response");
            async_writer.await.expect("join async peer");
            assert!(
                async_err
                    .to_string()
                    .contains("invalid response from tx daemon")
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn send_request_blocking_matches_send_request_against_live_daemon() {
        let workspace = TempWorkspace::new("blocking-parity");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");

        let daemon_root = workspace.dir.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
        wait_for_socket(&sock_path).await;

        let requests = [
            Request::Peek {
                path: "demo.txt".into(),
                start: Some(1),
                end: Some(3),
                block: None,
                actor: "bot-a".into(),
            },
            Request::Status { json: true },
            Request::Stats {
                json: true,
                by: None,
                reset: false,
            },
        ];

        for req in requests {
            let async_resp = send_request(&workspace.dir, &req)
                .await
                .expect("async send_request");
            let client_root = workspace.dir.clone();
            let blocking_req = req.clone();
            let blocking_resp = tokio::task::spawn_blocking(move || {
                send_request_blocking(&client_root, &blocking_req)
            })
            .await
            .expect("join blocking client")
            .expect("blocking send_request_blocking");

            assert_eq!(blocking_resp.exit_code, async_resp.exit_code);
            assert_eq!(blocking_resp.output, async_resp.output);
            assert_eq!(blocking_resp.data, async_resp.data);
        }

        let shutdown_root = workspace.dir.clone();
        let shutdown_resp = tokio::task::spawn_blocking(move || {
            send_request_blocking(&shutdown_root, &Request::Shutdown)
        })
        .await
        .expect("join shutdown client")
        .expect("blocking shutdown");
        assert_eq!(shutdown_resp.exit_code, 0);

        daemon_task
            .await
            .expect("join daemon")
            .expect("daemon clean exit");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn metrics_only_find_and_peek_survive_daemon_restart_without_edits() {
        let workspace = TempWorkspace::new("metrics-only-restart");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");

        let daemon_root = workspace.dir.clone();
        let first_daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
        wait_for_socket(&sock_path).await;

        let find_resp = send_request(
            &workspace.dir,
            &Request::Find {
                pattern: "beta".into(),
                paths: vec![],
                max: 20,
                actor: "scout".into(),
            },
        )
        .await
        .expect("send find");
        assert_eq!(find_resp.exit_code, 0);

        let peek_resp = send_request(
            &workspace.dir,
            &Request::Peek {
                path: "demo.txt".into(),
                start: Some(1),
                end: Some(2),
                block: None,
                actor: "scout".into(),
            },
        )
        .await
        .expect("send peek");
        assert_eq!(peek_resp.exit_code, 0);

        let stop_resp = send_request(&workspace.dir, &Request::Shutdown)
            .await
            .expect("shutdown first");
        assert_eq!(stop_resp.exit_code, 0);
        first_daemon
            .await
            .expect("join first")
            .expect("first clean exit");

        let restart_root = workspace.dir.clone();
        let second_daemon = tokio::spawn(async move { run_daemon(restart_root).await });
        wait_for_socket(&sock_path).await;

        let stats_resp = send_request(
            &workspace.dir,
            &Request::Stats {
                json: true,
                by: None,
                reset: false,
            },
        )
        .await
        .expect("stats after restart");
        let parsed: serde_json::Value =
            serde_json::from_str(&stats_resp.output).expect("valid stats json");
        assert_eq!(parsed["totals"]["finds"], 1);
        assert_eq!(parsed["totals"]["peeks"], 1);
        assert_eq!(parsed["totals"]["edits"], 0);

        let stop_two = send_request(&workspace.dir, &Request::Shutdown)
            .await
            .expect("shutdown second");
        assert_eq!(stop_two.exit_code, 0);
        second_daemon
            .await
            .expect("join second")
            .expect("second clean exit");
    }

    async fn restart_daemon(root: &Path, sock_path: &Path) -> tokio::task::JoinHandle<Result<()>> {
        let stop_resp = send_request(root, &Request::Shutdown)
            .await
            .expect("send shutdown");
        assert_eq!(stop_resp.exit_code, 0);
        let restart_root = root.to_path_buf();
        let handle = tokio::spawn(async move { run_daemon(restart_root).await });
        wait_for_socket(sock_path).await;
        handle
    }

    fn conflict_beta_batch() -> Request {
        Request::Batch {
            ops: vec![EditOp::Replace {
                path: "demo.txt".into(),
                version: 1,
                start: Some(2),
                end: Some(2),
                start_match: Some("wrong-anchor".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "NOPE\n".into(),
            }],
            actor: "bot-a".into(),
            intent: "conflict".into(),
            diff: false,
            expect_subs: None,
        }
    }

    async fn run_lifecycle_mutations(root: &Path) {
        let peek = Request::Peek {
            path: "demo.txt".into(),
            start: Some(1),
            end: Some(2),
            block: None,
            actor: "bot-a".into(),
        };
        assert_eq!(send_request(root, &peek).await.expect("peek").exit_code, 0);
        let reset = Request::Stats {
            json: true,
            by: None,
            reset: true,
        };
        assert_eq!(
            send_request(root, &reset).await.expect("reset").exit_code,
            0
        );
        assert_eq!(
            send_request(root, &conflict_beta_batch())
                .await
                .expect("conflict")
                .exit_code,
            2
        );
        assert_eq!(
            send_request(root, &upper_beta_batch())
                .await
                .expect("batch")
                .exit_code,
            0
        );
        let undo = Request::Undo {
            tx_id: Some(1),
            actor: "bot-a".into(),
        };
        assert_eq!(send_request(root, &undo).await.expect("undo").exit_code, 0);
        let reload = Request::Reload {
            paths: vec!["demo.txt".into()],
        };
        assert_eq!(
            send_request(root, &reload).await.expect("reload").exit_code,
            0
        );
        assert_eq!(
            send_request(root, &upper_beta_batch())
                .await
                .expect("second batch")
                .exit_code,
            0
        );
        let commit = Request::Commit {
            paths: vec![],
            actor: "bot-a".into(),
            json: false,
        };
        assert_eq!(
            send_request(root, &commit).await.expect("commit").exit_code,
            0
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn incremental_persistence_preserves_reset_conflict_undo_commit_and_reload() {
        let workspace = TempWorkspace::new("incremental-lifecycle");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");

        let daemon_root = workspace.dir.clone();
        let first_daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
        wait_for_socket(&sock_path).await;

        run_lifecycle_mutations(&workspace.dir).await;

        let second_daemon = restart_daemon(&workspace.dir, &sock_path).await;
        first_daemon
            .await
            .expect("join first")
            .expect("first clean exit");

        let stats_resp = send_request(
            &workspace.dir,
            &Request::Stats {
                json: true,
                by: None,
                reset: false,
            },
        )
        .await
        .expect("stats after restart");
        let parsed: serde_json::Value =
            serde_json::from_str(&stats_resp.output).expect("stats json");
        assert_eq!(parsed["totals"]["peeks"], 0);
        assert_eq!(parsed["totals"]["rejected_edits"], 1);
        assert_eq!(parsed["totals"]["edits"], 2);
        assert_eq!(parsed["totals"]["commits"], 1);

        let stop_two = send_request(&workspace.dir, &Request::Shutdown)
            .await
            .expect("shutdown second");
        assert_eq!(stop_two.exit_code, 0);
        second_daemon
            .await
            .expect("join second")
            .expect("second clean exit");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn status_surfaces_persistence_error_in_text_and_json() {
        let workspace = TempWorkspace::new("persistence-error-status");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\n").expect("write demo");
        let db_path = db_path_for_root(&workspace.dir).expect("db path");
        let sqlite = SqliteStore::open(&db_path).expect("open sqlite");
        let sabotage = rusqlite::Connection::open(&db_path).expect("open sabotage conn");
        sabotage
            .execute_batch("DROP TABLE meta;")
            .expect("drop meta");

        let writer = StorageWriter::spawn(sqlite);
        let store = OsFileStore::new(&workspace.dir).expect("os store");
        let state = Arc::new(Mutex::new(DaemonState {
            workspace: Workspace::new(store),
            client_sessions: BTreeMap::new(),
        }));
        let (tx_events, _) = broadcast::channel::<StreamFrame>(16);

        let (batch_resp, _) = dispatch(&state, &writer, &tx_events, upper_beta_batch()).await;
        assert_eq!(batch_resp.exit_code, 0);
        writer.flush();

        let (json_resp, _) =
            dispatch(&state, &writer, &tx_events, Request::Status { json: true }).await;
        assert_eq!(json_resp.exit_code, 0);
        assert!(json_resp.data.expect("data")["persistence_error"].is_string());
        let parsed: serde_json::Value =
            serde_json::from_str(&json_resp.output).expect("valid status json");
        assert!(parsed["persistence_error"].is_string());

        let (text_resp, _) =
            dispatch(&state, &writer, &tx_events, Request::Status { json: false }).await;
        assert_eq!(text_resp.exit_code, 0);
        assert!(text_resp.output.contains("warning: persistence failed:"));

        sabotage
            .execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .expect("recreate meta");
        let peek = Request::Peek {
            path: "demo.txt".into(),
            start: Some(1),
            end: Some(2),
            block: None,
            actor: "bot-a".into(),
        };
        let (peek_resp, _) = dispatch(&state, &writer, &tx_events, peek).await;
        assert_eq!(peek_resp.exit_code, 0);
        writer.flush();

        let (recovered_json, _) =
            dispatch(&state, &writer, &tx_events, Request::Status { json: true }).await;
        assert!(
            recovered_json
                .data
                .expect("recovered data")
                .get("persistence_error")
                .is_none()
        );
        let (recovered_text, _) =
            dispatch(&state, &writer, &tx_events, Request::Status { json: false }).await;
        assert!(
            !recovered_text
                .output
                .contains("warning: persistence failed:")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn termination_signal_flushes_sqlite_and_removes_socket() {
        let workspace = TempWorkspace::new("signal-shutdown");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
        let db_path = db_path_for_root(&workspace.dir).expect("db path");
        let (sig_tx, sig_rx) = tokio::sync::oneshot::channel::<()>();

        let daemon_root = workspace.dir.clone();
        let daemon_task = tokio::spawn(async move {
            run_daemon_with_signal(daemon_root, async move {
                let _ = sig_rx.await;
            })
            .await
        });
        wait_for_socket(&sock_path).await;

        let batch_resp = send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("send batch");
        assert_eq!(batch_resp.exit_code, 0);

        sig_tx.send(()).expect("trigger termination signal");
        daemon_task
            .await
            .expect("join daemon")
            .expect("daemon clean exit on signal");

        assert!(
            !sock_path.exists(),
            "socket {} should be unlinked on termination signal",
            sock_path.display()
        );
        let snapshot = SqliteStore::open(&db_path)
            .expect("open sqlite after signal")
            .load_snapshot()
            .expect("load snapshot after signal")
            .expect("snapshot flushed on termination signal");
        assert_eq!(snapshot.next_tx_id, 2);
        assert_eq!(snapshot.tx_log.len(), 1);
        assert_eq!(snapshot.buffers.len(), 1);
        assert_eq!(snapshot.buffers[0].lines[1], "BETA");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn snapshot_and_client_state_persist_across_daemon_restart() {
        let workspace = TempWorkspace::new("snapshot-restart");
        fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
        let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");

        let root_first = workspace.dir.clone();
        let first_daemon = tokio::spawn(async move { run_daemon(root_first).await });
        wait_for_socket(&sock_path).await;

        assert_eq!(
            send_request(&workspace.dir, &upper_beta_batch())
                .await
                .expect("batch")
                .exit_code,
            0
        );
        let save_resp = send_request(
            &workspace.dir,
            &Request::PutClientState {
                session: "main".into(),
                state: serde_json::json!({"view_mode": "files", "scroll": 9}),
            },
        )
        .await
        .expect("put client state");
        assert_eq!(save_resp.exit_code, 0);

        // Negative checks: invalid session id and oversized payload return exit code 3.
        let bad_id = send_request(
            &workspace.dir,
            &Request::PutClientState {
                session: "bad id".into(),
                state: serde_json::json!({}),
            },
        )
        .await
        .expect("bad session id");
        assert_eq!(bad_id.exit_code, 3);

        let big_payload = send_request(
            &workspace.dir,
            &Request::PutClientState {
                session: "main".into(),
                state: serde_json::json!({"pad": "x".repeat(MAX_CLIENT_STATE_BYTES + 64)}),
            },
        )
        .await
        .expect("oversized payload");
        assert_eq!(big_payload.exit_code, 3);

        let _ = send_request(&workspace.dir, &Request::Shutdown).await;
        first_daemon.await.expect("join first").expect("clean exit");

        let root_second = workspace.dir.clone();
        let second_daemon = tokio::spawn(async move { run_daemon(root_second).await });
        wait_for_socket(&sock_path).await;

        let snap_resp = send_request(
            &workspace.dir,
            &Request::Snapshot {
                session: Some("main".into()),
                limit: 50,
                by: None,
            },
        )
        .await
        .expect("snapshot after restart");
        assert_eq!(snap_resp.exit_code, 0);
        let view: tx_domain::protocol::WorkspaceView =
            serde_json::from_value(snap_resp.data.expect("snapshot data")).expect("parse view");
        assert_eq!(view.state_seq, 2);
        assert_eq!(view.txs.len(), 1);
        assert_eq!(view.files.len(), 1);
        assert_eq!(view.client_state.expect("client state")["scroll"], 9);

        let _ = send_request(&workspace.dir, &Request::Shutdown).await;
        second_daemon
            .await
            .expect("join second")
            .expect("clean exit");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn lagged_subscriber_receives_events_lost_and_closes_without_affecting_other_clients() {
        let (tx_events, _) = broadcast::channel::<StreamFrame>(2);
        let slow_rx = tx_events.subscribe();
        let mut fast_rx = tx_events.subscribe();

        // Overflow slow_rx (capacity 2) with 6 frames while fast_rx drains each one.
        for seq in 1..=6 {
            let frame = StreamFrame::Event {
                seq,
                event: Event::TxReverted {
                    tx_id: seq,
                    actor: "bot".into(),
                },
            };
            let _ = tx_events.send(frame);
            let received = fast_rx.recv().await.expect("fast receiver stays caught up");
            assert!(matches!(received, StreamFrame::Event { seq: got, .. } if got == seq));
        }

        let (client_stream, server_stream) = UnixStream::pair().expect("unix stream pair");
        let (_, server_write) = server_stream.into_split();
        let (client_read, _) = client_stream.into_split();
        let mut slow_reader = BufReader::new(client_read);

        let streamer = tokio::spawn(stream_events(0, slow_rx, server_write));

        let started = read_stream_frame(&mut slow_reader)
            .await
            .expect("SubscriptionStarted frame");
        assert!(matches!(
            started,
            StreamFrame::SubscriptionStarted { seq: 0 }
        ));

        let lost = read_stream_frame(&mut slow_reader)
            .await
            .expect("EventsLost frame");
        assert!(matches!(lost, StreamFrame::EventsLost { missed: 4 }));

        assert!(
            read_stream_frame(&mut slow_reader).await.is_none(),
            "daemon must close lagged subscription after EventsLost"
        );
        streamer.await.expect("stream task exits cleanly");

        // Other subscribers on the same bus remain unaffected and receive new events.
        let _ = tx_events.send(StreamFrame::Event {
            seq: 7,
            event: Event::TxReverted {
                tx_id: 7,
                actor: "still-live".into(),
            },
        });
        let next = fast_rx.recv().await.expect("fast receiver still live");
        assert!(matches!(next, StreamFrame::Event { seq: 7, .. }));
    }
}
