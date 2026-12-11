//! Coalescing writer thread that keeps SQLite writes off the request path.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use tx_app::PersistDelta;
use tx_store_sqlite::SqliteStore;

#[derive(Default)]
struct PendingQueue {
    pending: PersistDelta,
    closed: bool,
    worker_exited: bool,
    enqueued_gen: u64,
    flushed_gen: u64,
    last_error: Option<String>,
}

struct SharedQueue {
    state: Mutex<PendingQueue>,
    work_available: Condvar,
    flush_complete: Condvar,
}

/// Asynchronous coalescing writer that merges pending deltas in place into a
/// single bounded `PersistDelta` and commits them off the request hot path.
pub struct StorageWriter {
    shared: Arc<SharedQueue>,
    handle: Option<JoinHandle<()>>,
}

impl StorageWriter {
    pub fn spawn(mut store: SqliteStore) -> Self {
        let shared = Arc::new(SharedQueue {
            state: Mutex::new(PendingQueue::default()),
            work_available: Condvar::new(),
            flush_complete: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        let handle = thread::spawn(move || {
            loop {
                let (taken, batch_gen) = {
                    let mut queue = worker_shared
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    while (queue.pending.is_empty() || queue.enqueued_gen == queue.flushed_gen)
                        && !queue.closed
                    {
                        queue = worker_shared
                            .work_available
                            .wait(queue)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                    if (queue.pending.is_empty() || queue.enqueued_gen == queue.flushed_gen)
                        && queue.closed
                    {
                        queue.worker_exited = true;
                        worker_shared.flush_complete.notify_all();
                        break;
                    }
                    let taken = std::mem::take(&mut queue.pending);
                    let batch_gen = queue.enqueued_gen;
                    (taken, batch_gen)
                };

                let apply_result = store.apply_delta(&taken);

                let mut queue = worker_shared
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                match apply_result {
                    Ok(()) => queue.last_error = None,
                    Err(err) => {
                        let mut combined = taken;
                        combined.merge(std::mem::take(&mut queue.pending));
                        queue.pending = combined;
                        queue.last_error = Some(format!("{err:#}"));
                    }
                }
                queue.flushed_gen = batch_gen;
                worker_shared.flush_complete.notify_all();
            }
        });
        Self {
            shared,
            handle: Some(handle),
        }
    }

    pub fn enqueue_delta(&self, delta: PersistDelta) {
        if delta.is_empty() {
            return;
        }
        let mut queue = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queue.closed {
            return;
        }
        queue.pending.merge(delta);
        queue.enqueued_gen = queue.enqueued_gen.saturating_add(1);
        self.shared.work_available.notify_one();
    }

    pub fn last_error(&self) -> Option<String> {
        let queue = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        queue.last_error.clone()
    }

    pub fn flush(&self) {
        let mut queue = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !queue.pending.is_empty() && queue.enqueued_gen == queue.flushed_gen && !queue.closed {
            queue.enqueued_gen = queue.enqueued_gen.saturating_add(1);
            self.shared.work_available.notify_one();
        }
        let target_gen = queue.enqueued_gen;
        while queue.flushed_gen < target_gen && !queue.worker_exited {
            queue = self
                .shared
                .flush_complete
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn finish(&mut self) {
        {
            let mut queue = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            queue.closed = true;
            self.shared.work_available.notify_one();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for StorageWriter {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tx_app::{LogDetail, TxRecord, TxStatus};
    use tx_domain::buffer::Buffer;

    fn temp_db_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        std::env::temp_dir().join(format!("tx_storage_{label}_{nanos}.db"))
    }

    #[test]
    fn writer_coalesces_queued_deltas_and_flushes_on_finish() {
        let path = temp_db_path("writer");
        let store = SqliteStore::open(&path).expect("open");
        let mut writer = StorageWriter::spawn(store);

        for next_id in 2..=20 {
            writer.enqueue_delta(PersistDelta {
                next_tx_id: Some(next_id),
                ..PersistDelta::default()
            });
        }
        writer.finish();

        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot(LogDetail::Full)
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 20);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writer_records_last_error_on_failure_and_clears_on_success() {
        let path = temp_db_path("writer_error_recovery");
        let store = SqliteStore::open(&path).expect("open");
        let sabotage = Connection::open(&path).expect("open sabotage conn");
        sabotage
            .execute_batch("DROP TABLE meta;")
            .expect("drop meta table");

        let mut writer = StorageWriter::spawn(store);
        assert!(writer.last_error().is_none());

        writer.enqueue_delta(PersistDelta {
            next_tx_id: Some(2),
            ..PersistDelta::default()
        });
        writer.flush();

        let err = writer
            .last_error()
            .expect("failed sqlite write must record last_error");
        assert!(
            err.contains("meta"),
            "expected error mentioning missing meta table, got: {err}"
        );

        sabotage
            .execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .expect("recreate meta table");
        writer.enqueue_delta(PersistDelta {
            next_tx_id: Some(3),
            ..PersistDelta::default()
        });
        writer.flush();
        assert!(
            writer.last_error().is_none(),
            "subsequent successful write must clear last_error"
        );

        writer.finish();
        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot(LogDetail::Full)
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 3);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writer_preserves_and_retries_failed_delta_on_next_write() {
        let path = temp_db_path("writer_retry_failed_delta");
        let store = SqliteStore::open(&path).expect("open");
        let sabotage = Connection::open(&path).expect("open sabotage conn");
        sabotage
            .execute_batch("DROP TABLE meta;")
            .expect("drop meta table");

        let mut writer = StorageWriter::spawn(store);

        let rel_path = PathBuf::from("src/retry.rs");
        let mut buf = Buffer::from_bytes(rel_path.clone(), b"before\n").expect("buf");
        buf.lines[0] = "after".into();
        buf.version = 2;

        let mut first = PersistDelta {
            next_tx_id: Some(7),
            state_seq: Some(11),
            ..PersistDelta::default()
        };
        first.upsert_buffers.insert(rel_path.clone(), buf);
        first.upsert_tx_log.insert(
            6,
            TxRecord {
                id: 6,
                actor: "agent-1".into(),
                intent: "retry edit".into(),
                script: String::new(),
                status: TxStatus::Staged,
                files: vec![rel_path],
                added: 1,
                removed: 1,
                diff: String::new(),
                inverse_ops: Vec::new(),
            },
        );

        writer.enqueue_delta(first);
        writer.flush();
        assert!(
            writer.last_error().is_some(),
            "failed write needs last_error"
        );

        sabotage
            .execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .expect("recreate meta table");

        writer.enqueue_delta(PersistDelta {
            next_tx_id: Some(7),
            ..PersistDelta::default()
        });
        writer.flush();
        assert!(
            writer.last_error().is_none(),
            "retry after restoring meta must succeed and clear last_error"
        );

        writer.finish();
        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot(LogDetail::Full)
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 7);
        assert_eq!(loaded.state_seq, 11);
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].lines[0], "after");
        assert_eq!(loaded.tx_log.len(), 1);
        assert_eq!(loaded.tx_log[0].id, 6);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn writer_flush_retries_pending_delta_without_new_enqueue() {
        let path = temp_db_path("writer_flush_retry");
        let store = SqliteStore::open(&path).expect("open");
        let sabotage = Connection::open(&path).expect("open sabotage conn");
        sabotage
            .execute_batch("DROP TABLE meta;")
            .expect("drop meta table");

        let mut writer = StorageWriter::spawn(store);
        writer.enqueue_delta(PersistDelta {
            next_tx_id: Some(9),
            ..PersistDelta::default()
        });
        writer.flush();
        assert!(writer.last_error().is_some());

        sabotage
            .execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .expect("recreate meta table");
        writer.flush();
        assert!(
            writer.last_error().is_none(),
            "flush after fixing db must retry preserved delta"
        );

        writer.finish();
        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot(LogDetail::Full)
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 9);
        let _ = std::fs::remove_file(&path);
    }
}
