use crate::{BACKLOG_EVENTS, FocusPane, MAX_WATCH_TXS, WatchState};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tx_domain::protocol::{Event, Request, Response, StampedEvent, WorkspaceView};
use tx_local::{EventFeed, send_local};

/// How often watch reads the store for new events.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(100);
const SESSION_SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TuiSessionState {
    pub focus: FocusPane,
    pub follow: bool,
    pub selected_tx_id: Option<u64>,
    pub scroll: usize,
    pub search_query: String,
    #[serde(default)]
    pub edits_only: bool,
    #[serde(default)]
    pub view_actor: Option<String>,
}

pub(crate) enum SyncMessage {
    /// A snapshot and the events at or before it, for the timeline.
    Resynced {
        snapshot: Box<WorkspaceView>,
        backlog: Vec<StampedEvent>,
    },
    /// An event and the Unix time in ms when the store saved it.
    LiveEvent(Event, u64),
    Disconnected {
        reason: String,
    },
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

/// Run `req` in this process, as the CLI does. SQLite blocks, so it runs
/// off the async runtime.
pub(crate) async fn request(root: &Path, req: Request) -> Result<Response> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || send_local(&root, req)).await?
}

pub(crate) async fn load_snapshot(
    root: &Path,
    session: &str,
    filter: Option<&str>,
) -> Result<WorkspaceView> {
    let resp = request(
        root,
        Request::Snapshot {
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

/// Run `read` on `feed`, the kept connection, off the async runtime.
/// SQLite blocks. It opens the connection when there is none and drops it
/// after a failure.
async fn with_feed<T: Send + 'static>(
    root: &Path,
    feed: &mut Option<EventFeed>,
    read: impl FnOnce(&mut EventFeed) -> Result<T> + Send + 'static,
) -> Result<T> {
    let root = root.to_path_buf();
    let held = feed.take();
    let (held, result) = tokio::task::spawn_blocking(move || {
        let mut held = match held {
            Some(held) => held,
            None => match EventFeed::open(&root) {
                Ok(opened) => opened,
                Err(err) => return (None, Err(err)),
            },
        };
        let result = read(&mut held);
        (Some(held), result)
    })
    .await?;
    if result.is_ok() {
        *feed = held;
    }
    result
}

/// Read the events after `seq` over `feed`.
async fn read_events_after(
    root: &Path,
    feed: &mut Option<EventFeed>,
    seq: u64,
) -> Result<Option<Vec<StampedEvent>>> {
    with_feed(root, feed, move |held| held.events_after(seq)).await
}

/// A snapshot and the events at or before it, which the timeline shows
/// as its history.
pub(crate) async fn load_view(
    root: &Path,
    session: &str,
    filter: Option<&str>,
    feed: &mut Option<EventFeed>,
) -> Result<(WorkspaceView, Vec<StampedEvent>)> {
    let view = load_snapshot(root, session, filter).await?;
    let upto = view.state_seq;
    let backlog = with_feed(root, feed, move |held| held.recent(upto, BACKLOG_EVENTS)).await?;
    Ok((view, backlog))
}

/// One poll. It reads the events after `cursor`. Without a cursor, or
/// after a gap, it loads a full snapshot instead (ADR-0009). It returns
/// the new cursor, `None` after a failed read, and the messages to send.
async fn poll_once(
    root: &Path,
    session: &str,
    filter: Option<&str>,
    feed: &mut Option<EventFeed>,
    cursor: Option<u64>,
) -> (Option<u64>, Vec<SyncMessage>) {
    if let Some(seq) = cursor {
        match read_events_after(root, feed, seq).await {
            Ok(Some(events)) => {
                let mut next = seq;
                let mut messages = Vec::with_capacity(events.len());
                for stamped in events {
                    next = stamped.seq;
                    messages.push(SyncMessage::LiveEvent(stamped.event, stamped.at_ms));
                }
                return (Some(next), messages);
            }
            Ok(None) => {}
            Err(err) => {
                let reason = format!("store read failed: {err}; retrying...");
                return (None, vec![SyncMessage::Disconnected { reason }]);
            }
        }
    }
    match load_view(root, session, filter, feed).await {
        Ok((view, backlog)) => {
            let next = view.state_seq;
            let snapshot = Box::new(view);
            (
                Some(next),
                vec![SyncMessage::Resynced { snapshot, backlog }],
            )
        }
        Err(err) => {
            let reason = format!("snapshot failed: {err}; retrying...");
            (None, vec![SyncMessage::Disconnected { reason }])
        }
    }
}

/// Poll the store every `POLL_INTERVAL` for the events after `cursor`,
/// the `state_seq` of the snapshot that the watcher shows.
pub(crate) fn spawn_sync_worker(
    root: PathBuf,
    session: String,
    filter: Option<String>,
    cursor: u64,
) -> mpsc::Receiver<SyncMessage> {
    let (sync_tx, sync_rx) = mpsc::channel::<SyncMessage>(256);
    tokio::spawn(async move {
        let mut cursor = Some(cursor);
        let mut feed = None;
        loop {
            tokio::select! {
                biased;
                () = sync_tx.closed() => return,
                () = tokio::time::sleep(POLL_INTERVAL) => {}
            }
            let (next, messages) =
                poll_once(&root, &session, filter.as_deref(), &mut feed, cursor).await;
            cursor = next;
            for message in messages {
                if sync_tx.send(message).await.is_err() {
                    return;
                }
            }
        }
    });
    sync_rx
}

pub(crate) async fn save_client_state(root: &Path, session: &str, state: &TuiSessionState) -> bool {
    let Ok(payload) = serde_json::to_value(state) else {
        return false;
    };
    let Ok(resp) = request(
        root,
        Request::PutClientState {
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

impl WatchState {
    pub(crate) fn to_session_state(&self) -> TuiSessionState {
        TuiSessionState {
            focus: self.focus,
            follow: self.follow,
            selected_tx_id: self.txs.get(self.selected).map(|tx| tx.id),
            scroll: self.scroll,
            search_query: self.search_query.clone(),
            edits_only: self.edits_only,
            view_actor: self.view_actor.clone(),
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
        self.focus = saved.focus;
        self.follow = saved.follow;
        self.edits_only = saved.edits_only;
        // An agent with no rows left would hide the whole timeline.
        self.view_actor = saved
            .view_actor
            .clone()
            .filter(|actor| self.agents().iter().any(|(name, _)| name == actor));
        self.search_query.clone_from(&saved.search_query);
        self.sync_search_matcher();

        self.restore_stream_cursor(saved);
    }

    pub(crate) fn apply_snapshot(
        &mut self,
        snapshot: WorkspaceView,
        backlog: &[StampedEvent],
        restore_client_state: bool,
    ) {
        let live_cursor = self.to_session_state();
        self.txs = snapshot.txs;
        self.rebuild_diff_buffer();
        self.rows = crate::timeline(&self.txs, backlog, self.filter.as_deref());
        self.row_sel = 0;

        if restore_client_state {
            if let Some(raw_state) = snapshot.client_state
                && let Ok(saved) = serde_json::from_value::<TuiSessionState>(raw_state)
            {
                self.apply_session_state(&saved);
            } else if !self.txs.is_empty() {
                self.select_tx(0);
            }
        } else {
            self.apply_session_state(&live_cursor);
            self.status_msg = "reconnected".into();
        }
        if self.follow {
            let first = self.first_visible_row();
            self.select_row(first);
        } else {
            self.sync_row_to_tx();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample_state_for_tests;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tx_domain::protocol::TxSummary;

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
            staged_at_ms: 0,
            done_at_ms: 0,
            diff: format!("+line {id}\n+more {id}\n"),
        }
    }

    #[test]
    fn apply_snapshot_restores_saved_session_and_falls_back_on_corrupt_json() {
        let mut state = sample_state_for_tests();
        let saved = TuiSessionState {
            focus: FocusPane::Diff,
            follow: false,
            selected_tx_id: Some(2),
            scroll: 1,
            search_query: "target".into(),
            edits_only: false,
            view_actor: None,
        };
        let snapshot = WorkspaceView {
            state_seq: 10,
            txs: vec![sample_tx(3, "alice"), sample_tx(2, "bob")],
            client_state: Some(serde_json::to_value(&saved).expect("encode saved")),
        };

        state.apply_snapshot(snapshot, &[], true);
        assert_eq!(state.focus, FocusPane::Diff);
        assert!(!state.follow);
        assert_eq!(state.selected, 1);
        assert_eq!(state.search_query, "target");
        assert_eq!(state.rows.len(), 2, "each held tx has a timeline row");
        assert_eq!(state.row_sel, 1, "the timeline follows the restored tx");

        // Corrupt client_state JSON falls back cleanly without panicking.
        let mut fallback = sample_state_for_tests();
        let bad_snapshot = WorkspaceView {
            state_seq: 1,
            txs: vec![sample_tx(1, "alice")],
            client_state: Some(serde_json::json!({"focus": "unknown_future_pane"})),
        };
        fallback.apply_snapshot(bad_snapshot, &[], true);
        assert_eq!(fallback.focus, FocusPane::Transactions);
        assert_eq!(fallback.selected, 0);
    }

    #[test]
    fn restore_drops_a_saved_agent_view_with_no_rows() {
        let mut state = sample_state_for_tests();
        let saved = TuiSessionState {
            focus: FocusPane::Transactions,
            follow: false,
            selected_tx_id: None,
            scroll: 0,
            search_query: String::new(),
            edits_only: false,
            view_actor: Some("ghost".into()),
        };
        let snapshot = WorkspaceView {
            state_seq: 1,
            txs: vec![sample_tx(1, "alice")],
            client_state: Some(serde_json::to_value(&saved).expect("encode saved")),
        };

        state.apply_snapshot(snapshot, &[], true);

        assert!(state.view_actor.is_none(), "ghost has no rows");
        assert!(state.row_visible(0));
    }

    fn uppercase_line2_exec() -> Request {
        Request::Exec {
            program: r#"replace(
    file="app.rs",
    old=r"""
line2
""",
    new=r"""
LINE2
""",
)
stage()
"#
            .into(),
            actor: "alice".into(),
            intent: "uppercase".into(),
            diff: false,
        }
    }

    fn temp_root(name: &str) -> PathBuf {
        let seq = SESSION_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tx-tui-{name}-{}-{seq}", std::process::id()));
        fs::create_dir_all(root.join(".tx")).expect("create temp root");
        fs::write(root.join("app.rs"), "line1\nline2\n").expect("write app.rs");
        root
    }

    fn remove_root(root: &Path) {
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn exec_from_another_connection_reaches_watch_within_one_poll() {
        let root = temp_root("poll");
        let view = load_snapshot(&root, "default", None)
            .await
            .expect("snapshot");
        let mut sync_rx = spawn_sync_worker(root.clone(), "default".into(), None, view.state_seq);

        // `request` opens its own connection, as a separate `tx` process does.
        let resp = request(&root, uppercase_line2_exec()).await.expect("exec");
        assert_eq!(resp.exit_code, 0, "{}", resp.output);

        // One interval for the worker to wake, one more as margin for the read.
        let received = tokio::time::timeout(POLL_INTERVAL * 2, sync_rx.recv())
            .await
            .expect("no event within one poll interval")
            .expect("sync channel open");
        assert!(matches!(
            received,
            SyncMessage::LiveEvent(Event::TxApplied { .. }, at_ms) if at_ms > 0
        ));
        remove_root(&root);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn gap_in_the_event_log_reloads_a_full_snapshot() {
        let root = temp_root("gap");
        // tx-store-sqlite keeps the newest 1000 events, so 1001 peeks drop seq 1.
        let peek_root = root.clone();
        let last_seq = tokio::task::spawn_blocking(move || {
            for _ in 0..1001 {
                let peek = Request::Peek {
                    path: "app.rs".into(),
                    start: Some(1),
                    end: Some(1),
                    block: None,
                    actor: "alice".into(),
                };
                let resp = send_local(&peek_root, peek).expect("peek");
                assert_eq!(resp.exit_code, 0, "{}", resp.output);
            }
            EventFeed::open(&peek_root)
                .expect("open feed")
                .events_after(0)
                .expect("read events")
        })
        .await
        .expect("join peeks");
        assert!(last_seq.is_none(), "cursor 0 must see a gap");

        let mut sync_rx = spawn_sync_worker(root.clone(), "default".into(), None, 0);
        let received = tokio::time::timeout(POLL_INTERVAL * 5, sync_rx.recv())
            .await
            .expect("gap must reload a snapshot")
            .expect("sync channel open");
        let SyncMessage::Resynced { snapshot, backlog } = received else {
            panic!("gap must send a full snapshot first");
        };
        assert!(snapshot.state_seq >= 1001, "seq {}", snapshot.state_seq);
        assert_eq!(
            backlog.len(),
            BACKLOG_EVENTS,
            "a reload reads the newest events"
        );
        assert_eq!(
            backlog.last().map(|stamped| stamped.seq),
            Some(snapshot.state_seq)
        );

        // After the reload the cursor is current, so a new event arrives live.
        let resp = request(&root, uppercase_line2_exec()).await.expect("exec");
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        let live = tokio::time::timeout(POLL_INTERVAL * 5, sync_rx.recv())
            .await
            .expect("live event after reload")
            .expect("sync channel open");
        assert!(matches!(
            live,
            SyncMessage::LiveEvent(Event::TxApplied { .. }, _)
        ));
        remove_root(&root);
    }

    fn replace_of(path: &str, from: &str, to: &str, actor: &str) -> Request {
        Request::Exec {
            program: format!(
                "replace(\n    file=\"{path}\",\n    old=r\"\"\"\n{from}\n\"\"\",\n    new=r\"\"\"\n{to}\n\"\"\",\n)\nstage()\n"
            ),
            actor: actor.into(),
            intent: format!("{from} to {to}"),
            diff: false,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn live_events_leave_watch_with_the_txs_of_a_fresh_snapshot() {
        let root = temp_root("converge");
        fs::write(root.join("b.txt"), "b1\nb2\n").expect("write b.txt");
        let start = load_snapshot(&root, "default", None)
            .await
            .expect("snapshot");
        let mut state = sample_state_for_tests();
        let cursor = start.state_seq;
        state.apply_snapshot(start, &[], true);
        let mut sync_rx = spawn_sync_worker(root.clone(), "default".into(), None, cursor);

        let steps = [
            replace_of("app.rs", "line1", "L1", "alice"),
            replace_of("b.txt", "b1", "B1", "bob"),
            replace_of("app.rs", "line2", "L2", "alice"),
            Request::Undo {
                tx_id: Some(3),
                actor: "alice".into(),
            },
            Request::Reload {
                paths: vec!["b.txt".into()],
            },
            replace_of("b.txt", "b2", "B2", "bob"),
            replace_of("app.rs", "nomatch", "X", "alice"),
            Request::Commit {
                paths: vec!["app.rs".into()],
                actor: "alice".into(),
                json: false,
                all: false,
            },
            replace_of("app.rs", "L1", "again", "alice"),
        ];
        for step in steps {
            request(&root, step).await.expect("request");
        }

        while let Ok(Some(msg)) = tokio::time::timeout(POLL_INTERVAL * 5, sync_rx.recv()).await {
            let SyncMessage::LiveEvent(ev, at_ms) = msg else {
                panic!("the watcher must not need a resync");
            };
            crate::apply_event(&mut state, ev, at_ms);
        }

        let fresh = load_snapshot(&root, "default", None)
            .await
            .expect("fresh snapshot");
        let brief = |txs: &[TxSummary]| -> Vec<(u64, String)> {
            txs.iter().map(|tx| (tx.id, tx.status.clone())).collect()
        };
        assert_eq!(brief(&state.txs), brief(&fresh.txs));
        let statuses: Vec<&str> = state.txs.iter().map(|tx| tx.status.as_str()).collect();
        assert_eq!(
            statuses,
            ["staged", "staged", "reverted", "reverted", "committed"]
        );
        remove_root(&root);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn client_session_state_survives_a_watch_restart() {
        let root = temp_root("session");
        let saved = TuiSessionState {
            focus: FocusPane::Diff,
            follow: false,
            selected_tx_id: Some(3),
            scroll: 2,
            search_query: "line".into(),
            edits_only: true,
            view_actor: Some("worker-b".into()),
        };
        assert!(save_client_state(&root, "pane-a", &saved).await);

        // A new watch starts from a fresh snapshot of the store.
        let view = load_snapshot(&root, "pane-a", None)
            .await
            .expect("snapshot");
        let raw = view.client_state.expect("saved client state");
        let restored: TuiSessionState = serde_json::from_value(raw).expect("decode state");
        assert_eq!(restored, saved);

        let other = load_snapshot(&root, "pane-b", None)
            .await
            .expect("snapshot");
        assert!(other.client_state.is_none(), "sessions must not leak");
        remove_root(&root);
    }

    fn saved_stream_state(
        follow: bool,
        selected_tx_id: Option<u64>,
        scroll: usize,
    ) -> TuiSessionState {
        TuiSessionState {
            focus: FocusPane::Transactions,
            follow,
            selected_tx_id,
            scroll,
            search_query: String::new(),
            edits_only: false,
            view_actor: None,
        }
    }

    #[test]
    fn apply_session_state_syncs_stream_follow() {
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
}
