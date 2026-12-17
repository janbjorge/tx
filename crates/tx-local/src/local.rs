//! Each `tx` command runs its request in its own process. The state
//! database serializes the writers.

use crate::root::state_db_path;
use anyhow::{Result, anyhow};
use std::path::Path;
use tx_app::{EventsAfter, Job, OsFileStore, RunReport, Store, Tracked, ViewHost, handle, run};
use tx_domain::protocol::{Event, Request, Response};
use tx_store_sqlite::SqliteStore;

/// Run `req` in this process against the workspace at `root`.
pub fn send_local(root: &Path, req: Request) -> Result<Response> {
    let files = OsFileStore::new(root).map_err(|err| anyhow!(err))?;
    let mut store = SqliteStore::open(&state_db_path(root))?;
    let handled = handle(files, &mut store, req).map_err(|err| anyhow!(err))?;
    Ok(handled.response)
}

/// Run `job` in this process against the workspace at `root`. The use case
/// opens one file store for each phase, so it takes a way to make them.
pub fn run_local<H: ViewHost, T: Tracked>(
    root: &Path,
    host: &H,
    tracked: &T,
    job: &Job<'_>,
) -> Result<RunReport> {
    OsFileStore::new(root).map_err(|err| anyhow!(err))?;
    let mut store = SqliteStore::open(&state_db_path(root))?;
    let files = || OsFileStore::new(root).expect("the root was checked above");
    Ok(run(files, &mut store, host, tracked, job))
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
    pub fn events_after(&mut self, seq: u64) -> Result<Option<Vec<(u64, Event)>>> {
        // Read the version before the events: a commit during the query
        // then shows as a new version at the next call.
        let version = self.store.data_version()?;
        if self.seen == Some((version, seq)) {
            return Ok(Some(Vec::new()));
        }
        let EventsAfter::Events(events) =
            Store::events_after(&self.store, seq).map_err(|err| anyhow!(err))?
        else {
            self.seen = None;
            return Ok(None);
        };
        let next = events.last().map_or(seq, |(last, _)| *last);
        self.seen = Some((version, next));
        Ok(Some(events))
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
        let Some(&(next, _)) = events.last() else {
            panic!("the peek must reach the feed");
        };
        let after = feed.events_after(next).expect("read").expect("no gap");
        assert!(after.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
