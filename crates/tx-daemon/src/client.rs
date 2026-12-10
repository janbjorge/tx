use crate::framing::{decode_response, encode_frame};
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

pub fn connect_or_spawn_blocking(root: &Path) -> Result<StdUnixStream> {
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

pub async fn connect_or_spawn(root: &Path) -> Result<UnixStream> {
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
