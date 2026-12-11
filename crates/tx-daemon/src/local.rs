//! The in-process path: each `tx` command runs its request in its own
//! process. The state database serializes the writers, so no daemon holds
//! the workspace.

use crate::socket::db_path_for_root;
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};
use tx_app::{EventsAfter, OsFileStore, Store, handle};
use tx_domain::protocol::{Event, Request, Response};
use tx_store_sqlite::SqliteStore;

/// Run `req` in this process against the workspace at `root`.
pub fn send_local(root: &Path, req: Request) -> Result<Response> {
    let files = OsFileStore::new(root).map_err(|err| anyhow!(err))?;
    let mut store = SqliteStore::open(&db_path_for_root(root)?)?;
    let handled = handle(files, &mut store, req).map_err(|err| anyhow!(err))?;
    Ok(handled.response)
}

/// True when `root` has a state database.
pub fn has_state(root: &Path) -> bool {
    db_path_for_root(root).is_ok_and(|db| db.exists())
}

/// The nearest ancestor of `dir` (itself included) that has a state
/// database, else `dir`.
pub fn root_with_state(dir: &Path) -> PathBuf {
    dir.ancestors()
        .find(|ancestor| has_state(ancestor))
        .unwrap_or(dir)
        .to_path_buf()
}

/// The stored events after `seq`, oldest first. `None` means that the
/// store dropped some of them, so the reader must load a snapshot.
pub fn events_after_local(root: &Path, seq: u64) -> Result<Option<Vec<(u64, Event)>>> {
    let store = SqliteStore::open(&db_path_for_root(root)?)?;
    match Store::events_after(&store, seq).map_err(|err| anyhow!(err))? {
        EventsAfter::Events(events) => Ok(Some(events)),
        EventsAfter::Gap => Ok(None),
    }
}
