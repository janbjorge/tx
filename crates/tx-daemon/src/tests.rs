use crate::client::{HelloVerdict, judge_hello};
use crate::client::{
    MAX_CONNECT_ATTEMPTS, respawn_due, retry_delay_ms, send_request_on_blocking_stream,
};
use crate::framing::{FramePayload, PROTOCOL_VERSION, decode_response, encode_frame};
use crate::handlers::{DaemonState, MAX_CLIENT_STATE_BYTES, dispatch};
use crate::server::{run_daemon_with_signal, stream_events};
use crate::socket::{
    bind_daemon_listener, current_uid, db_path_for_root, ensure_private_dir, socket_base_dir,
    socket_path_for_root,
};
use crate::storage::{MAX_CLIENT_SESSIONS, SqliteStore, StorageWriter};
use crate::{connect_or_spawn_blocking, run_daemon, send_request, send_request_blocking};
use anyhow::Result;
use std::fs;
use std::io::{BufRead, BufReader as StdBufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast};
use tx_app::{FINISHED_TX_LIMIT, OsFileStore, TxStatus, Workspace};
use tx_domain::protocol::{EditOp, Event, Request, Response, StreamFrame};

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempWorkspace {
    dir: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("tx-daemon-test-{tag}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp workspace");
        Self { dir }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        if let Ok(sock) = socket_path_for_root(&self.dir) {
            let mut lock = sock.clone();
            lock.set_extension("lock");
            for extension in ["db", "db-wal", "db-shm", "log"] {
                let _ = fs::remove_file(sock.with_extension(extension));
            }
            let _ = fs::remove_file(sock);
            let _ = fs::remove_file(lock);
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

    fs::set_permissions(&fresh_dir, fs::Permissions::from_mode(0o755)).expect("loosen permissions");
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
    let read_len = tokio::time::timeout(Duration::from_secs(2), sub_reader.read_line(&mut line))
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
    upper_beta_batch_at(1)
}

fn upper_beta_batch_at(version: u64) -> Request {
    Request::Batch {
        ops: vec![EditOp::Replace {
            path: "demo.txt".into(),
            version,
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

async fn send_request_on_stream(stream: UnixStream, req: &Request) -> Result<Response> {
    let stream = stream.into_std()?;
    stream.set_nonblocking(false)?;
    let req = req.clone();
    tokio::task::spawn_blocking(move || send_request_on_blocking_stream(stream, &req)).await?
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
        let blocking_resp =
            tokio::task::spawn_blocking(move || send_request_blocking(&client_root, &blocking_req))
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

// A search reads the live version without touching the peek counters.
async fn current_demo_version(root: &Path) -> u64 {
    let request = Request::Find {
        pattern: "beta".into(),
        paths: vec![],
        max: 1,
        actor: "bot-a".into(),
    };
    let resp = send_request(root, &request).await.expect("version lookup");
    let (_, tail) = resp
        .output
        .split_once("demo.txt@v")
        .expect("version in output");
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().expect("numeric version")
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
    let version = current_demo_version(root).await;
    assert_eq!(
        send_request(root, &upper_beta_batch_at(version))
            .await
            .expect("second batch")
            .exit_code,
        0
    );
    let commit = Request::Commit {
        paths: vec![],
        actor: "bot-a".into(),
        json: false,
        all: true,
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
    let parsed: serde_json::Value = serde_json::from_str(&stats_resp.output).expect("stats json");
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
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        Workspace::new(store),
        Vec::new(),
    )));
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

#[tokio::test(flavor = "current_thread")]
async fn put_client_state_evicts_oldest_sessions_from_ram_and_sqlite() {
    let workspace = TempWorkspace::new("client-session-eviction");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let sqlite = SqliteStore::open(&db_path).expect("open sqlite");
    let writer = StorageWriter::spawn(sqlite);
    let store = OsFileStore::new(&workspace.dir).expect("os store");
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        Workspace::new(store),
        Vec::new(),
    )));
    let (tx_events, _) = broadcast::channel::<StreamFrame>(16);

    let total = MAX_CLIENT_SESSIONS + 6;
    for index in 0..total {
        let req = Request::PutClientState {
            session: format!("sess-{index:03}"),
            state: serde_json::json!({"index": index}),
        };
        let (resp, _) = dispatch(&state, &writer, &tx_events, req).await;
        assert_eq!(resp.exit_code, 0);
    }
    writer.flush();

    let daemon = state.lock().await;
    assert_eq!(daemon.client_sessions.len(), MAX_CLIENT_SESSIONS);
    for index in 0..6 {
        assert!(
            !daemon
                .client_sessions
                .contains_key(&format!("sess-{index:03}"))
        );
    }
    for index in 6..total {
        assert!(
            daemon
                .client_sessions
                .contains_key(&format!("sess-{index:03}"))
        );
    }
    drop(daemon);

    let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");
    let row_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM client_sessions", [], |row| row.get(0))
        .expect("count client_sessions rows");
    assert_eq!(
        usize::try_from(row_count).expect("non-negative count"),
        MAX_CLIENT_SESSIONS
    );

    // Touching the oldest surviving session (sess-006) keeps it alive and evicts sess-007.
    let touch_req = Request::PutClientState {
        session: "sess-006".into(),
        state: serde_json::json!({"index": 6, "touched": true}),
    };
    let (touch_resp, _) = dispatch(&state, &writer, &tx_events, touch_req).await;
    assert_eq!(touch_resp.exit_code, 0);
    let extra_req = Request::PutClientState {
        session: "sess-070".into(),
        state: serde_json::json!({"index": 70}),
    };
    let (extra_resp, _) = dispatch(&state, &writer, &tx_events, extra_req).await;
    assert_eq!(extra_resp.exit_code, 0);
    writer.flush();

    let daemon = state.lock().await;
    assert!(daemon.client_sessions.contains_key("sess-006"));
    assert!(!daemon.client_sessions.contains_key("sess-007"));
    assert!(daemon.client_sessions.contains_key("sess-070"));
}

#[tokio::test(flavor = "current_thread")]
async fn peek_after_external_overwrite_deletes_stale_buffer_from_sqlite() {
    let workspace = TempWorkspace::new("peek-stale-buffer");
    let demo_path = workspace.dir.join("demo.txt");
    fs::write(&demo_path, "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");

    let daemon_root = workspace.dir.clone();
    let first_daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    assert_eq!(
        send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("batch")
            .exit_code,
        0
    );
    let commit = Request::Commit {
        paths: vec![],
        actor: "bot-a".into(),
        json: false,
        all: true,
    };
    assert_eq!(
        send_request(&workspace.dir, &commit)
            .await
            .expect("commit")
            .exit_code,
        0
    );

    fs::write(&demo_path, "external-one\nexternal-two\n").expect("external overwrite");
    let peek = Request::Peek {
        path: "demo.txt".into(),
        start: Some(1),
        end: Some(2),
        block: None,
        actor: "bot-a".into(),
    };
    let peek_resp = send_request(&workspace.dir, &peek).await.expect("peek");
    assert_eq!(peek_resp.exit_code, 0);
    assert!(peek_resp.output.contains("external-one"));

    let second_daemon = restart_daemon(&workspace.dir, &sock_path).await;
    first_daemon
        .await
        .expect("join first")
        .expect("first clean exit");

    let snapshot = SqliteStore::open(&db_path)
        .expect("open sqlite")
        .load_snapshot()
        .expect("load snapshot")
        .expect("snapshot exists");
    assert!(
        snapshot.buffers.is_empty(),
        "stale buffer must be deleted from SQLite, found: {:?}",
        snapshot.buffers
    );

    let _ = send_request(&workspace.dir, &Request::Shutdown).await;
    second_daemon
        .await
        .expect("join second")
        .expect("second clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn find_after_external_overwrite_deletes_stale_buffer_from_sqlite() {
    let workspace = TempWorkspace::new("find-stale-buffer");
    let demo_path = workspace.dir.join("demo.txt");
    fs::write(&demo_path, "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");

    let daemon_root = workspace.dir.clone();
    let first_daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    assert_eq!(
        send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("batch")
            .exit_code,
        0
    );
    let commit = Request::Commit {
        paths: vec![],
        actor: "bot-a".into(),
        json: false,
        all: true,
    };
    assert_eq!(
        send_request(&workspace.dir, &commit)
            .await
            .expect("commit")
            .exit_code,
        0
    );

    fs::write(&demo_path, "external-needle\n").expect("external overwrite");
    let find = Request::Find {
        pattern: "external-needle".into(),
        paths: vec![],
        max: 10,
        actor: "bot-a".into(),
    };
    let find_resp = send_request(&workspace.dir, &find).await.expect("find");
    assert_eq!(find_resp.exit_code, 0);
    assert!(find_resp.output.contains("external-needle"));

    let second_daemon = restart_daemon(&workspace.dir, &sock_path).await;
    first_daemon
        .await
        .expect("join first")
        .expect("first clean exit");

    let snapshot = SqliteStore::open(&db_path)
        .expect("open sqlite")
        .load_snapshot()
        .expect("load snapshot")
        .expect("snapshot exists");
    assert!(
        snapshot.buffers.is_empty(),
        "stale buffer must be deleted from SQLite after find, found: {:?}",
        snapshot.buffers
    );

    let _ = send_request(&workspace.dir, &Request::Shutdown).await;
    second_daemon
        .await
        .expect("join second")
        .expect("second clean exit");
}

#[test]
fn concurrent_dispatch_preserves_memory_to_sqlite_consistency() {
    let workspace = TempWorkspace::new("concurrent-dispatch");
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let sqlite = SqliteStore::open(&db_path).expect("open sqlite");
    let writer = Arc::new(StorageWriter::spawn(sqlite));
    let store = OsFileStore::new(&workspace.dir).expect("os store");
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        Workspace::new(store),
        Vec::new(),
    )));
    let (tx_events, _) = broadcast::channel::<StreamFrame>(64);

    let mut handles = Vec::new();
    for worker in 0..8_usize {
        let state = Arc::clone(&state);
        let writer = Arc::clone(&writer);
        let tx_events = tx_events.clone();
        handles.push(std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build worker runtime");
            runtime.block_on(async move {
                for step in 0..50_usize {
                    let put_req = Request::PutClientState {
                        session: "shared".into(),
                        state: serde_json::json!({"worker": worker, "step": step}),
                    };
                    let (put_resp, _) = dispatch(&state, &writer, &tx_events, put_req).await;
                    assert_eq!(put_resp.exit_code, 0);

                    let peek_req = Request::Peek {
                        path: "demo.txt".into(),
                        start: Some(1),
                        end: Some(2),
                        block: None,
                        actor: format!("bot-{worker}"),
                    };
                    let (peek_resp, _) = dispatch(&state, &writer, &tx_events, peek_req).await;
                    assert_eq!(peek_resp.exit_code, 0);
                }
            });
        }));
    }

    for handle in handles {
        handle.join().expect("join worker");
    }
    writer.flush();

    let daemon = state.blocking_lock();
    let memory_seq = daemon.workspace.state_seq();
    let memory_sessions = daemon.client_sessions.clone();
    drop(daemon);

    let reopened = SqliteStore::open(&db_path).expect("reopen sqlite");
    let snapshot = reopened
        .load_snapshot()
        .expect("load snapshot")
        .expect("snapshot exists");
    let persisted_sessions = reopened
        .load_client_sessions()
        .expect("load persisted sessions");
    assert_eq!(snapshot.state_seq, memory_seq);
    assert_eq!(persisted_sessions, memory_sessions);
}

#[tokio::test(flavor = "current_thread")]
async fn accepted_client_sending_batch_after_shutdown_is_rejected() {
    let workspace = TempWorkspace::new("shutdown-race");
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");

    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    // Connect and stay idle so the daemon accepts the socket before shutdown starts.
    let idle_stream = UnixStream::connect(&sock_path)
        .await
        .expect("connect idle client");
    tokio::time::sleep(Duration::from_millis(25)).await;

    let shutdown_resp = send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("shutdown request");
    assert_eq!(shutdown_resp.exit_code, 0);
    daemon_task
        .await
        .expect("join daemon")
        .expect("daemon clean exit");

    match send_request_on_stream(idle_stream, &upper_beta_batch()).await {
        Err(_) => {}
        Ok(resp) => {
            assert_eq!(
                resp.exit_code, 3,
                "post-shutdown request on already-accepted socket must fail with exit 3, got: {resp:?}"
            );
            assert!(
                resp.output.contains("shutting down"),
                "expected shutting down message, got: {:?}",
                resp.output
            );
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn failed_batch_after_external_overwrite_deletes_stale_buffer_from_sqlite() {
    let workspace = TempWorkspace::new("batch-stale-buffer");
    let demo_path = workspace.dir.join("demo.txt");
    fs::write(&demo_path, "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");

    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    assert_eq!(
        send_request(&workspace.dir, &upper_beta_batch())
            .await
            .expect("batch")
            .exit_code,
        0
    );
    let commit = Request::Commit {
        paths: vec![],
        actor: "bot-a".into(),
        json: false,
        all: true,
    };
    assert_eq!(
        send_request(&workspace.dir, &commit)
            .await
            .expect("commit")
            .exit_code,
        0
    );

    fs::write(&demo_path, "external-v1\n").expect("external overwrite");
    let stale_batch = Request::Batch {
        ops: vec![EditOp::Replace {
            path: "demo.txt".into(),
            version: 2,
            start: Some(1),
            end: Some(1),
            start_match: Some("alpha".into()),
            end_match: None,
            block: None,
            r#match: None,
            text: "ALPHA\n".into(),
        }],
        actor: "bot-a".into(),
        intent: "stale version after external overwrite".into(),
        diff: false,
        expect_subs: None,
    };
    let batch_resp = send_request(&workspace.dir, &stale_batch)
        .await
        .expect("stale batch");
    assert_ne!(batch_resp.exit_code, 0, "stale batch must fail");

    let _ = send_request(&workspace.dir, &Request::Shutdown).await;
    daemon_task
        .await
        .expect("join daemon")
        .expect("daemon clean exit");

    let snapshot = SqliteStore::open(&db_path)
        .expect("open sqlite")
        .load_snapshot()
        .expect("load snapshot")
        .expect("snapshot exists");
    assert!(
        snapshot.buffers.is_empty(),
        "stale buffer must be deleted from SQLite after failed batch, found: {:?}",
        snapshot.buffers
    );
}

#[tokio::test(flavor = "current_thread")]
async fn bind_daemon_listener_enforces_mutual_exclusion_on_stale_socket() {
    let workspace = TempWorkspace::new("bind-lock");
    let local_sock = workspace.dir.join("daemon.sock");

    // Create a stale socket file by binding and dropping a listener without unlinking.
    let stale = std::os::unix::net::UnixListener::bind(&local_sock).expect("bind stale socket");
    drop(stale);

    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for _ in 0..8_usize {
        let sock = local_sock.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            bind_daemon_listener(&sock).await.expect("bind attempt")
        }));
    }

    let mut winners = Vec::new();
    for handle in handles {
        if let Some(bound) = handle.await.expect("join bind task") {
            winners.push(bound);
        }
    }
    assert_eq!(
        winners.len(),
        1,
        "exactly one concurrent binder must win on a stale socket"
    );
    assert!(
        UnixStream::connect(&local_sock).await.is_ok(),
        "winning listener socket must remain reachable"
    );

    // Even if the socket file disappears while the lock is held, a second binder must not win.
    fs::remove_file(&local_sock).expect("remove socket while lock held");
    let second = bind_daemon_listener(&local_sock)
        .await
        .expect("second bind attempt");
    assert!(
        second.is_none(),
        "second bind must return None while first daemon holds lock"
    );
    drop(winners);
}

const TWO_STATEMENT_PROGRAM: &str = "\
replace {
  file demo.txt
  line
  where|beta
  with|BETA
}

delete {
  file other.txt
  line
  where|two
}
";

fn exec_request(program: &str) -> Request {
    Request::Exec {
        program: program.into(),
        actor: "bot-a".into(),
        intent: "exec test".into(),
        diff: false,
    }
}

fn write_exec_fixture(workspace: &TempWorkspace) {
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
    fs::write(workspace.dir.join("other.txt"), "one\ntwo\nthree\n").expect("write other");
}

async fn staged_lines(root: &Path, path: &str) -> Option<Vec<String>> {
    let resp = send_request(root, &Request::GetStagedFile { path: path.into() })
        .await
        .expect("get staged file");
    if resp.exit_code != 0 {
        return None;
    }
    let data = resp.data.expect("staged data");
    let lines = data["lines"].as_array().expect("lines array");
    Some(
        lines
            .iter()
            .map(|line| line.as_str().expect("line text").to_string())
            .collect(),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn exec_stages_program_leaves_disk_alone_and_commit_writes_it() {
    let workspace = TempWorkspace::new("exec-stage-commit");
    write_exec_fixture(&workspace);
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let resp = send_request(&workspace.dir, &exec_request(TWO_STATEMENT_PROGRAM))
        .await
        .expect("send exec");
    assert_eq!(resp.exit_code, 0, "{}", resp.output);

    assert_eq!(
        staged_lines(&workspace.dir, "demo.txt").await,
        Some(vec!["alpha".into(), "BETA".into(), "gamma".into()])
    );
    assert_eq!(
        staged_lines(&workspace.dir, "other.txt").await,
        Some(vec!["one".into(), "three".into()])
    );
    let demo_disk = fs::read_to_string(workspace.dir.join("demo.txt")).expect("read demo");
    assert_eq!(demo_disk, "alpha\nbeta\ngamma\n");
    let other_disk = fs::read_to_string(workspace.dir.join("other.txt")).expect("read other");
    assert_eq!(other_disk, "one\ntwo\nthree\n");

    let commit = Request::Commit {
        paths: vec![],
        actor: "bot-a".into(),
        json: false,
        all: true,
    };
    let commit_resp = send_request(&workspace.dir, &commit)
        .await
        .expect("send commit");
    assert_eq!(commit_resp.exit_code, 0, "{}", commit_resp.output);
    let demo_disk = fs::read_to_string(workspace.dir.join("demo.txt")).expect("read demo");
    assert_eq!(demo_disk, "alpha\nBETA\ngamma\n");
    let other_disk = fs::read_to_string(workspace.dir.join("other.txt")).expect("read other");
    assert_eq!(other_disk, "one\nthree\n");

    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("send shutdown");
    daemon_task
        .await
        .expect("join daemon")
        .expect("daemon clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn exec_rejections_use_exit_codes_and_stage_nothing() {
    let workspace = TempWorkspace::new("exec-rejections");
    write_exec_fixture(&workspace);
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let broken = send_request(
        &workspace.dir,
        &exec_request("replace {\n  file demo.txt\n"),
    )
    .await
    .expect("send broken exec");
    assert_eq!(broken.exit_code, 3, "{}", broken.output);
    assert!(broken.output.starts_with("error: "), "{}", broken.output);

    let ambiguous_program = "\
delete {
  file other.txt
  line
  where|three
}

delete {
  file demo.txt
  line
  where|a
}
";
    let ambiguous = send_request(&workspace.dir, &exec_request(ambiguous_program))
        .await
        .expect("send ambiguous exec");
    assert_eq!(ambiguous.exit_code, 2, "{}", ambiguous.output);
    let expected = [
        "error: `where|a` locates 3 lines of demo.txt@v1",
        "  --> program:10",
        "   |",
        "10 |   where|a",
        "   |         ^ must locate exactly 1 line",
        "note: the lines that contain it",
        "1|alpha",
        "2|beta",
        "3|gamma",
        "help: write text that only one of these lines contains",
        "",
        "error: program rejected with 1 error; nothing staged",
        "",
    ]
    .join("\n");
    assert_eq!(ambiguous.output, expected);

    let missing_program = "delete {\n  file nope.txt\n  line\n  where|x\n}\n";
    let missing = send_request(&workspace.dir, &exec_request(missing_program))
        .await
        .expect("send missing exec");
    assert_eq!(missing.exit_code, 3, "{}", missing.output);
    assert!(
        missing
            .output
            .starts_with("error: file nope.txt does not exist\n --> program:2\n"),
        "{}",
        missing.output
    );

    assert_eq!(staged_lines(&workspace.dir, "demo.txt").await, None);
    assert_eq!(staged_lines(&workspace.dir, "other.txt").await, None);

    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("send shutdown");
    daemon_task
        .await
        .expect("join daemon")
        .expect("daemon clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn exec_broadcasts_tx_applied_event_like_a_batch() {
    let workspace = TempWorkspace::new("exec-events");
    write_exec_fixture(&workspace);
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    let (mut sub_reader, initial_seq) = subscribe_to_socket(&sock_path).await;

    let resp = send_request(&workspace.dir, &exec_request(TWO_STATEMENT_PROGRAM))
        .await
        .expect("send exec");
    assert_eq!(resp.exit_code, 0, "{}", resp.output);

    let received = read_events(&mut sub_reader, initial_seq, 2).await;
    let Event::TxApplied { tx } = &received[0] else {
        panic!("expected TxApplied, got {:?}", received[0]);
    };
    assert_eq!(tx.actor, "bot-a");
    assert!(tx.diff.contains("-beta\n+BETA\n"));
    assert!(tx.diff.contains("-two\n"));
    assert!(matches!(received[1], Event::StatsUpdated { .. }));

    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("send shutdown");
    daemon_task
        .await
        .expect("join daemon")
        .expect("daemon clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn exec_staged_state_and_metrics_survive_daemon_restart() {
    let workspace = TempWorkspace::new("exec-restart");
    write_exec_fixture(&workspace);
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let first_daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let resp = send_request(&workspace.dir, &exec_request(TWO_STATEMENT_PROGRAM))
        .await
        .expect("send exec");
    assert_eq!(resp.exit_code, 0, "{}", resp.output);

    let second_daemon = restart_daemon(&workspace.dir, &sock_path).await;
    first_daemon
        .await
        .expect("join first")
        .expect("first clean exit");

    assert_eq!(
        staged_lines(&workspace.dir, "demo.txt").await,
        Some(vec!["alpha".into(), "BETA".into(), "gamma".into()])
    );
    let stats = send_request(
        &workspace.dir,
        &Request::Stats {
            json: true,
            by: None,
            reset: false,
        },
    )
    .await
    .expect("stats after restart");
    let parsed: serde_json::Value = serde_json::from_str(&stats.output).expect("stats json");
    assert_eq!(parsed["totals"]["edits"], 1);

    let undo = Request::Undo {
        tx_id: None,
        actor: "bot-a".into(),
    };
    let undo_resp = send_request(&workspace.dir, &undo).await.expect("undo");
    assert_eq!(undo_resp.exit_code, 0, "{}", undo_resp.output);

    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("send shutdown");
    second_daemon
        .await
        .expect("join second")
        .expect("second clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn commit_reply_waits_for_sqlite_write() {
    let workspace = TempWorkspace::new("commit-durable");
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let writer = StorageWriter::spawn(SqliteStore::open(&db_path).expect("open sqlite"));
    let store = OsFileStore::new(&workspace.dir).expect("os store");
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        Workspace::new(store),
        Vec::new(),
    )));
    let (tx_events, _) = broadcast::channel::<StreamFrame>(16);

    // A held write lock keeps the writer busy until the flag flips.
    let lock = rusqlite::Connection::open(&db_path).expect("open raw sqlite");
    lock.execute_batch("BEGIN IMMEDIATE")
        .expect("hold write lock");
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released_flag = Arc::clone(&released);
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        released_flag.store(true, Ordering::SeqCst);
        lock.execute_batch("COMMIT").expect("release write lock");
    });

    let (batch_resp, _) = dispatch(&state, &writer, &tx_events, upper_beta_batch()).await;
    assert_eq!(batch_resp.exit_code, 0);
    let commit = Request::Commit {
        paths: Vec::new(),
        actor: "bot-a".into(),
        json: false,
        all: true,
    };
    let (commit_resp, _) = dispatch(&state, &writer, &tx_events, commit).await;
    assert_eq!(commit_resp.exit_code, 0);
    assert!(
        released.load(Ordering::SeqCst),
        "commit replied before the writer could reach SQLite"
    );
    holder.join().expect("join holder");

    let snapshot = SqliteStore::open(&db_path)
        .expect("reopen sqlite")
        .load_snapshot()
        .expect("load snapshot")
        .expect("snapshot present");
    assert_eq!(snapshot.tx_log.len(), 1);
    assert_eq!(snapshot.tx_log[0].status, tx_app::TxStatus::Committed);
}

#[test]
fn spawn_failure_error_names_daemon_log() {
    let workspace = TempWorkspace::new("spawn-failure");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let log_path = sock_path.with_extension("log");

    // The test binary rejects the daemon arguments, so no daemon ever binds.
    let err = connect_or_spawn_blocking(&workspace.dir).expect_err("daemon cannot start");

    let message = format!("{err:#}");
    assert!(
        message.contains(&log_path.display().to_string()),
        "error must name the daemon log: {message}"
    );
    assert!(log_path.exists(), "daemon stderr log must exist");
}

#[test]
fn temp_workspace_drop_removes_database_files() {
    let workspace = TempWorkspace::new("drop-cleanup");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    drop(SqliteStore::open(&db_path).expect("open sqlite"));
    let sidecars = [
        db_path.with_extension("db-wal"),
        db_path.with_extension("db-shm"),
    ];
    for sidecar in &sidecars {
        fs::write(sidecar, "").expect("write sidecar");
    }

    drop(workspace);

    assert!(!db_path.exists(), "database file must be removed");
    for sidecar in &sidecars {
        assert!(!sidecar.exists(), "{} must be removed", sidecar.display());
    }
}

async fn dispatch_batch_then_commit(tag: &str, sabotage: bool) -> (Response, Response) {
    let workspace = TempWorkspace::new(tag);
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\n").expect("write demo");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let sqlite = SqliteStore::open(&db_path).expect("open sqlite");
    if sabotage {
        rusqlite::Connection::open(&db_path)
            .expect("open sabotage conn")
            .execute_batch("DROP TABLE meta;")
            .expect("drop meta");
    }
    let writer = StorageWriter::spawn(sqlite);
    let store = OsFileStore::new(&workspace.dir).expect("os store");
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        Workspace::new(store),
        Vec::new(),
    )));
    let (tx_events, _) = broadcast::channel::<StreamFrame>(16);
    let (batch, _) = dispatch(&state, &writer, &tx_events, upper_beta_batch()).await;
    let commit = Request::Commit {
        paths: Vec::new(),
        actor: "bot-a".into(),
        json: false,
        all: true,
    };
    let (committed, _) = dispatch(&state, &writer, &tx_events, commit).await;
    (batch, committed)
}

#[tokio::test(flavor = "current_thread")]
async fn state_changing_replies_carry_persistence_error() {
    let (batch, committed) = dispatch_batch_then_commit("warn-failed-write", true).await;
    assert_eq!(batch.exit_code, 0);
    assert_eq!(committed.exit_code, 0);
    assert!(committed.output.contains("warning: persistence failed:"));
}

#[tokio::test(flavor = "current_thread")]
async fn state_changing_replies_stay_clean_without_persistence_error() {
    let (batch, committed) = dispatch_batch_then_commit("warn-healthy-write", false).await;
    assert!(!batch.output.contains("persistence failed"));
    assert!(!committed.output.contains("persistence failed"));
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_fails_when_final_flush_fails() {
    let workspace = TempWorkspace::new("shutdown-flush-fails");
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let daemon_root = workspace.dir.clone();
    let daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;
    rusqlite::Connection::open(&db_path)
        .expect("open sabotage conn")
        .execute_batch("DROP TABLE meta;")
        .expect("drop meta");
    send_request(&workspace.dir, &upper_beta_batch())
        .await
        .expect("send batch");

    let stop = send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("shutdown");
    assert!(stop.output.contains("warning: persistence failed:"));
    assert_eq!(stop.exit_code, 3, "shutdown must report the lost flush");
    let result = daemon.await.expect("join daemon");
    assert!(result.is_err(), "lost final flush must fail the daemon");
}

fn exec_append(path: &str) -> Request {
    Request::Exec {
        program: format!("insert {{\n  file {path}\n  after last line\n  with|x\n}}\n"),
        actor: "bot-a".into(),
        intent: "append".into(),
        diff: false,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn tx_dropped_by_the_log_cap_does_not_stay_staged_in_sqlite() {
    let workspace = TempWorkspace::new("cap-dropped-staged");
    for name in ["a.txt", "b.txt"] {
        fs::write(workspace.dir.join(name), "start\n").expect("write file");
    }
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let writer = StorageWriter::spawn(SqliteStore::open(&db_path).expect("open sqlite"));
    let store = OsFileStore::new(&workspace.dir).expect("os store");
    let state = Arc::new(Mutex::new(DaemonState::from_ordered_sessions(
        Workspace::new(store),
        Vec::new(),
    )));
    let (tx_events, _) = broadcast::channel::<StreamFrame>(16);
    let commit = |path: &str| Request::Commit {
        paths: vec![path.into()],
        actor: "bot-a".into(),
        json: false,
        all: true,
    };

    dispatch(&state, &writer, &tx_events, exec_append("a.txt")).await;
    for _ in 0..=FINISHED_TX_LIMIT {
        dispatch(&state, &writer, &tx_events, exec_append("b.txt")).await;
        dispatch(&state, &writer, &tx_events, commit("b.txt")).await;
    }
    dispatch(&state, &writer, &tx_events, commit("a.txt")).await;

    let snapshot = SqliteStore::open(&db_path)
        .expect("reopen sqlite")
        .load_snapshot()
        .expect("load snapshot")
        .expect("snapshot exists");
    let staged = snapshot
        .tx_log
        .iter()
        .filter(|record| record.status == TxStatus::Staged)
        .count();
    assert_eq!(staged, 0, "a committed tx must not restore as staged");
}

async fn raw_reply(sock_path: &Path, bytes: &[u8]) -> Response {
    let mut stream = UnixStream::connect(sock_path)
        .await
        .expect("connect raw client");
    stream.write_all(bytes).await.expect("write raw request");
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .await
        .expect("read reply");
    decode_response(&line).expect("daemon must reply, not close")
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_utf8_request_gets_exit_3_reply_and_daemon_keeps_serving() {
    let workspace = TempWorkspace::new("bad-utf8");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let bad = raw_reply(&sock_path, b"\xff\xfe\n").await;
    assert_eq!(bad.exit_code, 3);
    assert!(
        bad.output.contains("invalid utf-8"),
        "got: {:?}",
        bad.output
    );

    let good = send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("valid request after bad one");
    assert_eq!(good.exit_code, 0);
    daemon_task.await.expect("join daemon").expect("clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn oversized_request_gets_size_error_reply_on_both_clients() {
    let workspace = TempWorkspace::new("oversize");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let huge = Request::Exec {
        program: "x".repeat(20 * 1024 * 1024),
        actor: "a".into(),
        intent: String::new(),
        diff: false,
    };
    let async_resp = send_request(&workspace.dir, &huge)
        .await
        .expect("async client must return the daemon reply");
    assert_eq!(async_resp.exit_code, 3);
    assert!(async_resp.output.contains("exceeds maximum size"));

    let client_root = workspace.dir.clone();
    let blocking_resp =
        tokio::task::spawn_blocking(move || send_request_blocking(&client_root, &huge))
            .await
            .expect("join blocking client")
            .expect("blocking client must return the daemon reply");
    assert_eq!(blocking_resp.exit_code, 3);
    assert!(blocking_resp.output.contains("exceeds maximum size"));

    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("shutdown");
    daemon_task.await.expect("join daemon").expect("clean exit");
}

#[test]
fn lost_spawn_is_retried_a_bounded_number_of_times() {
    assert!(!respawn_due(0), "the first spawn already happened");
    assert!(!respawn_due(1));
    assert!(respawn_due(10), "a later retry must spawn again");
    let spawns = (0..MAX_CONNECT_ATTEMPTS)
        .filter(|&attempt| respawn_due(attempt))
        .count();
    assert!((1..=5).contains(&spawns), "got {spawns} respawns");
}

fn hello_bytes(version: &str) -> Vec<u8> {
    let hello = Request::Hello {
        version: version.to_owned(),
    };
    encode_frame(&hello).expect("encode hello")
}

#[tokio::test(flavor = "current_thread")]
async fn hello_with_same_version_is_accepted_and_daemon_keeps_running() {
    let workspace = TempWorkspace::new("hello-match");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let resp = raw_reply(&sock_path, &hello_bytes(PROTOCOL_VERSION)).await;
    assert_eq!(resp.exit_code, 0);
    assert!(
        sock_path.exists(),
        "a matching hello must not stop the daemon"
    );

    let status = send_request(&workspace.dir, &Request::Status { json: false })
        .await
        .expect("status after hello");
    assert_eq!(status.exit_code, 0);
    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("shutdown");
    daemon_task.await.expect("join daemon").expect("clean exit");
}

#[tokio::test(flavor = "current_thread")]
async fn hello_with_other_version_replies_error_and_stops_daemon() {
    let workspace = TempWorkspace::new("hello-mismatch");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;

    let resp = raw_reply(&sock_path, &hello_bytes("0.0.0-other")).await;
    assert_eq!(resp.exit_code, 3);
    assert!(
        resp.output.contains("does not match"),
        "got: {:?}",
        resp.output
    );
    daemon_task.await.expect("join daemon").expect("clean exit");
    assert!(!sock_path.exists(), "a mismatched daemon must stop");
}

#[test]
fn judge_hello_accepts_current_and_never_allows_a_shutdown() {
    let verdict = |output: &str, exit_code| judge_hello(Ok(Response::err(exit_code, output)));
    let old = "invalid protocol request: unknown variant `hello`, expected one of `find`\n";
    let err = verdict(old, 3).expect_err("old daemon is an error");
    assert!(err.to_string().contains("does not match"), "got: {err}");
    let stopping = "tx daemon 1 does not match client 2; daemon stopped\n";
    assert_eq!(
        verdict(stopping, 3).expect("stopping"),
        HelloVerdict::Stopping
    );
    assert_eq!(
        verdict("tx daemon 1\n", 0).expect("ok"),
        HelloVerdict::Current
    );
    assert!(verdict("daemon is shutting down\n", 3).is_err());
    assert!(judge_hello(Err(anyhow::anyhow!("timed out"))).is_err());
}

// A fake pre-0.2 daemon: it answers every request as an unknown `hello`.
fn fake_old_daemon(
    sock_path: &Path,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<Vec<String>> {
    let listener = std::os::unix::net::UnixListener::bind(sock_path).expect("bind fake daemon");
    listener.set_nonblocking(true).expect("nonblocking");
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_nonblocking(false).expect("blocking stream");
            let mut line = String::new();
            StdBufReader::new(&stream)
                .read_line(&mut line)
                .expect("read request");
            seen.push(line);
            let reply = Response::err(3, "invalid protocol request: unknown variant `hello`\n");
            (&stream)
                .write_all(&encode_frame(&reply).expect("encode"))
                .expect("write reply");
        }
        seen
    })
}

#[test]
fn client_returns_an_error_and_sends_no_shutdown_to_an_old_daemon() {
    let workspace = TempWorkspace::new("old-daemon");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let stop = Arc::new(AtomicBool::new(false));
    let fake = fake_old_daemon(&sock_path, Arc::clone(&stop));

    let result = connect_or_spawn_blocking(&workspace.dir);
    stop.store(true, Ordering::SeqCst);
    let seen = fake.join().expect("join fake daemon");

    let err = result.expect_err("an old daemon is a version error");
    assert!(err.to_string().contains("does not match"), "got: {err}");
    assert_eq!(
        seen.len(),
        1,
        "only the hello may reach the daemon: {seen:?}"
    );
    assert!(seen[0].contains("hello"), "got: {seen:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn version_switch_reports_a_failed_final_flush_to_the_client() {
    let workspace = TempWorkspace::new("hello-flush-fails");
    fs::write(workspace.dir.join("demo.txt"), "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let db_path = db_path_for_root(&workspace.dir).expect("db path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;
    rusqlite::Connection::open(&db_path)
        .expect("open sabotage conn")
        .execute_batch("DROP TABLE meta;")
        .expect("drop meta");
    send_request(&workspace.dir, &upper_beta_batch())
        .await
        .expect("send batch");

    let resp = raw_reply(&sock_path, &hello_bytes("0.0.0-other")).await;
    let err = judge_hello(Ok(resp)).expect_err("a lost flush is an error");
    assert!(err.to_string().contains("persistence failed"), "got: {err}");
    assert!(daemon_task.await.expect("join daemon").is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn commit_with_an_unknown_field_is_rejected_and_writes_nothing() {
    let workspace = TempWorkspace::new("unknown-field");
    let demo = workspace.dir.join("demo.txt");
    fs::write(&demo, "alpha\nbeta\ngamma\n").expect("write demo");
    let sock_path = socket_path_for_root(&workspace.dir).expect("socket path");
    let daemon_root = workspace.dir.clone();
    let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
    wait_for_socket(&sock_path).await;
    send_request(&workspace.dir, &upper_beta_batch())
        .await
        .expect("send batch");

    let line = b"{\"type\":\"commit\",\"paths\":[],\"actor\":\"a\",\"dry_run\":true}\n";
    let resp = raw_reply(&sock_path, line).await;
    assert_eq!(resp.exit_code, 3, "got: {:?}", resp.output);
    assert!(resp.output.contains("dry_run"), "got: {:?}", resp.output);
    assert_eq!(
        fs::read_to_string(&demo).expect("read"),
        "alpha\nbeta\ngamma\n"
    );

    send_request(&workspace.dir, &Request::Shutdown)
        .await
        .expect("shutdown");
    daemon_task.await.expect("join daemon").expect("clean exit");
}

#[test]
fn connect_retries_outlast_the_worst_case_final_flush() {
    // Two sqlite busy waits of 5 s each hold the daemon lock after the socket is gone.
    let worst_flush_ms = 2 * 5_000;
    let total_ms: u64 = (0..MAX_CONNECT_ATTEMPTS).map(retry_delay_ms).sum();
    assert!(
        total_ms > worst_flush_ms,
        "clients give up after {total_ms} ms"
    );
}
