//! Each `tx` command runs its request in its own process. The state
//! database serializes the writers.

use crate::root::state_db_path;
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};
use tx_app::{OsFileStore, handle};
use tx_domain::protocol::{Request, Response, StampedEvent};
use tx_store_sqlite::SqliteStore;

/// One open state database for several requests. Each request still runs
/// in its own transaction. A chain of requests saves the cost of one
/// open and one close for each request.
pub struct LocalSession {
    root: PathBuf,
    store: SqliteStore,
}

impl LocalSession {
    pub fn open(root: &Path) -> Result<Self> {
        let store = SqliteStore::open(&state_db_path(root))?;
        Ok(Self {
            root: root.to_path_buf(),
            store,
        })
    }

    /// Run `cmd` on a view of the staged edits of `actor` (see `tx_app::run`).
    pub fn run_view<B: tx_app::Sandbox>(
        &mut self,
        actor: &str,
        sandbox: &B,
        cmd: &[String],
    ) -> Result<i32> {
        let files = OsFileStore::new(&self.root).map_err(|err| anyhow!(err))?;
        tx_app::run(files, &mut self.store, actor, sandbox, cmd, &[]).map_err(|err| anyhow!(err))
    }

    /// Run `req` in its own transaction against the workspace.
    pub fn send(&mut self, req: Request) -> Result<Response> {
        let files = OsFileStore::new(&self.root).map_err(|err| anyhow!(err))?;
        let is_commit = matches!(req, Request::Commit { .. });
        let handled = handle(files, &mut self.store, req).map_err(|err| anyhow!(err))?;
        if is_commit {
            // The commit is saved. A failure here only leaves the file large
            // until a later commit.
            let _ = self.store.reclaim_space();
        }
        Ok(handled.response)
    }
}

/// Run `req` in this process against the workspace at `root`.
pub fn send_local(root: &Path, req: Request) -> Result<Response> {
    LocalSession::open(root)?.send(req)
}

/// Reads new events for a watcher over one kept connection. It skips the
/// query while no other connection has committed since the last read.
pub struct EventFeed {
    store: SqliteStore,
    seen: Option<(i64, u64)>,
}

impl EventFeed {
    pub fn open(root: &Path) -> Result<Self> {
        let store = SqliteStore::open(&state_db_path(root))?;
        Ok(Self { store, seen: None })
    }

    /// The stored events after `seq`, oldest first. `None` means that the
    /// store dropped some of them, so the reader must load a snapshot.
    pub fn events_after(&mut self, seq: u64) -> Result<Option<Vec<StampedEvent>>> {
        // Read the version before the events: a commit during the query
        // then shows as a new version at the next call.
        let version = self.store.data_version()?;
        if self.seen == Some((version, seq)) {
            return Ok(Some(Vec::new()));
        }
        let Some(events) = self.store.stamped_events_after(seq)? else {
            self.seen = None;
            return Ok(None);
        };
        let next = events.last().map_or(seq, |last| last.seq);
        self.seen = Some((version, next));
        Ok(Some(events))
    }

    /// Up to `limit` of the newest events numbered `upto` or lower,
    /// oldest first: the history before a snapshot at `upto`.
    pub fn recent(&self, upto: u64, limit: usize) -> Result<Vec<StampedEvent>> {
        self.store.recent_stamped_events(upto, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tx-local-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".tx")).expect("create root");
        std::fs::write(root.join("app.rs"), "line1\n").expect("write app.rs");
        root
    }

    fn peek(root: &Path) {
        let req = Request::Peek {
            path: "app.rs".into(),
            start: Some(1),
            end: Some(1),
            block: None,
            actor: "alice".into(),
        };
        let resp = send_local(root, req).expect("peek");
        assert_eq!(resp.exit_code, 0, "{}", resp.output);
    }

    fn peek_of(path: &str) -> Request {
        Request::Peek {
            path: path.into(),
            start: Some(1),
            end: Some(1),
            block: None,
            actor: "alice".into(),
        }
    }

    #[test]
    fn a_session_gives_the_replies_of_separate_send_local_calls() {
        let root = temp_root("session");
        let mut session = LocalSession::open(&root).expect("open session");
        for path in ["app.rs", "missing.rs", "app.rs"] {
            let shared = session.send(peek_of(path)).expect("shared send");
            let single = send_local(&root, peek_of(path)).expect("single send");
            assert_eq!(shared.exit_code, single.exit_code);
            assert_eq!(shared.output, single.output);
        }
        let missing = session.send(peek_of("missing.rs")).expect("missing send");
        assert_ne!(missing.exit_code, 0, "{}", missing.output);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn event_feed_sees_a_commit_from_another_connection_after_idle_reads() {
        let root = temp_root("feed");
        let mut feed = EventFeed::open(&root).expect("open feed");
        let first = feed.events_after(0).expect("first read").expect("no gap");
        assert!(first.is_empty());
        let idle = feed.events_after(0).expect("idle read").expect("no gap");
        assert!(idle.is_empty());

        // send_local opens its own connection, as another tx process does.
        peek(&root);
        let events = feed.events_after(0).expect("read").expect("no gap");
        let Some(next) = events.last().map(|last| last.seq) else {
            panic!("the peek must reach the feed");
        };
        let after = feed.events_after(next).expect("read").expect("no gap");
        assert!(after.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
