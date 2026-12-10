use crate::{FocusPane, MAX_WATCH_TXS, WatchState, apply_event};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tx_daemon::{connect_or_spawn, send_request};
use tx_domain::protocol::{Event, FocusInfo, Request, StreamFrame, WorkspaceView};

use crate::files_view::{FileRightMode, ViewMode};

const INITIAL_BACKOFF_MS: u64 = 100;
const MAX_BACKOFF_MS: u64 = 2_000;
const SESSION_SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
pub(crate) const MAX_STREAM_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TuiSessionState {
    pub view_mode: ViewMode,
    pub file_right_mode: FileRightMode,
    pub focus: FocusPane,
    pub follow: bool,
    pub selected_tx_id: Option<u64>,
    pub selected_file_path: Option<String>,
    pub scroll: usize,
    pub file_scroll: usize,
    pub search_query: String,
}

pub(crate) enum SyncMessage {
    Resynced {
        snapshot: Box<WorkspaceView>,
        buffered_events: Vec<Event>,
    },
    LiveEvent(Event),
    Disconnected {
        reason: String,
    },
}

pub(crate) struct FrameReader<Reader = OwnedReadHalf> {
    reader: BufReader<Reader>,
    buf: Vec<u8>,
}

impl<Reader: AsyncRead + Unpin> FrameReader<Reader> {
    pub(crate) fn new(inner: Reader) -> Self {
        Self {
            reader: BufReader::new(inner),
            buf: Vec::new(),
        }
    }

    pub(crate) async fn next_frame(&mut self) -> Result<Option<StreamFrame>> {
        self.next_frame_with_limit(MAX_STREAM_FRAME_BYTES).await
    }

    pub(crate) async fn next_frame_with_limit(
        &mut self,
        max_bytes: usize,
    ) -> Result<Option<StreamFrame>> {
        loop {
            let chunk = self.reader.fill_buf().await?;
            if chunk.is_empty() {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                let raw = std::mem::take(&mut self.buf);
                let frame: StreamFrame = serde_json::from_slice(&raw)?;
                return Ok(Some(frame));
            }
            if let Some(newline_pos) = chunk.iter().position(|&byte| byte == b'\n') {
                let take_len = newline_pos + 1;
                if self.buf.len().saturating_add(take_len) > max_bytes {
                    self.buf.clear();
                    return Err(anyhow!("stream frame exceeds maximum size"));
                }
                self.buf.extend_from_slice(&chunk[..take_len]);
                self.reader.consume(take_len);
                let raw = std::mem::take(&mut self.buf);
                let frame: StreamFrame = serde_json::from_slice(&raw)?;
                return Ok(Some(frame));
            }
            let chunk_len = chunk.len();
            if self.buf.len().saturating_add(chunk_len) > max_bytes {
                self.buf.clear();
                return Err(anyhow!("stream frame exceeds maximum size"));
            }
            self.buf.extend_from_slice(chunk);
            self.reader.consume(chunk_len);
        }
    }
}

pub(crate) struct SyncReader {
    frames: FrameReader<OwnedReadHalf>,
    snapshot_seq: u64,
    passed_snapshot: bool,
}

pub(crate) struct InitialSync {
    pub reader: SyncReader,
    pub snapshot: WorkspaceView,
    pub buffered_events: Vec<Event>,
    pub next_expected_seq: u64,
}

pub(crate) struct SessionSaver {
    session: String,
    last_saved: Option<TuiSessionState>,
    failed_state: Option<TuiSessionState>,
    deadline: Option<Instant>,
}

impl SessionSaver {
    pub(crate) fn new(session: String, initial: TuiSessionState) -> Self {
        Self {
            session,
            last_saved: Some(initial),
            failed_state: None,
            deadline: None,
        }
    }

    pub(crate) fn mark_if_changed(&mut self, current: &TuiSessionState) {
        if self.last_saved.as_ref() == Some(current) || self.failed_state.as_ref() == Some(current)
        {
            return;
        }
        if self.deadline.is_none() {
            self.deadline = Some(Instant::now() + SESSION_SAVE_DEBOUNCE);
        }
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(crate) async fn flush_now(&mut self, root: &Path, current: &TuiSessionState) {
        self.deadline = None;
        if self.last_saved.as_ref() == Some(current) {
            self.failed_state = None;
            return;
        }
        if save_client_state(root, &self.session, current).await {
            self.last_saved = Some(current.clone());
            self.failed_state = None;
        } else {
            self.failed_state = Some(current.clone());
        }
    }

    pub(crate) fn pause_until_reconnect(&mut self, current: &TuiSessionState) {
        self.deadline = None;
        self.failed_state = Some(current.clone());
    }

    pub(crate) fn resume_after_reconnect(&mut self, current: &TuiSessionState) {
        self.failed_state = None;
        self.mark_if_changed(current);
    }
}

pub(crate) fn reconcile_buffered(
    snapshot_seq: u64,
    buffered: Vec<(u64, Event)>,
) -> std::result::Result<(Vec<Event>, u64), String> {
    let mut expected = snapshot_seq.saturating_add(1);
    let mut kept = Vec::new();
    for (seq, event) in buffered {
        if seq <= snapshot_seq {
            continue;
        }
        if seq != expected {
            return Err(format!(
                "sequence gap during snapshot reconcile: expected {expected}, got {seq}"
            ));
        }
        kept.push(event);
        expected = expected.saturating_add(1);
    }
    Ok((kept, expected))
}

fn validate_snapshot_seq(sub_seq: u64, snapshot_seq: u64) -> Result<()> {
    if snapshot_seq < sub_seq {
        return Err(anyhow!(
            "snapshot state_seq ({snapshot_seq}) behind subscription seq ({sub_seq})"
        ));
    }
    Ok(())
}

async fn request_snapshot(
    root: &Path,
    session: &str,
    filter: Option<&str>,
) -> Result<WorkspaceView> {
    let resp = send_request(
        root,
        &Request::Snapshot {
            session: Some(session.to_string()),
            limit: MAX_WATCH_TXS,
            by: filter.map(str::to_string),
        },
    )
    .await?;
    if resp.exit_code != 0 {
        return Err(anyhow!("snapshot failed: {}", resp.output.trim()));
    }
    let data = resp
        .data
        .ok_or_else(|| anyhow!("snapshot response missing data"))?;
    let view: WorkspaceView = serde_json::from_value(data)?;
    Ok(view)
}

async fn fetch_snapshot_while_buffering(
    root: &Path,
    session: &str,
    filter: Option<&str>,
    reader: &mut FrameReader<OwnedReadHalf>,
) -> Result<(WorkspaceView, Vec<(u64, Event)>)> {
    let mut buffered = Vec::new();
    let snapshot_fut = request_snapshot(root, session, filter);
    tokio::pin!(snapshot_fut);

    let snapshot = loop {
        tokio::select! {
            snap_res = &mut snapshot_fut => {
                break snap_res?;
            }
            frame_res = reader.next_frame() => {
                match frame_res? {
                    Some(StreamFrame::Event { seq, event }) => buffered.push((seq, event)),
                    Some(StreamFrame::EventsLost { missed }) => {
                        return Err(anyhow!("events lost ({missed}) during snapshot"));
                    }
                    Some(StreamFrame::SubscriptionStarted { .. }) => {}
                    None => return Err(anyhow!("subscription closed during snapshot")),
                }
            }
        }
    };
    Ok((snapshot, buffered))
}

pub(crate) async fn connect_and_sync(
    root: &Path,
    session: &str,
    filter: Option<&str>,
) -> Result<InitialSync> {
    let stream = connect_or_spawn(root).await?;
    let (read_half, mut write_half) = stream.into_split();
    let mut subscribe_bytes = serde_json::to_vec(&Request::Subscribe)?;
    subscribe_bytes.push(b'\n');
    write_half.write_all(&subscribe_bytes).await?;
    write_half.flush().await?;

    let mut reader = FrameReader::new(read_half);
    let first = reader
        .next_frame()
        .await?
        .ok_or_else(|| anyhow!("daemon closed stream before subscription_started"))?;
    let StreamFrame::SubscriptionStarted { seq: sub_seq } = first else {
        return Err(anyhow!("unexpected initial stream frame: {first:?}"));
    };

    let (snapshot, buffered) =
        fetch_snapshot_while_buffering(root, session, filter, &mut reader).await?;
    validate_snapshot_seq(sub_seq, snapshot.state_seq)?;
    let (buffered_events, next_expected_seq) =
        reconcile_buffered(snapshot.state_seq, buffered).map_err(|err| anyhow!(err))?;
    let passed_snapshot = !buffered_events.is_empty();

    Ok(InitialSync {
        reader: SyncReader {
            frames: reader,
            snapshot_seq: snapshot.state_seq,
            passed_snapshot,
        },
        snapshot,
        buffered_events,
        next_expected_seq,
    })
}

async fn pump_live_stream<Reader: AsyncRead + Unpin>(
    reader: &mut FrameReader<Reader>,
    snapshot_seq: u64,
    mut expected_seq: u64,
    mut passed_snapshot: bool,
    sync_tx: &mpsc::Sender<SyncMessage>,
) -> Option<String> {
    loop {
        let frame_res = tokio::select! {
            biased;
            () = sync_tx.closed() => return None,
            res = reader.next_frame() => res,
        };
        match frame_res {
            Ok(Some(StreamFrame::Event { seq, event })) => {
                if !passed_snapshot && seq <= snapshot_seq {
                    continue;
                }
                if seq != expected_seq {
                    return Some(format!(
                        "sequence gap (expected {expected_seq}, got {seq}); resyncing..."
                    ));
                }
                passed_snapshot = true;
                expected_seq = expected_seq.saturating_add(1);
                if sync_tx.send(SyncMessage::LiveEvent(event)).await.is_err() {
                    return None;
                }
            }
            Ok(Some(StreamFrame::EventsLost { missed })) => {
                return Some(format!("events lost ({missed}); resyncing..."));
            }
            Ok(Some(StreamFrame::SubscriptionStarted { .. })) => {}
            Ok(None) => return Some("daemon disconnected; reconnecting...".into()),
            Err(_) => return Some("stream read error; reconnecting...".into()),
        }
    }
}

pub(crate) fn spawn_sync_worker(
    root: PathBuf,
    session: String,
    filter: Option<String>,
    initial: Option<(SyncReader, u64)>,
) -> mpsc::Receiver<SyncMessage> {
    let (sync_tx, sync_rx) = mpsc::channel::<SyncMessage>(256);
    tokio::spawn(async move {
        let mut live = initial;
        let mut backoff_ms = INITIAL_BACKOFF_MS;

        while !sync_tx.is_closed() {
            if let Some((mut sync_reader, expected_seq)) = live.take() {
                let Some(reason) = pump_live_stream(
                    &mut sync_reader.frames,
                    sync_reader.snapshot_seq,
                    expected_seq,
                    sync_reader.passed_snapshot,
                    &sync_tx,
                )
                .await
                else {
                    return;
                };
                if sync_tx
                    .send(SyncMessage::Disconnected { reason })
                    .await
                    .is_err()
                {
                    return;
                }
            }

            let connect_res = tokio::select! {
                biased;
                () = sync_tx.closed() => return,
                res = connect_and_sync(&root, &session, filter.as_deref()) => res,
            };
            if let Ok(synced) = connect_res {
                backoff_ms = INITIAL_BACKOFF_MS;
                let msg = SyncMessage::Resynced {
                    snapshot: Box::new(synced.snapshot),
                    buffered_events: synced.buffered_events,
                };
                if sync_tx.send(msg).await.is_err() {
                    return;
                }
                live = Some((synced.reader, synced.next_expected_seq));
            } else {
                tokio::select! {
                    biased;
                    () = sync_tx.closed() => return,
                    () = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                }
                backoff_ms = (backoff_ms.saturating_mul(2)).min(MAX_BACKOFF_MS);
            }
        }
    });
    sync_rx
}

pub(crate) async fn save_client_state(root: &Path, session: &str, state: &TuiSessionState) -> bool {
    let Ok(payload) = serde_json::to_value(state) else {
        return false;
    };
    let Ok(resp) = send_request(
        root,
        &Request::PutClientState {
            session: session.to_string(),
            state: payload,
        },
    )
    .await
    else {
        return false;
    };
    resp.exit_code == 0
}

fn format_focus_banner(last_focus: Option<&FocusInfo>, state: &WatchState) -> String {
    if let Some(focus) = last_focus {
        return format!(
            "[{}] {} {}:{}..{}",
            focus.actor, focus.action, focus.path, focus.start, focus.end
        );
    }
    if let Some(latest) = state.txs.first() {
        return format!(
            "[{}] tx#{} (+{} -{}) {}",
            latest.actor,
            latest.id,
            latest.added,
            latest.removed,
            latest.files.join(",")
        );
    }
    "waiting for agent activity...".into()
}

impl WatchState {
    pub(crate) fn to_session_state(&self) -> TuiSessionState {
        TuiSessionState {
            view_mode: self.view_mode,
            file_right_mode: self.file_right_mode,
            focus: self.focus,
            follow: self.follow,
            selected_tx_id: self.txs.get(self.selected).map(|tx| tx.id),
            selected_file_path: self.selected_file_path().map(str::to_string),
            scroll: self.scroll,
            file_scroll: self.file_scroll,
            search_query: self.search_query.clone(),
        }
    }

    fn restore_stream_cursor(&mut self, saved: &TuiSessionState) {
        if self.txs.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.follow {
            self.select_tx(0);
            return;
        }
        let Some(tx_id) = saved.selected_tx_id else {
            self.select_tx(0);
            return;
        };
        let mut found = None;
        for (idx, tx) in self.txs.iter().enumerate() {
            if tx.id == tx_id {
                found = Some(idx);
                break;
            }
        }
        let Some(idx) = found else {
            self.select_tx(0);
            return;
        };
        self.selected = idx;
        let clamped = saved.scroll.min(self.max_diff_scroll());
        if self.diff_buffer.tx_index_at_line(clamped) == Some(idx) {
            self.scroll = clamped;
        } else if let Some(start) = self.diff_buffer.section_start(idx) {
            self.scroll = start.min(self.max_diff_scroll());
        } else {
            self.scroll = clamped;
        }
    }

    pub(crate) fn apply_session_state(&mut self, saved: &TuiSessionState) {
        self.view_mode = saved.view_mode;
        self.file_right_mode = saved.file_right_mode;
        self.focus = saved.focus;
        self.follow = saved.follow;
        self.search_query.clone_from(&saved.search_query);
        self.sync_search_matcher();

        self.restore_stream_cursor(saved);

        let mut matched_saved_file = false;
        if let Some(path) = saved.selected_file_path.as_deref() {
            for (idx, file) in self.files.iter().enumerate() {
                if file.path == path {
                    self.selected_file = idx;
                    matched_saved_file = true;
                    break;
                }
            }
        }
        if saved.selected_file_path.is_some() && !matched_saved_file {
            self.selected_file = 0;
            self.file_scroll = 0;
            self.staged_fetch_failed = None;
            if !self.staged_file_matches_selected() {
                self.staged_file = None;
            }
            return;
        }
        if !self.staged_file_matches_selected() {
            self.staged_file = None;
        }
        if self.files.is_empty() {
            self.selected_file = 0;
            self.file_scroll = 0;
        } else if self.file_right_mode == FileRightMode::StagedFile && self.staged_file.is_none() {
            self.file_scroll = saved.file_scroll;
        } else {
            self.file_scroll = saved.file_scroll.min(self.max_file_scroll());
        }
    }

    pub(crate) fn apply_snapshot(
        &mut self,
        snapshot: WorkspaceView,
        buffered_events: Vec<Event>,
        restore_client_state: bool,
    ) {
        let live_cursor = self.to_session_state();
        self.staged_fetch_failed = None;
        self.txs = snapshot.txs;
        self.rebuild_diff_buffer();
        self.set_files(snapshot.files);
        self.stats = snapshot.stats;
        self.focus_banner = format_focus_banner(snapshot.last_focus.as_ref(), self);

        if restore_client_state {
            if let Some(raw_state) = snapshot.client_state
                && let Ok(saved) = serde_json::from_value::<TuiSessionState>(raw_state)
            {
                self.apply_session_state(&saved);
            } else if !self.txs.is_empty() {
                self.select_tx(0);
            }
            if let Some(conflict) = snapshot.recent_conflicts.last() {
                self.status_msg = format!(
                    "CONFLICT [{}] {}: {}",
                    conflict.actor, conflict.path, conflict.reason
                );
            }
        } else {
            self.apply_session_state(&live_cursor);
            self.status_msg = "reconnected".into();
        }

        for event in buffered_events {
            apply_event(self, event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample_state_for_tests;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tx_daemon::{run_daemon, socket_path_for_root};
    use tx_domain::protocol::{EditOp, FileSummary, TxSummary};

    static SESSION_TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn sample_tx(id: u64, actor: &str) -> TxSummary {
        TxSummary {
            id,
            actor: actor.into(),
            intent: format!("edit {id}"),
            script: String::new(),
            status: "staged".into(),
            files: vec!["a.rs".into()],
            added: 1,
            removed: 1,
            diff: format!("+line {id}\n+more {id}\n"),
        }
    }

    fn sample_file(path: &str) -> FileSummary {
        FileSummary {
            path: path.into(),
            version: 2,
            added: 1,
            removed: 0,
            tx_count: 1,
            actors: vec!["alice".into()],
            churn: 0,
            diff: format!("--- a/{path}\n+++ b/{path}\n+line\n"),
        }
    }

    #[test]
    fn reconcile_buffered_drops_stale_keeps_newer_and_rejects_gaps() {
        let buffered = vec![
            (
                3,
                Event::TxReverted {
                    tx_id: 1,
                    actor: "a".into(),
                },
            ),
            (
                5,
                Event::TxReverted {
                    tx_id: 2,
                    actor: "a".into(),
                },
            ),
            (
                6,
                Event::TxReverted {
                    tx_id: 3,
                    actor: "a".into(),
                },
            ),
            (
                7,
                Event::TxReverted {
                    tx_id: 4,
                    actor: "a".into(),
                },
            ),
        ];
        let (kept, next_seq) = reconcile_buffered(5, buffered).expect("gapless reconcile");
        assert_eq!(kept.len(), 2);
        assert_eq!(next_seq, 8);

        let gapped = vec![(
            9,
            Event::TxReverted {
                tx_id: 5,
                actor: "a".into(),
            },
        )];
        let err = reconcile_buffered(5, gapped).expect_err("gap must fail reconcile");
        assert!(err.contains("expected 6, got 9"));
    }

    #[test]
    fn apply_snapshot_restores_saved_session_and_falls_back_on_corrupt_json() {
        let mut state = sample_state_for_tests();
        let saved = TuiSessionState {
            view_mode: ViewMode::Files,
            file_right_mode: FileRightMode::StagedFile,
            focus: FocusPane::Diff,
            follow: false,
            selected_tx_id: Some(2),
            selected_file_path: Some("b.rs".into()),
            scroll: 1,
            file_scroll: 1,
            search_query: "target".into(),
        };
        let snapshot = WorkspaceView {
            state_seq: 10,
            txs: vec![sample_tx(3, "alice"), sample_tx(2, "bob")],
            files: vec![sample_file("a.rs"), sample_file("b.rs")],
            stats: tx_domain::metrics::StatsSummary::default(),
            last_focus: Some(FocusInfo {
                actor: "alice".into(),
                path: "b.rs".into(),
                start: 1,
                end: 5,
                action: "peek".into(),
            }),
            recent_conflicts: Vec::new(),
            client_state: Some(serde_json::to_value(&saved).expect("encode saved")),
        };

        state.apply_snapshot(snapshot, Vec::new(), true);
        assert_eq!(state.view_mode, ViewMode::Files);
        assert_eq!(state.file_right_mode, FileRightMode::StagedFile);
        assert_eq!(state.focus, FocusPane::Diff);
        assert!(!state.follow);
        assert_eq!(state.selected, 1);
        assert_eq!(state.selected_file, 1);
        assert_eq!(state.search_query, "target");
        assert!(state.focus_banner.contains("b.rs:1..5"));

        // Corrupt client_state JSON falls back cleanly without panicking.
        let mut fallback = sample_state_for_tests();
        let bad_snapshot = WorkspaceView {
            state_seq: 1,
            txs: vec![sample_tx(1, "alice")],
            files: Vec::new(),
            stats: tx_domain::metrics::StatsSummary::default(),
            last_focus: None,
            recent_conflicts: Vec::new(),
            client_state: Some(serde_json::json!({"view_mode": "unknown_future_mode"})),
        };
        fallback.apply_snapshot(bad_snapshot, Vec::new(), true);
        assert_eq!(fallback.view_mode, ViewMode::Stream);
        assert_eq!(fallback.selected, 0);
    }

    fn uppercase_line2_batch() -> Request {
        Request::Batch {
            ops: vec![EditOp::Replace {
                path: "app.rs".into(),
                version: 1,
                start: Some(2),
                end: Some(2),
                start_match: Some("line2".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "LINE2\n".into(),
            }],
            actor: "alice".into(),
            intent: "uppercase".into(),
            diff: false,
            expect_subs: None,
        }
    }

    async fn wait_for_sock(sock_path: &Path) {
        for _ in 0..40 {
            if sock_path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sync_worker_recovers_state_after_daemon_restart() {
        let seq = SESSION_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("tx-tui-reconnect-{}-{seq}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp root");
        fs::write(root.join("app.rs"), "line1\nline2\n").expect("write app.rs");
        let sock_path = socket_path_for_root(&root).expect("socket path");

        let daemon_root = root.clone();
        let first_daemon = tokio::spawn(async move { run_daemon(daemon_root).await });
        wait_for_sock(&sock_path).await;

        let initial = connect_and_sync(&root, "default", None)
            .await
            .expect("initial sync");
        let mut sync_rx = spawn_sync_worker(
            root.clone(),
            "default".into(),
            None,
            Some((initial.reader, initial.next_expected_seq)),
        );

        let resp = send_request(&root, &uppercase_line2_batch())
            .await
            .expect("batch");
        assert_eq!(resp.exit_code, 0);

        let first_live = tokio::time::timeout(Duration::from_secs(2), sync_rx.recv())
            .await
            .expect("live timeout")
            .expect("live channel open");
        assert!(matches!(
            first_live,
            SyncMessage::LiveEvent(Event::TxApplied { .. })
        ));

        let _ = send_request(&root, &Request::Shutdown).await;
        first_daemon.await.expect("join first").expect("clean exit");

        let restart_root = root.clone();
        let second_daemon = tokio::spawn(async move { run_daemon(restart_root).await });

        let mut saw_disconnected = false;
        let mut resynced_txs = 0;
        for _ in 0..8 {
            let msg = tokio::time::timeout(Duration::from_secs(3), sync_rx.recv())
                .await
                .expect("reconnect timeout")
                .expect("sync channel open");
            match msg {
                SyncMessage::Disconnected { .. } => saw_disconnected = true,
                SyncMessage::Resynced { snapshot, .. } => {
                    resynced_txs = snapshot.txs.len();
                    break;
                }
                SyncMessage::LiveEvent(_) => {}
            }
        }
        assert!(saw_disconnected, "worker must report disconnect");
        assert_eq!(resynced_txs, 1, "resynced snapshot must recover staged tx");

        drop(sync_rx);
        let _ = send_request(&root, &Request::Shutdown).await;
        second_daemon
            .await
            .expect("join second")
            .expect("clean exit");
        let _ = fs::remove_file(sock_path);
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn read_frame_survives_select_cancellation_mid_frame() {
        let (client, mut server) = tokio::net::UnixStream::pair().expect("unix pair");
        let (read_half, _write_half) = client.into_split();
        let mut reader = FrameReader::new(read_half);

        let frame = StreamFrame::Event {
            seq: 1,
            event: Event::TxReverted {
                tx_id: 7,
                actor: "alice".into(),
            },
        };
        let mut raw = serde_json::to_vec(&frame).expect("encode frame");
        raw.push(b'\n');
        let (first_half, second_half) = raw.split_at(raw.len() / 2);

        server.write_all(first_half).await.expect("write first");
        server.flush().await.expect("flush first");

        tokio::select! {
            _ = reader.next_frame() => panic!("incomplete frame must not finish"),
            () = tokio::time::sleep(Duration::from_millis(20)) => {}
        }

        server.write_all(second_half).await.expect("write second");
        server.flush().await.expect("flush second");

        let decoded = reader
            .next_frame()
            .await
            .expect("frame must survive cancellation")
            .expect("frame must be Some");
        assert!(matches!(
            decoded,
            StreamFrame::Event {
                seq: 1,
                event: Event::TxReverted { tx_id: 7, .. }
            }
        ));
    }

    #[test]
    fn validate_snapshot_seq_rejects_rollback_below_sub_seq() {
        assert!(validate_snapshot_seq(10, 10).is_ok());
        assert!(validate_snapshot_seq(10, 12).is_ok());
        let err = validate_snapshot_seq(10, 9).expect_err("snapshot behind sub_seq must fail");
        assert!(err.to_string().contains("behind subscription seq"));
    }

    async fn write_stream_frames(server: &mut tokio::net::UnixStream, seqs: &[(u64, u64)]) {
        for &(seq, tx_id) in seqs {
            let frame = StreamFrame::Event {
                seq,
                event: Event::TxReverted {
                    tx_id,
                    actor: "alice".into(),
                },
            };
            let mut raw = serde_json::to_vec(&frame).expect("encode frame");
            raw.push(b'\n');
            server.write_all(&raw).await.expect("write frame");
        }
        server.flush().await.expect("flush frames");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pump_live_stream_skips_stale_inflight_frames_up_to_snapshot_seq() {
        let (client, mut server) = tokio::net::UnixStream::pair().expect("unix pair");
        let (read_half, _write_half) = client.into_split();
        let mut reader = FrameReader::new(read_half);

        write_stream_frames(&mut server, &[(10, 0), (11, 1), (12, 2)]).await;
        drop(server);

        let (sync_tx, mut sync_rx) = mpsc::channel(8);
        let reason = pump_live_stream(&mut reader, 11, 12, false, &sync_tx).await;
        assert_eq!(
            reason.as_deref(),
            Some("daemon disconnected; reconnecting..."),
            "stale seq <= 11 must be skipped instead of triggering sequence gap"
        );
        let received = sync_rx.recv().await.expect("must deliver seq 12 event");
        assert!(matches!(
            received,
            SyncMessage::LiveEvent(Event::TxReverted { tx_id: 2, .. })
        ));

        // Genuine gap after stale frame still triggers resync.
        let (client_gap, mut server_gap) = tokio::net::UnixStream::pair().expect("unix pair");
        let (read_gap, _write_gap) = client_gap.into_split();
        let mut gap_reader = FrameReader::new(read_gap);
        write_stream_frames(&mut server_gap, &[(11, 1), (13, 3)]).await;
        drop(server_gap);
        let gap_reason = pump_live_stream(&mut gap_reader, 11, 12, false, &sync_tx).await;
        assert!(
            gap_reason
                .as_deref()
                .is_some_and(|msg| msg.contains("expected 12, got 13")),
            "genuine gap must trigger resync, got {gap_reason:?}"
        );

        // Out-of-order frame after passing snapshot_seq triggers resync.
        let (client_ooo, mut server_ooo) = tokio::net::UnixStream::pair().expect("unix pair");
        let (read_ooo, _write_ooo) = client_ooo.into_split();
        let mut ooo_reader = FrameReader::new(read_ooo);
        write_stream_frames(&mut server_ooo, &[(12, 2), (11, 1)]).await;
        drop(server_ooo);
        let ooo_reason = pump_live_stream(&mut ooo_reader, 11, 12, false, &sync_tx).await;
        assert!(
            ooo_reason
                .as_deref()
                .is_some_and(|msg| msg.contains("expected 13, got 11")),
            "out-of-order after passing snapshot must trigger resync, got {ooo_reason:?}"
        );
    }

    fn saved_stream_state(
        follow: bool,
        selected_tx_id: Option<u64>,
        scroll: usize,
    ) -> TuiSessionState {
        TuiSessionState {
            view_mode: ViewMode::Stream,
            file_right_mode: FileRightMode::NetDiff,
            focus: FocusPane::Transactions,
            follow,
            selected_tx_id,
            selected_file_path: None,
            scroll,
            file_scroll: 0,
            search_query: String::new(),
        }
    }

    #[test]
    fn apply_session_state_preserves_staged_file_scroll_and_syncs_stream_follow() {
        let mut file_state = sample_state_for_tests();
        file_state.files = vec![sample_file("a.rs")];
        file_state.staged_file = None;
        let saved_file = TuiSessionState {
            view_mode: ViewMode::Files,
            file_right_mode: FileRightMode::StagedFile,
            focus: FocusPane::Diff,
            follow: false,
            selected_tx_id: None,
            selected_file_path: Some("a.rs".into()),
            scroll: 0,
            file_scroll: 15,
            search_query: String::new(),
        };
        file_state.apply_session_state(&saved_file);
        assert_eq!(
            file_state.file_scroll, 15,
            "file_scroll must not be clobbered to 0 before staged_file loads"
        );

        let mut follow_state = sample_state_for_tests();
        follow_state.diff_height = 2;
        follow_state.txs = vec![sample_tx(2, "bob"), sample_tx(1, "alice")];
        follow_state.rebuild_diff_buffer();
        follow_state.apply_session_state(&saved_stream_state(true, Some(1), 0));
        assert_eq!(
            follow_state.selected, 0,
            "follow mode must pin selection to newest tx"
        );
        assert_eq!(follow_state.scroll, 0);

        let mut unfollow_state = sample_state_for_tests();
        unfollow_state.diff_height = 2;
        unfollow_state.txs = vec![sample_tx(2, "bob"), sample_tx(1, "alice")];
        unfollow_state.rebuild_diff_buffer();
        let section_one = unfollow_state
            .diff_buffer
            .section_start(1)
            .expect("section 1 exists");
        unfollow_state.apply_session_state(&saved_stream_state(false, Some(1), 0));
        assert_eq!(unfollow_state.selected, 1);
        assert_eq!(
            unfollow_state.scroll, section_one,
            "scroll must align with selected tx section"
        );

        // In-section scroll offset is preserved when already inside section 1.
        unfollow_state.apply_session_state(&saved_stream_state(false, Some(1), section_one + 1));
        assert_eq!(unfollow_state.selected, 1);
        assert_eq!(unfollow_state.scroll, section_one + 1);

        // Empty txs resets selection and scroll to 0.
        let mut empty_state = sample_state_for_tests();
        empty_state.selected = 3;
        empty_state.scroll = 9;
        empty_state.apply_session_state(&saved_stream_state(false, Some(1), 0));
        assert_eq!(empty_state.selected, 0);
        assert_eq!(empty_state.scroll, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn spawn_sync_worker_exits_promptly_when_receiver_dropped() {
        let (client, mut server) = tokio::net::UnixStream::pair().expect("unix pair");
        let (read_half, write_half) = client.into_split();
        drop(write_half);

        let initial = SyncReader {
            frames: FrameReader::new(read_half),
            snapshot_seq: 0,
            passed_snapshot: false,
        };
        let sync_rx = spawn_sync_worker(
            PathBuf::from("/nonexistent"),
            "default".into(),
            None,
            Some((initial, 1)),
        );
        tokio::task::yield_now().await;
        drop(sync_rx);

        let mut peer_closed = false;
        for _ in 0..20 {
            if server.write_all(b" ").await.is_err() {
                peer_closed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            peer_closed,
            "worker must drop read half and exit promptly after sync_rx drop"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn frame_reader_rejects_oversize_non_newline_stream() {
        let (client, mut server) = tokio::net::UnixStream::pair().expect("unix pair");
        let (read_half, _write_half) = client.into_split();
        let mut reader = FrameReader::new(read_half);

        server.write_all(&[b'x'; 128]).await.expect("write payload");
        server.flush().await.expect("flush payload");

        let res =
            tokio::time::timeout(Duration::from_millis(200), reader.next_frame_with_limit(64))
                .await
                .expect("oversize frame must reject immediately without waiting for newline");
        let err = res.expect_err("oversize stream must return Err");
        assert!(
            err.to_string().contains("exceeds maximum size"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn session_saver_pauses_retry_after_failed_flush_until_reconnect() {
        let initial = saved_stream_state(true, None, 0);
        let updated = saved_stream_state(false, Some(1), 5);
        let mut saver = SessionSaver::new("default".into(), initial);

        saver.mark_if_changed(&updated);
        assert!(saver.next_deadline().is_some());

        let missing_root = Path::new("/nonexistent/tx-tui-missing-workspace");
        saver.flush_now(missing_root, &updated).await;
        assert!(saver.next_deadline().is_none());

        saver.mark_if_changed(&updated);
        assert!(
            saver.next_deadline().is_none(),
            "failed flush must not immediately re-arm save timer for unchanged state"
        );

        saver.resume_after_reconnect(&updated);
        assert!(
            saver.next_deadline().is_some(),
            "resume_after_reconnect must re-arm save timer for unsaved state"
        );
    }

    #[test]
    fn apply_session_state_resets_file_scroll_when_saved_file_missing() {
        let mut state = sample_state_for_tests();
        state.files = vec![sample_file("a.rs")];
        state.selected_file = 0;
        let saved = TuiSessionState {
            view_mode: ViewMode::Files,
            file_right_mode: FileRightMode::StagedFile,
            focus: FocusPane::Diff,
            follow: false,
            selected_tx_id: None,
            selected_file_path: Some("deleted.rs".into()),
            scroll: 0,
            file_scroll: 12,
            search_query: String::new(),
        };
        state.apply_session_state(&saved);
        assert_eq!(state.selected_file, 0);
        assert_eq!(
            state.file_scroll, 0,
            "missing saved file must reset file_scroll instead of leaking it onto fallback file"
        );
    }
}
