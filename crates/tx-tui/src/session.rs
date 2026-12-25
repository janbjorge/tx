use crate::{BACKLOG_EVENTS, MAX_WATCH_TXS, ReadText, RowKind, WatchState};
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tx_domain::protocol::{Event, Request, Response, StampedEvent, WorkspaceView};
use tx_local::{EventFeed, send_local};

/// How often watch reads the store for new events.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(100);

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

/// Run `req` in this process, as the CLI does. SQLite blocks, so it runs
/// off the async runtime.
pub(crate) async fn request(root: &Path, req: Request) -> Result<Response> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || send_local(&root, req)).await?
}

pub(crate) async fn load_snapshot(root: &Path, filter: Option<&str>) -> Result<WorkspaceView> {
    let resp = request(
        root,
        Request::Snapshot {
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

/// Load the text of the selected peek or outline. It loads one time for
/// each selection, so the text stays still while a person reads it.
pub(crate) async fn load_read_text(root: &Path, state: &mut WatchState) {
    if state.shown_read().is_some() {
        return;
    }
    state.read_text = None;
    let Some(of) = state.rows.get(state.row_sel).map(|row| row.kind.clone()) else {
        return;
    };
    let RowKind::Focus {
        action,
        path,
        start,
        end,
        version,
    } = &of
    else {
        return;
    };
    let show = Request::Show {
        path: path.clone(),
        start: *start,
        end: *end,
        folds: action == "outline",
    };
    let lines = match request(root, show).await {
        Ok(resp) => read_lines(&resp, *version),
        Err(err) => vec![format!("request failed: {err}")],
    };
    state.read_text = Some(ReadText {
        of,
        lines,
        scroll: 0,
    });
}

/// The lines of a `Show` reply, below a note when the file is no longer at
/// the version `seen` that the agent read.
fn read_lines(resp: &Response, seen: Option<u64>) -> Vec<String> {
    let now = resp.data.as_ref().and_then(|data| data["version"].as_u64());
    let mut lines = Vec::new();
    if let (Some(seen), Some(now)) = (seen, now)
        && seen != now
    {
        lines.push(format!(
            "changed since this read: the agent saw v{seen}, this is v{now}"
        ));
    }
    lines.extend(resp.output.lines().map(str::to_string));
    lines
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
    filter: Option<&str>,
    feed: &mut Option<EventFeed>,
) -> Result<(WorkspaceView, Vec<StampedEvent>)> {
    let view = load_snapshot(root, filter).await?;
    let upto = view.state_seq;
    let backlog = with_feed(root, feed, move |held| held.recent(upto, BACKLOG_EVENTS)).await?;
    Ok((view, backlog))
}

/// One poll. It reads the events after `cursor`. Without a cursor, or
/// after a gap, it loads a full snapshot instead (ADR-0009). It returns
/// the new cursor, `None` after a failed read, and the messages to send.
async fn poll_once(
    root: &Path,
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
    match load_view(root, filter, feed).await {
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
            let (next, messages) = poll_once(&root, filter.as_deref(), &mut feed, cursor).await;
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

impl WatchState {
    /// Select tx `shown` again after the txs changed, at `scroll` while that
    /// line stays in its diff. Follow mode selects the newest tx.
    fn restore_stream_cursor(&mut self, shown: Option<u64>, scroll: usize) {
        if self.txs.is_empty() {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.follow {
            self.select_tx(0);
            return;
        }
        let Some(tx_id) = shown else {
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
        let clamped = scroll.min(self.max_diff_scroll());
        if self.diff_buffer.tx_index_at_line(clamped) == Some(idx) {
            self.scroll = clamped;
        } else if let Some(start) = self.diff_buffer.section_start(idx) {
            self.scroll = start.min(self.max_diff_scroll());
        } else {
            self.scroll = clamped;
        }
    }

    /// Replace the txs and the timeline. The view keeps its selection.
    pub(crate) fn apply_snapshot(&mut self, snapshot: WorkspaceView, backlog: &[StampedEvent]) {
        let shown = self.txs.get(self.selected).map(|tx| tx.id);
        let scroll = self.scroll;
        self.txs = snapshot.txs;
        self.rebuild_diff_buffer();
        self.rows = crate::timeline(&self.txs, backlog, self.filter.as_deref());
        self.row_sel = 0;
        // An agent with no rows left would hide the whole timeline.
        let picked = self.view_actor.take();
        self.view_actor =
            picked.filter(|actor| self.agents().iter().any(|(name, _)| name == actor));
        self.restore_stream_cursor(shown, scroll);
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
    fn a_new_snapshot_keeps_the_selection_and_drops_an_agent_with_no_rows() {
        let view = |txs| WorkspaceView { state_seq: 10, txs };
        let first = vec![sample_tx(2, "bob"), sample_tx(1, "alice")];
        let mut state = sample_state_for_tests();
        state.apply_snapshot(view(first.clone()), &[]);
        assert_eq!(state.selected, 0);
        assert_eq!(state.rows.len(), 2, "each held tx has a timeline row");

        state.follow = false;
        state.select_tx(1);
        state.view_actor = Some("ghost".into());
        let mut newer = vec![sample_tx(3, "bob")];
        newer.extend(first);
        state.apply_snapshot(view(newer), &[]);
        assert_eq!(state.selected, 2);
        assert_eq!(state.row_sel, 2, "the timeline follows the kept tx");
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
    async fn a_selected_peek_shows_its_text_and_a_later_change() {
        let root = temp_root("read-text");
        let peek = Request::Peek {
            path: "app.rs".into(),
            start: Some(2),
            end: Some(2),
            block: None,
            actor: "alice".into(),
        };
        let resp = request(&root, peek).await.expect("peek");
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        let (view, backlog) = load_view(&root, None, &mut None).await.expect("view");
        let seq = view.state_seq;
        let mut state = sample_state_for_tests();
        state.apply_snapshot(view, &backlog);

        load_read_text(&root, &mut state).await;
        let shown = state.shown_read().expect("text").lines.clone();
        assert_eq!(shown, ["app.rs@v1  2..2 (1/2 lines)", "2|line2"]);

        let resp = request(&root, uppercase_line2_exec()).await.expect("exec");
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
        load_read_text(&root, &mut state).await;
        let still = &state.shown_read().expect("text").lines;
        assert_eq!(*still, shown, "a loaded text does not move");

        state.read_text = None;
        load_read_text(&root, &mut state).await;
        let later = &state.shown_read().expect("text").lines;
        assert!(later[0].starts_with("changed since this read"), "{later:?}");
        assert_eq!(later[2], "2|LINE2");

        let after = load_snapshot(&root, None).await.expect("snapshot");
        assert_eq!(after.state_seq, seq + 1, "only the exec left an event");
        remove_root(&root);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn exec_from_another_connection_reaches_watch_within_one_poll() {
        let root = temp_root("poll");
        let view = load_snapshot(&root, None).await.expect("snapshot");
        let mut sync_rx = spawn_sync_worker(root.clone(), None, view.state_seq);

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

        let mut sync_rx = spawn_sync_worker(root.clone(), None, 0);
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
                "replace(\n    file=\"{path}\",\n    old=r\"\"\"\n{from}\n\"\"\",\n    new=r\"\"\"\n{to}\n\"\"\",\n)\n"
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
        let start = load_snapshot(&root, None).await.expect("snapshot");
        let mut state = sample_state_for_tests();
        let cursor = start.state_seq;
        state.apply_snapshot(start, &[]);
        let mut sync_rx = spawn_sync_worker(root.clone(), None, cursor);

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

        let fresh = load_snapshot(&root, None).await.expect("fresh snapshot");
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

    #[test]
    fn the_stream_cursor_follows_the_newest_tx_or_stays_on_the_shown_one() {
        let mut follow_state = sample_state_for_tests();
        follow_state.diff_height = 2;
        follow_state.txs = vec![sample_tx(2, "bob"), sample_tx(1, "alice")];
        follow_state.rebuild_diff_buffer();
        follow_state.restore_stream_cursor(Some(1), 0);
        assert_eq!(
            follow_state.selected, 0,
            "follow mode must pin selection to newest tx"
        );
        assert_eq!(follow_state.scroll, 0);

        let mut unfollow_state = sample_state_for_tests();
        unfollow_state.follow = false;
        unfollow_state.diff_height = 2;
        unfollow_state.txs = vec![sample_tx(2, "bob"), sample_tx(1, "alice")];
        unfollow_state.rebuild_diff_buffer();
        let section_one = unfollow_state
            .diff_buffer
            .section_start(1)
            .expect("section 1 exists");
        unfollow_state.restore_stream_cursor(Some(1), 0);
        assert_eq!(unfollow_state.selected, 1);
        assert_eq!(
            unfollow_state.scroll, section_one,
            "scroll must align with selected tx section"
        );

        // In-section scroll offset is preserved when already inside section 1.
        unfollow_state.restore_stream_cursor(Some(1), section_one + 1);
        assert_eq!(unfollow_state.selected, 1);
        assert_eq!(unfollow_state.scroll, section_one + 1);

        // Empty txs resets selection and scroll to 0.
        let mut empty_state = sample_state_for_tests();
        empty_state.selected = 3;
        empty_state.scroll = 9;
        empty_state.restore_stream_cursor(Some(1), 0);
        assert_eq!(empty_state.selected, 0);
        assert_eq!(empty_state.scroll, 0);
    }
}
