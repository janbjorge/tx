use crate::{FocusPane, MAX_WATCH_TXS, WatchState, apply_event};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tx_daemon::{connect_or_spawn, send_request};
use tx_domain::protocol::{Event, FocusInfo, Request, StreamFrame, WorkspaceView};

use crate::files_view::{FileRightMode, ViewMode};

const INITIAL_BACKOFF_MS: u64 = 100;
const MAX_BACKOFF_MS: u64 = 2_000;
const SESSION_SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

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

pub(crate) struct InitialSync {
    pub reader: BufReader<OwnedReadHalf>,
    pub snapshot: WorkspaceView,
    pub buffered_events: Vec<Event>,
    pub next_expected_seq: u64,
}

pub(crate) struct SessionSaver {
    session: String,
    last_saved: Option<TuiSessionState>,
    deadline: Option<Instant>,
}

impl SessionSaver {
    pub(crate) fn new(session: String, initial: TuiSessionState) -> Self {
        Self {
            session,
            last_saved: Some(initial),
            deadline: None,
        }
    }

    pub(crate) fn mark_if_changed(&mut self, current: &TuiSessionState) {
        if self.last_saved.as_ref() == Some(current) {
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
            return;
        }
        if save_client_state(root, &self.session, current).await {
            self.last_saved = Some(current.clone());
        }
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

async fn read_frame(reader: &mut BufReader<OwnedReadHalf>) -> Result<Option<StreamFrame>> {
    let mut line = String::new();
    let read_len = reader.read_line(&mut line).await?;
    if read_len == 0 {
        return Ok(None);
    }
    let frame: StreamFrame = serde_json::from_str(&line)?;
    Ok(Some(frame))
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
    reader: &mut BufReader<OwnedReadHalf>,
) -> Result<(WorkspaceView, Vec<(u64, Event)>)> {
    let mut buffered = Vec::new();
    let snapshot_fut = request_snapshot(root, session, filter);
    tokio::pin!(snapshot_fut);

    let snapshot = loop {
        tokio::select! {
            snap_res = &mut snapshot_fut => {
                break snap_res?;
            }
            frame_res = read_frame(reader) => {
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

    let mut reader = BufReader::new(read_half);
    let first = read_frame(&mut reader)
        .await?
        .ok_or_else(|| anyhow!("daemon closed stream before subscription_started"))?;
    let StreamFrame::SubscriptionStarted { .. } = first else {
        return Err(anyhow!("unexpected initial stream frame: {first:?}"));
    };

    let (snapshot, buffered) =
        fetch_snapshot_while_buffering(root, session, filter, &mut reader).await?;
    let (buffered_events, next_expected_seq) =
        reconcile_buffered(snapshot.state_seq, buffered).map_err(|err| anyhow!(err))?;

    Ok(InitialSync {
        reader,
        snapshot,
        buffered_events,
        next_expected_seq,
    })
}

async fn pump_live_stream(
    reader: &mut BufReader<OwnedReadHalf>,
    mut expected_seq: u64,
    sync_tx: &mpsc::Sender<SyncMessage>,
) -> Option<String> {
    loop {
        match read_frame(reader).await {
            Ok(Some(StreamFrame::Event { seq, event })) => {
                if seq != expected_seq {
                    return Some(format!(
                        "sequence gap (expected {expected_seq}, got {seq}); resyncing..."
                    ));
                }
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
    initial: Option<(BufReader<OwnedReadHalf>, u64)>,
) -> mpsc::Receiver<SyncMessage> {
    let (sync_tx, sync_rx) = mpsc::channel::<SyncMessage>(256);
    tokio::spawn(async move {
        let mut live = initial;
        let mut backoff_ms = INITIAL_BACKOFF_MS;

        while !sync_tx.is_closed() {
            if let Some((mut reader, expected_seq)) = live.take() {
                let Some(reason) = pump_live_stream(&mut reader, expected_seq, &sync_tx).await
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

            if let Ok(synced) = connect_and_sync(&root, &session, filter.as_deref()).await {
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
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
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

    pub(crate) fn apply_session_state(&mut self, saved: &TuiSessionState) {
        self.view_mode = saved.view_mode;
        self.file_right_mode = saved.file_right_mode;
        self.focus = saved.focus;
        self.follow = saved.follow;
        self.search_query.clone_from(&saved.search_query);
        self.sync_search_matcher();

        if let Some(tx_id) = saved.selected_tx_id {
            let mut found = None;
            for (idx, tx) in self.txs.iter().enumerate() {
                if tx.id == tx_id {
                    found = Some(idx);
                    break;
                }
            }
            if let Some(idx) = found {
                self.selected = idx;
                self.scroll = saved.scroll.min(self.max_diff_scroll());
            } else if !self.txs.is_empty() {
                self.select_tx(0);
            }
        } else if !self.txs.is_empty() {
            self.select_tx(0);
        }

        if let Some(path) = saved.selected_file_path.as_deref() {
            for (idx, file) in self.files.iter().enumerate() {
                if file.path == path {
                    self.selected_file = idx;
                    break;
                }
            }
        }
        self.file_scroll = saved.file_scroll.min(self.max_file_scroll());
    }

    pub(crate) fn apply_snapshot(
        &mut self,
        snapshot: WorkspaceView,
        buffered_events: Vec<Event>,
        restore_client_state: bool,
    ) {
        let live_cursor = self.to_session_state();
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
}
