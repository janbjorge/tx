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

    pub fn contains_key(&self, key: &str) -> bool {
        self.0.iter().any(|(existing, _)| existing == key)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, (String, serde_json::Value)> {
        self.0.iter()
    }
}

impl IntoIterator for OrderedSessions {
    type Item = (String, serde_json::Value);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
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

    pub fn merge(&mut self, other: Self) {
        if let Some(next_id) = other.next_tx_id {
            self.next_tx_id = Some(self.next_tx_id.map_or(next_id, |prev| prev.max(next_id)));
        }
        if let Some(seq) = other.state_seq {
            self.state_seq = Some(self.state_seq.map_or(seq, |prev| prev.max(seq)));
        }
        if let Some(focus) = other.last_focus {
            self.last_focus = Some(focus);
        }
        if let Some(conflicts) = other.replace_conflicts {
            self.replace_conflicts = Some(conflicts);
        }
        for (path, buf) in other.upsert_buffers {
            self.delete_buffers.remove(&path);
            self.upsert_buffers.insert(path, buf);
        }
        for path in other.delete_buffers {
            self.upsert_buffers.remove(&path);
            self.delete_buffers.insert(path);
        }
        for (tx_id, record) in other.upsert_tx_log {
            self.upsert_tx_log.insert(tx_id, record);
        }
        for tx_id in other.delete_tx_ids {
            self.upsert_tx_log.remove(&tx_id);
            self.delete_tx_ids.insert(tx_id);
        }
        self.delete_finished_tx_before = self
            .delete_finished_tx_before
            .max(other.delete_finished_tx_before);
        for (session_id, state) in other.upsert_client_sessions {
            self.delete_client_sessions.remove(&session_id);
            self.upsert_client_sessions.insert(session_id, state);
        }
        for session_id in other.delete_client_sessions {
            self.upsert_client_sessions.remove(&session_id);
            self.delete_client_sessions.insert(session_id);
        }
        self.upsert_reads.extend(other.upsert_reads);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_merge_coalesces_conflicts_and_deletes_in_place() {
        let mut combined = PersistDelta::default();
        let path_a = PathBuf::from("a.txt");
        let path_b = PathBuf::from("b.txt");
        let buf_a1 = Buffer::from_bytes(path_a.clone(), b"one\n").expect("buf a1");
        let mut buf_a2 = Buffer::from_bytes(path_a.clone(), b"two\n").expect("buf a2");
        buf_a2.version = 3;
        let buf_b = Buffer::from_bytes(path_b.clone(), b"bee\n").expect("buf b");

        let mut first = PersistDelta {
            next_tx_id: Some(5),
            ..PersistDelta::default()
        };
        first.upsert_buffers.insert(path_a.clone(), buf_a1);
        first.upsert_buffers.insert(path_b.clone(), buf_b);
        combined.merge(first);

        let mut reset_and_delete = PersistDelta {
            next_tx_id: Some(3),
            ..PersistDelta::default()
        };
        reset_and_delete.delete_buffers.insert(path_a.clone());
        reset_and_delete.delete_buffers.insert(path_b.clone());
        combined.merge(reset_and_delete);

        let mut re_upsert = PersistDelta::default();
        re_upsert.upsert_buffers.insert(path_a.clone(), buf_a2);
        combined.merge(re_upsert);

        assert_eq!(combined.next_tx_id, Some(5));
        assert!(combined.upsert_buffers.contains_key(&path_a));
        assert_eq!(combined.upsert_buffers[&path_a].version, 3);
        assert!(!combined.delete_buffers.contains(&path_a));
        assert!(!combined.upsert_buffers.contains_key(&path_b));
        assert!(combined.delete_buffers.contains(&path_b));
    }
}
