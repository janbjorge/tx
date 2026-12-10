use crate::framing::{PROTOCOL_VERSION, decode_response, encode_frame};
use crate::socket::socket_path_for_root;
use anyhow::{Context, Result, anyhow};
use std::fs;
use std::io::{BufRead, BufReader as StdBufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tx_domain::protocol::{Request, Response};

pub(crate) const MAX_CONNECT_ATTEMPTS: usize = 60;

pub(crate) fn retry_delay_ms(attempt: usize) -> u64 {
    match attempt {
        0..=4 => 2,
        5..=9 => 5,
        10..=19 => 10,
        _ => 25,
    }
}

const RESPAWN_EVERY_ATTEMPTS: usize = 10;

// A daemon that is shutting down keeps its lock after it removes the socket.
// A daemon spawned in that window sees the lock and exits, so spawn another.
pub(crate) fn respawn_due(attempt: usize) -> bool {
    attempt > 0 && attempt.is_multiple_of(RESPAWN_EVERY_ATTEMPTS)
}

fn log_path_for_socket(sock_path: &Path) -> PathBuf {
    sock_path.with_extension("log")
}

fn timeout_error(sock_path: &Path) -> anyhow::Error {
    anyhow!(
        "timed out waiting for tx daemon at {}; its errors are in {}",
        sock_path.display(),
        log_path_for_socket(sock_path).display()
    )
}

fn spawn_daemon(root: &Path, sock_path: &Path) -> Result<()> {
    let exe = std::env::current_exe().context("cannot locate current tx binary")?;
    let canonical = fs::canonicalize(root)?;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path_for_socket(sock_path))
        .context("cannot open tx daemon log")?;
    // Agent tool runners kill the whole process group when a shell call ends.
    // A separate group keeps the daemon and its session metrics alive across calls.
    Command::new(exe)
        .arg("__daemon")
        .arg("--root")
        .arg(&canonical)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .process_group(0)
        .spawn()
        .context("failed to auto-spawn tx daemon")?;
    Ok(())
}

fn hello_request() -> Request {
    Request::Hello {
        version: PROTOCOL_VERSION.to_owned(),
    }
}

fn mismatch_error() -> anyhow::Error {
    anyhow!("tx daemon does not match this tx {PROTOCOL_VERSION}; run `tx shutdown` and try again")
}

#[derive(Debug, PartialEq)]
pub(crate) enum HelloVerdict {
    Current,
    /// The daemon does not know `hello`. Only this answer allows a shutdown.
    Outdated,
    /// The daemon has another version and stops itself.
    Stopping,
}

// Stop a daemon only on a definite answer. An I/O error, a timeout, or a busy
// daemon must never stop a current daemon that other agents use.
pub(crate) fn judge_hello(reply: Result<Response>) -> Result<HelloVerdict> {
    let resp = reply?;
    if resp.exit_code == 0 {
        return Ok(HelloVerdict::Current);
    }
    if resp.output.contains("unknown variant `hello`") {
        return Ok(HelloVerdict::Outdated);
    }
    if resp.output.contains("does not match client") {
        return Ok(HelloVerdict::Stopping);
    }
    Err(anyhow!(
        "tx daemon refused the version check: {}",
        resp.output.trim_end()
    ))
}

fn hello_verdict_blocking(root: &Path) -> Result<HelloVerdict> {
    let stream = connect_unchecked_blocking(root)?;
    judge_hello(send_request_on_blocking_stream(stream, &hello_request()))
}

/// Connect to a daemon of this client version. An old daemon is stopped
/// and one new daemon is started, so guard fields in a request are never lost.
pub fn connect_or_spawn_blocking(root: &Path) -> Result<StdUnixStream> {
    let verdict = hello_verdict_blocking(root)?;
    if verdict == HelloVerdict::Current {
        return connect_unchecked_blocking(root);
    }
    if verdict == HelloVerdict::Outdated {
        let sock_path = socket_path_for_root(root)?;
        if let Ok(stream) = StdUnixStream::connect(&sock_path) {
            let _ = send_request_on_blocking_stream(stream, &Request::Shutdown);
        }
    }
    if hello_verdict_blocking(root)? == HelloVerdict::Current {
        return connect_unchecked_blocking(root);
    }
    Err(mismatch_error())
}

fn connect_unchecked_blocking(root: &Path) -> Result<StdUnixStream> {
    let sock_path = socket_path_for_root(root)?;
    if let Ok(stream) = StdUnixStream::connect(&sock_path) {
        return Ok(stream);
    }

    spawn_daemon(root, &sock_path)?;

    for attempt in 0..MAX_CONNECT_ATTEMPTS {
        if respawn_due(attempt) {
            spawn_daemon(root, &sock_path)?;
        }
        std::thread::sleep(Duration::from_millis(retry_delay_ms(attempt)));
        if let Ok(stream) = StdUnixStream::connect(&sock_path) {
            return Ok(stream);
        }
    }

    Err(timeout_error(&sock_path))
}

// The daemon replies and closes while an oversized request is still in flight.
// The write then fails, but the reply is already waiting to be read.
fn reply_may_follow(err: std::io::Error) -> Result<()> {
    match err.kind() {
        ErrorKind::BrokenPipe | ErrorKind::ConnectionReset => Ok(()),
        _ => Err(err.into()),
    }
}

pub(crate) fn send_request_on_blocking_stream(
    mut stream: StdUnixStream,
    req: &Request,
) -> Result<Response> {
    let bytes = encode_frame(req)?;
    if let Err(err) = stream.write_all(&bytes).and_then(|()| stream.flush()) {
        reply_may_follow(err)?;
    }

    let mut reader = StdBufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    decode_response(&line)
}

pub fn send_request_blocking(root: &Path, req: &Request) -> Result<Response> {
    let stream = connect_or_spawn_blocking(root)?;
    send_request_on_blocking_stream(stream, req)
}

async fn hello_verdict(root: &Path) -> Result<HelloVerdict> {
    let stream = connect_unchecked(root).await?;
    judge_hello(send_request_on_stream(stream, &hello_request()).await)
}

/// Connect to a daemon of this client version. See [`connect_or_spawn_blocking`].
pub async fn connect_or_spawn(root: &Path) -> Result<UnixStream> {
    let verdict = hello_verdict(root).await?;
    if verdict == HelloVerdict::Current {
        return connect_unchecked(root).await;
    }
    if verdict == HelloVerdict::Outdated {
        let sock_path = socket_path_for_root(root)?;
        if let Ok(stream) = UnixStream::connect(&sock_path).await {
            let _ = send_request_on_stream(stream, &Request::Shutdown).await;
        }
    }
    if hello_verdict(root).await? == HelloVerdict::Current {
        return connect_unchecked(root).await;
    }
    Err(mismatch_error())
}

async fn connect_unchecked(root: &Path) -> Result<UnixStream> {
    let sock_path = socket_path_for_root(root)?;
    if let Ok(stream) = UnixStream::connect(&sock_path).await {
        return Ok(stream);
    }

    spawn_daemon(root, &sock_path)?;

    for attempt in 0..MAX_CONNECT_ATTEMPTS {
        if respawn_due(attempt) {
            spawn_daemon(root, &sock_path)?;
        }
        tokio::time::sleep(Duration::from_millis(retry_delay_ms(attempt))).await;
        if let Ok(stream) = UnixStream::connect(&sock_path).await {
            return Ok(stream);
        }
    }

    Err(timeout_error(&sock_path))
}

pub(crate) async fn send_request_on_stream(stream: UnixStream, req: &Request) -> Result<Response> {
    let (read_half, mut write_half) = stream.into_split();
    let bytes = encode_frame(req)?;
    let write_result = async {
        write_half.write_all(&bytes).await?;
        write_half.flush().await
    }
    .await;
    if let Err(err) = write_result {
        reply_may_follow(err)?;
    }

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    decode_response(&line)
}

pub async fn send_request(root: &Path, req: &Request) -> Result<Response> {
    let stream = connect_or_spawn(root).await?;
    send_request_on_stream(stream, req).await
}
