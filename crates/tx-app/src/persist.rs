//! The rows a request changes, written to the `Store` port in one step.

use crate::workspace::TxRecord;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use tx_domain::buffer::Buffer;

/// Incremental persistence update applied to SQLite without rewriting untouched rows.
#[derive(Debug, Default)]
pub struct PersistDelta {
    pub next_tx_id: Option<u64>,
    pub state_seq: Option<u64>,
    pub upsert_buffers: BTreeMap<PathBuf, Buffer>,
    pub delete_buffers: BTreeSet<PathBuf>,
    pub upsert_tx_log: BTreeMap<u64, TxRecord>,
    /// Delete finished tx rows with an id below this one.
    pub delete_finished_tx_before: Option<u64>,
    /// Delete tx rows by id, for finished txs that the log cap already dropped.
    pub delete_tx_ids: BTreeSet<u64>,
    /// The version at which an actor last read a file, and the disk hash of
    /// the text it showed, by (actor, file).
    pub upsert_reads: BTreeMap<(String, PathBuf), (u64, String)>,
}

impl PersistDelta {
    pub fn is_empty(&self) -> bool {
        self.upsert_reads.is_empty() && self.is_empty_but_reads()
    }

    /// True when nothing is set except, possibly, new reads.
    pub fn is_empty_but_reads(&self) -> bool {
        self.next_tx_id.is_none()
            && self.state_seq.is_none()
            && self.upsert_buffers.is_empty()
            && self.delete_buffers.is_empty()
            && self.upsert_tx_log.is_empty()
            && self.delete_finished_tx_before.is_none()
            && self.delete_tx_ids.is_empty()
    }
}
