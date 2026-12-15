//! The rows a request changes, written to the `Store` port in one step.

use crate::workspace::TxRecord;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use tx_domain::buffer::Buffer;
use tx_domain::protocol::{ConflictInfo, FocusInfo};

/// Newest client sessions that the store keeps.
pub const MAX_CLIENT_SESSIONS: usize = 64;

/// Insertion-ordered map of client session states preserving recency across merges.
#[derive(Debug, Default, Clone)]
pub struct OrderedSessions(Vec<(String, serde_json::Value)>);

impl OrderedSessions {
    pub fn insert(&mut self, key: String, value: serde_json::Value) {
        self.remove(&key);
        self.0.push((key, value));
    }

    pub fn remove(&mut self, key: &str) -> Option<serde_json::Value> {
        let index = self.0.iter().position(|(existing, _)| existing == key)?;
        Some(self.0.remove(index).1)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (String, serde_json::Value)> {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a OrderedSessions {
    type Item = &'a (String, serde_json::Value);
    type IntoIter = std::slice::Iter<'a, (String, serde_json::Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// Incremental persistence update applied to SQLite without rewriting untouched rows.
#[derive(Debug, Default)]
pub struct PersistDelta {
    pub next_tx_id: Option<u64>,
    pub state_seq: Option<u64>,
    pub last_focus: Option<FocusInfo>,
    pub replace_conflicts: Option<Vec<ConflictInfo>>,
    pub upsert_buffers: BTreeMap<PathBuf, Buffer>,
    pub delete_buffers: BTreeSet<PathBuf>,
    pub upsert_tx_log: BTreeMap<u64, TxRecord>,
    /// Delete finished tx rows with an id below this one.
    pub delete_finished_tx_before: Option<u64>,
    /// Delete tx rows by id, for finished txs that the log cap already dropped.
    pub delete_tx_ids: BTreeSet<u64>,
    pub upsert_client_sessions: OrderedSessions,
    pub delete_client_sessions: BTreeSet<String>,
    /// The version at which an actor last read a file, by (actor, file).
    pub upsert_reads: BTreeMap<(String, PathBuf), u64>,
}

impl PersistDelta {
    pub fn is_empty(&self) -> bool {
        self.upsert_reads.is_empty() && self.is_empty_but_reads()
    }

    /// True when nothing is set except, possibly, new reads.
    pub fn is_empty_but_reads(&self) -> bool {
        self.next_tx_id.is_none()
            && self.state_seq.is_none()
            && self.last_focus.is_none()
            && self.replace_conflicts.is_none()
            && self.upsert_buffers.is_empty()
            && self.delete_buffers.is_empty()
            && self.upsert_tx_log.is_empty()
            && self.delete_finished_tx_before.is_none()
            && self.delete_tx_ids.is_empty()
            && self.upsert_client_sessions.is_empty()
            && self.delete_client_sessions.is_empty()
    }
}
