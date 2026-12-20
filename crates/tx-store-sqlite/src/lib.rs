//! SQLite adapter for the `Store` port of `tx-app`.

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tx_app::{
    EventsAfter, InverseSplice, LogDetail, MAX_CLIENT_SESSIONS, OrderedSessions, PersistDelta,
    Store, TxRecord, TxStatus, WorkspaceSnapshot,
};
use tx_domain::buffer::{Buffer, LineDelta};
use tx_domain::protocol::{ConflictInfo, Event, FocusInfo, StampedEvent};

/// Newest events that the store keeps for readers that poll.
pub const EVENT_LIMIT: u64 = 1000;

// A commit, or a `tx find` that has a read to save, keeps the write lock
// while it works, so wait long for it.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// A clean buffer or a read that no request saved for this long is dropped.
const IDLE_ROW_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;

const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_sessions.sql")),
    (3, include_str!("../migrations/0003_session_recency.sql")),
    (
        4,
        include_str!("../migrations/0004_buffer_base_version.sql"),
    ),
    (5, include_str!("../migrations/0005_tx_script.sql")),
    (6, include_str!("../migrations/0006_buffer_bom.sql")),
    (7, include_str!("../migrations/0007_drop_metrics.sql")),
    (8, include_str!("../migrations/0008_events.sql")),
    (9, include_str!("../migrations/0009_reads.sql")),
    (10, include_str!("../migrations/0010_event_time.sql")),
    (11, include_str!("../migrations/0011_row_age.sql")),
    (12, include_str!("../migrations/0012_tx_time.sql")),
];

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db {}", path.display()))?;
        configure_connection(&conn)?;
        run_migrations(&conn)?;
        Ok(Self { conn })
    }

    /// Changes after another connection commits to the database. A commit
    /// on this connection leaves it as it is.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }

    pub fn load_snapshot(&self, log: LogDetail) -> Result<Option<WorkspaceSnapshot>> {
        self.load_with(log, None)
    }

    /// As `load_snapshot`, with only the buffers and reads of `paths`.
    pub fn load_snapshot_of(
        &self,
        log: LogDetail,
        paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>> {
        self.load_with(log, Some(paths))
    }

    /// The paths of the buffer rows that can hold staged edits, and the
    /// number of all buffer rows.
    pub fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize)> {
        // An edit raises the version above the base version. A commit sets
        // the base version to the version again. Equal versions mean clean.
        // The query reads no text column, so it skips the stored lines.
        let mut stmt = self
            .conn
            .prepare_cached("SELECT rel_path, version > base_version FROM buffers")?;
        let mut rows = stmt.query([])?;
        let mut paths = Vec::new();
        let mut total = 0;
        while let Some(row) = rows.next()? {
            total += 1;
            let rel_path: String = row.get(0)?;
            let edited: bool = row.get(1)?;
            if edited {
                paths.push(PathBuf::from(rel_path));
            }
        }
        Ok((paths, total))
    }

    fn load_with(
        &self,
        log: LogDetail,
        paths: Option<&[PathBuf]>,
    ) -> Result<Option<WorkspaceSnapshot>> {
        // Outside a write transaction, one read transaction keeps the loads consistent.
        let read = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        let meta_next_tx_id = load_meta_u64(&self.conn, "next_tx_id")?;
        let meta_state_seq = load_meta_u64(&self.conn, "state_seq")?;
        let last_focus = load_last_focus(&self.conn)?;
        let recent_conflicts = load_recent_conflicts(&self.conn)?;
        let buffers = load_buffers(&self.conn, paths)?;
        let tx_log = load_tx_log(&self.conn, log)?;
        let reads = load_reads(&self.conn, paths)?;
        drop(read);
        let has_data = meta_next_tx_id.is_some()
            || meta_state_seq.is_some()
            || last_focus.is_some()
            || !recent_conflicts.is_empty()
            || !buffers.is_empty()
            || !tx_log.is_empty()
            || !reads.is_empty();
        if !has_data {
            return Ok(None);
        }
        Ok(Some(WorkspaceSnapshot {
            next_tx_id: meta_next_tx_id.unwrap_or(1),
            state_seq: meta_state_seq.unwrap_or(0),
            buffers,
            tx_log,
            last_focus,
            recent_conflicts,
            reads,
        }))
    }

    /// The newest client sessions, oldest first.
    pub fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>> {
        let limit = i64::try_from(MAX_CLIENT_SESSIONS).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id, state_json
             FROM client_sessions
             ORDER BY updated_seq DESC, session_id DESC
             LIMIT ?1",
        )?;
        let mut rows = stmt.query(params![limit])?;
        let mut sessions = Vec::new();
        while let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let state_json: String = row.get(1)?;
            if let Ok(state) = serde_json::from_str::<serde_json::Value>(&state_json) {
                sessions.push((session_id, state));
            }
        }
        sessions.reverse();
        Ok(sessions)
    }

    #[cfg(test)]
    pub fn save_snapshot(&mut self, snapshot: &WorkspaceSnapshot) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_meta_value(&tx, "next_tx_id", &snapshot.next_tx_id.to_string())?;
        write_meta_value(&tx, "state_seq", &snapshot.state_seq.to_string())?;
        if let Some(focus) = &snapshot.last_focus {
            write_last_focus(&tx, focus)?;
        }
        replace_recent_conflicts(&tx, &snapshot.recent_conflicts)?;
        tx.execute("DELETE FROM buffers", [])?;
        upsert_buffers(&tx, snapshot.buffers.iter())?;
        upsert_tx_log(&tx, snapshot.tx_log.iter())?;
        tx.commit()?;
        Ok(())
    }

    /// Write one delta in its own write transaction.
    pub fn apply_delta(&mut self, delta: &PersistDelta) -> Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_delta(&tx, delta)?;
        tx.commit()?;
        Ok(())
    }

    fn require_write_transaction(&self) -> Result<()> {
        if self.conn.is_autocommit() {
            bail!("no write transaction; call begin first");
        }
        Ok(())
    }

    fn append_events(&mut self, events: &[(u64, Event)]) -> Result<()> {
        self.require_write_transaction()?;
        let at_ms = now_ms();
        let mut insert = self
            .conn
            .prepare_cached("INSERT INTO events (seq, frame_json, at_ms) VALUES (?1, ?2, ?3)")?;
        for (seq, event) in events {
            let seq = i64::try_from(*seq).context("event seq out of range")?;
            insert.execute(params![seq, serde_json::to_string(event)?, at_ms])?;
        }
        let limit = i64::try_from(EVENT_LIMIT).unwrap_or(i64::MAX);
        self.conn.execute(
            "DELETE FROM events WHERE seq <= (SELECT MAX(seq) FROM events) - ?1",
            params![limit],
        )?;
        Ok(())
    }

    fn events_after(&self, seq: u64) -> Result<EventsAfter> {
        Ok(match self.stamped_events_after(seq)? {
            Some(events) => EventsAfter::Events(
                events
                    .into_iter()
                    .map(|stamped| (stamped.seq, stamped.event))
                    .collect(),
            ),
            None => EventsAfter::Gap,
        })
    }

    /// The events after `seq` with the time each was saved, oldest first.
    /// `None` means that the cap dropped events the reader has not seen.
    pub fn stamped_events_after(&self, seq: u64) -> Result<Option<Vec<StampedEvent>>> {
        let after = i64::try_from(seq).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare_cached(
            "SELECT seq, frame_json, at_ms FROM events WHERE seq > ?1 ORDER BY seq",
        )?;
        let mut rows = stmt.query(params![after])?;
        let mut events = Vec::new();
        let mut expected = seq;
        while let Some(row) = rows.next()? {
            let found: i64 = row.get(0)?;
            expected = expected.saturating_add(1);
            // A missing number means the cap dropped events the reader has not seen.
            if u64::try_from(found).ok() != Some(expected) {
                return Ok(None);
            }
            events.push(stamped_event(expected, row)?);
        }
        Ok(Some(events))
    }

    /// Up to `limit` of the newest events numbered `upto` or lower,
    /// oldest first, for a reader that starts from a snapshot at `upto`.
    pub fn recent_stamped_events(&self, upto: u64, limit: usize) -> Result<Vec<StampedEvent>> {
        let upto = i64::try_from(upto).unwrap_or(i64::MAX);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare_cached(
            "SELECT seq, frame_json, at_ms FROM events WHERE seq <= ?1 ORDER BY seq DESC LIMIT ?2",
        )?;
        let mut rows = stmt.query(params![upto, limit])?;
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            events.push(stamped_event(u64::try_from(seq).unwrap_or(0), row)?);
        }
        events.reverse();
        Ok(events)
    }
}

impl Store for SqliteStore {
    fn begin(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE;")
            .map_err(|err| format!("failed to begin a write transaction: {err}"))
    }

    fn begin_read(&mut self) -> Result<(), String> {
        // A deferred BEGIN takes no lock until the first read.
        self.conn
            .execute_batch("BEGIN;")
            .map_err(|err| format!("failed to begin a read transaction: {err}"))
    }

    fn commit(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch("COMMIT;")
            .map_err(|err| format!("failed to commit: {err}"))
    }

    fn rollback(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch("ROLLBACK;")
            .map_err(|err| format!("failed to roll back: {err}"))
    }

    fn load_snapshot(&self, log: LogDetail) -> Result<Option<WorkspaceSnapshot>, String> {
        SqliteStore::load_snapshot(self, log).map_err(|err| format!("{err:#}"))
    }

    fn load_snapshot_of(
        &self,
        log: LogDetail,
        paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>, String> {
        SqliteStore::load_snapshot_of(self, log, paths).map_err(|err| format!("{err:#}"))
    }

    fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize), String> {
        SqliteStore::dirty_candidates(self).map_err(|err| format!("{err:#}"))
    }
    fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>, String> {
        SqliteStore::load_client_sessions(self).map_err(|err| format!("{err:#}"))
    }

    fn apply(&mut self, delta: &PersistDelta) -> Result<(), String> {
        self.require_write_transaction()
            .and_then(|()| write_delta(&self.conn, delta))
            .map_err(|err| format!("{err:#}"))
    }

    fn append_events(&mut self, events: &[(u64, Event)]) -> Result<(), String> {
        SqliteStore::append_events(self, events).map_err(|err| format!("{err:#}"))
    }

    fn events_after(&self, seq: u64) -> Result<EventsAfter, String> {
        SqliteStore::events_after(self, seq).map_err(|err| format!("{err:#}"))
    }
}

/// One row of `SELECT seq, frame_json, at_ms FROM events`.
fn stamped_event(seq: u64, row: &rusqlite::Row<'_>) -> Result<StampedEvent> {
    let frame_json: String = row.get(1)?;
    let at_ms: i64 = row.get(2)?;
    Ok(StampedEvent {
        seq,
        at_ms: u64::try_from(at_ms).unwrap_or(0),
        event: serde_json::from_str(&frame_json)?,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

fn write_delta(conn: &Connection, delta: &PersistDelta) -> Result<()> {
    if let Some(next_tx_id) = delta.next_tx_id {
        write_meta_value(conn, "next_tx_id", &next_tx_id.to_string())?;
    }
    if let Some(state_seq) = delta.state_seq {
        write_meta_value(conn, "state_seq", &state_seq.to_string())?;
    }
    if let Some(focus) = &delta.last_focus {
        write_last_focus(conn, focus)?;
    }
    if let Some(conflicts) = &delta.replace_conflicts {
        replace_recent_conflicts(conn, conflicts)?;
    }
    if !delta.delete_buffers.is_empty() {
        delete_buffers(conn, &delta.delete_buffers)?;
    }
    if !delta.upsert_buffers.is_empty() {
        upsert_buffers(conn, delta.upsert_buffers.values())?;
    }
    if !delta.upsert_tx_log.is_empty() {
        upsert_tx_log(conn, delta.upsert_tx_log.values())?;
    }
    for &tx_id in &delta.delete_tx_ids {
        let tx_id = i64::try_from(tx_id).unwrap_or(i64::MAX);
        conn.execute("DELETE FROM tx_log WHERE id = ?1", params![tx_id])?;
    }
    if let Some(before) = delta.delete_finished_tx_before {
        let before = i64::try_from(before).unwrap_or(i64::MAX);
        conn.execute(
            "DELETE FROM tx_log WHERE status != 'staged' AND id < ?1",
            params![before],
        )?;
    }
    if !delta.delete_client_sessions.is_empty() {
        delete_client_sessions(conn, &delta.delete_client_sessions)?;
    }
    if !delta.upsert_client_sessions.is_empty() {
        upsert_client_sessions(conn, &delta.upsert_client_sessions)?;
    }
    if !delta.upsert_reads.is_empty() {
        upsert_reads(conn, &delta.upsert_reads)?;
    }
    if !delta.upsert_buffers.is_empty() || !delta.upsert_reads.is_empty() {
        drop_idle_rows(conn, now_ms().saturating_sub(IDLE_ROW_TTL_MS))?;
    }
    Ok(())
}

fn configure_connection(conn: &Connection) -> Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)
        .context("failed to set sqlite busy_timeout")?;
    enable_wal_mode(conn)?;
    conn.execute_batch(
        "PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA mmap_size = 268435456;",
    )
    .context("failed to configure sqlite pragmas")
}

fn enable_wal_mode(conn: &Connection) -> Result<()> {
    // WAL mode persists in the file. Reading the mode takes no lock, but
    // setting it can wait for one.
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .context("failed to read sqlite journal mode")?;
    if mode.eq_ignore_ascii_case("wal") {
        return Ok(());
    }
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.execute_batch("PRAGMA journal_mode = WAL;") {
            Ok(()) => return Ok(()),
            Err(rusqlite::Error::SqliteFailure(err, _))
                if err.code == rusqlite::ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                return Err(err).context("failed to enable sqlite WAL journal mode");
            }
        }
    }
}

fn run_migrations(conn: &Connection) -> Result<()> {
    let newest = MIGRATIONS.last().map_or(0, |&(version, _)| version);
    // Nearly every open finds the schema current. Checking it first keeps
    // those opens off the write lock.
    if schema_version(conn)? == newest {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let apply_result = (|| -> Result<()> {
        let current_version = schema_version(conn)?;
        if current_version > newest {
            anyhow::bail!(
                "sqlite state has schema version {current_version}, but this tx knows version {newest}; upgrade tx"
            );
        }
        for &(version, sql) in MIGRATIONS {
            if current_version >= version {
                continue;
            }
            conn.execute_batch(sql)
                .with_context(|| format!("migration {version} failed"))?;
            conn.execute_batch(&format!("PRAGMA user_version = {version};"))?;
        }
        conn.execute_batch("COMMIT;")?;
        Ok(())
    })();
    if let Err(err) = apply_result {
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(err);
    }
    Ok(())
}

fn schema_version(conn: &Connection) -> Result<u32> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn load_meta_u64(conn: &Connection, key: &str) -> Result<Option<u64>> {
    let mut stmt = conn.prepare_cached("SELECT value FROM meta WHERE key = ?1")?;
    let mut rows = stmt.query(params![key])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let raw: String = row.get(0)?;
    let parsed: u64 = raw
        .parse()
        .with_context(|| format!("invalid {key} in sqlite meta"))?;
    Ok(Some(parsed))
}

fn load_last_focus(conn: &Connection) -> Result<Option<FocusInfo>> {
    let mut stmt = conn.prepare_cached("SELECT value FROM meta WHERE key = 'last_focus_json'")?;
    let mut rows = stmt.query([])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let raw: String = row.get(0)?;
    let parsed: FocusInfo = serde_json::from_str(&raw)?;
    Ok(Some(parsed))
}

fn load_recent_conflicts(conn: &Connection) -> Result<Vec<ConflictInfo>> {
    let mut stmt =
        conn.prepare_cached("SELECT actor, path, reason FROM recent_conflicts ORDER BY seq ASC")?;
    let mut rows = stmt.query([])?;
    let mut conflicts = Vec::new();
    while let Some(row) = rows.next()? {
        conflicts.push(ConflictInfo {
            actor: row.get(0)?,
            path: row.get(1)?,
            reason: row.get(2)?,
        });
    }
    Ok(conflicts)
}

/// Every buffer, or only the buffers of `paths`.
fn load_buffers(conn: &Connection, paths: Option<&[PathBuf]>) -> Result<Vec<Buffer>> {
    const COLUMNS: &str = "SELECT rel_path, disk_hash, base_version, version, trailing_newline,
                crlf, base_lines_json, lines_json, history_json, bom
         FROM buffers";
    let mut buffers = Vec::new();
    let Some(paths) = paths else {
        let mut stmt = conn.prepare_cached(COLUMNS)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            buffers.push(buffer_from_row(row)?);
        }
        return Ok(buffers);
    };
    let mut stmt = conn.prepare_cached(&format!("{COLUMNS} WHERE rel_path = ?1"))?;
    for path in paths {
        let mut rows = stmt.query(params![path.to_string_lossy()])?;
        while let Some(row) = rows.next()? {
            buffers.push(buffer_from_row(row)?);
        }
    }
    Ok(buffers)
}

fn buffer_from_row(row: &rusqlite::Row<'_>) -> Result<Buffer> {
    let rel_path: String = row.get(0)?;
    let disk_hash: String = row.get(1)?;
    let base_version_raw: i64 = row.get(2)?;
    let version_raw: i64 = row.get(3)?;
    let trailing_newline: i64 = row.get(4)?;
    let crlf: i64 = row.get(5)?;
    let base_lines_json: String = row.get(6)?;
    let lines_json: String = row.get(7)?;
    let history_json: String = row.get(8)?;
    let bom: i64 = row.get(9)?;
    let base_lines: Vec<String> = serde_json::from_str(&base_lines_json)?;
    let lines: Vec<String> = serde_json::from_str(&lines_json)?;
    let history: Vec<LineDelta> = serde_json::from_str(&history_json)?;
    Ok(Buffer {
        rel_path: PathBuf::from(rel_path),
        base_lines: Arc::new(base_lines),
        lines,
        trailing_newline: trailing_newline != 0,
        crlf: crlf != 0,
        bom: bom != 0,
        disk_hash,
        base_version: u64::try_from(base_version_raw).unwrap_or(1),
        version: u64::try_from(version_raw).unwrap_or(1),
        history,
    })
}

fn load_tx_log(conn: &Connection, log: LogDetail) -> Result<Vec<TxRecord>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, actor, intent, status, files_json, added, removed,
                CASE WHEN ?1 THEN diff ELSE '' END,
                CASE WHEN ?1 THEN inverse_ops_json ELSE '[]' END,
                script, staged_at_ms, done_at_ms
         FROM tx_log
         ORDER BY id ASC",
    )?;
    let mut rows = stmt.query(params![log == LogDetail::Full])?;
    let mut records = Vec::new();
    while let Some(row) = rows.next()? {
        let id_raw: i64 = row.get(0)?;
        let actor: String = row.get(1)?;
        let intent: String = row.get(2)?;
        let status_raw: String = row.get(3)?;
        let files_json: String = row.get(4)?;
        let added_raw: i64 = row.get(5)?;
        let removed_raw: i64 = row.get(6)?;
        let diff: String = row.get(7)?;
        let inverse_ops_json: String = row.get(8)?;
        let script: String = row.get(9)?;
        let staged_at_ms: i64 = row.get(10)?;
        let done_at_ms: i64 = row.get(11)?;
        let status = match status_raw.as_str() {
            "committed" => TxStatus::Committed,
            "reverted" => TxStatus::Reverted,
            _ => TxStatus::Staged,
        };
        let files: Vec<PathBuf> = serde_json::from_str(&files_json)?;
        let inverse_ops: Vec<InverseSplice> = serde_json::from_str(&inverse_ops_json)?;
        records.push(TxRecord {
            id: u64::try_from(id_raw).unwrap_or(0),
            actor,
            intent,
            script,
            status,
            files,
            added: usize::try_from(added_raw).unwrap_or(0),
            removed: usize::try_from(removed_raw).unwrap_or(0),
            staged_at_ms: u64::try_from(staged_at_ms).unwrap_or(0),
            done_at_ms: u64::try_from(done_at_ms).unwrap_or(0),
            diff,
            inverse_ops,
        });
    }
    Ok(records)
}

fn write_meta_value(conn: &Connection, key: &str, value: &str) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )?;
    stmt.execute(params![key, value])?;
    Ok(())
}

fn write_last_focus(conn: &Connection, focus: &FocusInfo) -> Result<()> {
    let raw = serde_json::to_string(focus)?;
    write_meta_value(conn, "last_focus_json", &raw)
}

fn replace_recent_conflicts(conn: &Connection, conflicts: &[ConflictInfo]) -> Result<()> {
    conn.execute("DELETE FROM recent_conflicts", [])?;
    let mut stmt = conn
        .prepare_cached("INSERT INTO recent_conflicts (actor, path, reason) VALUES (?1, ?2, ?3)")?;
    for conflict in conflicts {
        stmt.execute(params![conflict.actor, conflict.path, conflict.reason])?;
    }
    Ok(())
}

fn delete_client_sessions(conn: &Connection, session_ids: &BTreeSet<String>) -> Result<()> {
    let mut stmt = conn.prepare_cached("DELETE FROM client_sessions WHERE session_id = ?1")?;
    for session_id in session_ids {
        stmt.execute(params![session_id])?;
    }
    Ok(())
}

fn upsert_client_sessions(conn: &Connection, sessions: &OrderedSessions) -> Result<()> {
    let mut next_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(updated_seq), 0) FROM client_sessions",
        [],
        |row| row.get(0),
    )?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO client_sessions (session_id, state_json, updated_seq)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(session_id) DO UPDATE SET
            state_json = excluded.state_json,
            updated_seq = excluded.updated_seq",
    )?;
    for (session_id, state) in sessions {
        next_seq = next_seq.saturating_add(1);
        let state_json = serde_json::to_string(state)?;
        stmt.execute(params![session_id, state_json, next_seq])?;
    }
    Ok(())
}

// The read versions name the history of one buffer row. A new row for the
// path starts again at v1, so the reads of the old row must go with it.
fn delete_buffers(conn: &Connection, paths: &BTreeSet<PathBuf>) -> Result<()> {
    let mut stmt = conn.prepare_cached("DELETE FROM buffers WHERE rel_path = ?1")?;
    let mut reads = conn.prepare_cached("DELETE FROM reads WHERE rel_path = ?1")?;
    for path in paths {
        let rel_path = path.to_string_lossy();
        stmt.execute(params![rel_path])?;
        reads.execute(params![rel_path])?;
    }
    Ok(())
}

/// Every read, or only the reads of `paths`.
fn load_reads(conn: &Connection, paths: Option<&[PathBuf]>) -> Result<Vec<(String, PathBuf, u64)>> {
    let mut reads = Vec::new();
    let Some(paths) = paths else {
        let mut stmt = conn.prepare_cached(
            "SELECT actor, rel_path, version FROM reads ORDER BY actor, rel_path",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            reads.push(read_from_row(row)?);
        }
        return Ok(reads);
    };
    let mut stmt =
        conn.prepare_cached("SELECT actor, rel_path, version FROM reads WHERE rel_path = ?1")?;
    for path in paths {
        let mut rows = stmt.query(params![path.to_string_lossy()])?;
        while let Some(row) = rows.next()? {
            reads.push(read_from_row(row)?);
        }
    }
    reads.sort();
    Ok(reads)
}

fn read_from_row(row: &rusqlite::Row<'_>) -> Result<(String, PathBuf, u64)> {
    let actor: String = row.get(0)?;
    let rel_path: String = row.get(1)?;
    let version: i64 = row.get(2)?;
    Ok((
        actor,
        PathBuf::from(rel_path),
        u64::try_from(version).unwrap_or(0),
    ))
}

/// Drop what no request saved since `cutoff_ms`: each old read, and each
/// clean buffer with the reads of its file, as those versions name its
/// history. A buffer with staged edits stays.
fn drop_idle_rows(conn: &Connection, cutoff_ms: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM reads WHERE at_ms < ?1 OR rel_path IN (
            SELECT rel_path FROM buffers WHERE at_ms < ?1 AND version <= base_version)",
        params![cutoff_ms],
    )?;
    conn.execute(
        "DELETE FROM buffers WHERE at_ms < ?1 AND version <= base_version",
        params![cutoff_ms],
    )?;
    Ok(())
}

fn upsert_reads(conn: &Connection, reads: &BTreeMap<(String, PathBuf), u64>) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO reads (actor, rel_path, version, at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(actor, rel_path) DO UPDATE SET
            version = excluded.version, at_ms = excluded.at_ms",
    )?;
    let at_ms = now_ms();
    for ((actor, rel), version) in reads {
        let version = i64::try_from(*version).unwrap_or(i64::MAX);
        stmt.execute(params![actor, rel.to_string_lossy(), version, at_ms])?;
    }
    Ok(())
}

fn upsert_buffers<'a, Iter>(conn: &Connection, buffers: Iter) -> Result<()>
where
    Iter: IntoIterator<Item = &'a Buffer>,
{
    let mut stmt = conn.prepare_cached(
        "INSERT INTO buffers (
            rel_path, disk_hash, base_version, version, trailing_newline, crlf,
            base_lines_json, lines_json, history_json, bom, at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(rel_path) DO UPDATE SET
            disk_hash = excluded.disk_hash,
            base_version = excluded.base_version,
            version = excluded.version,
            trailing_newline = excluded.trailing_newline,
            crlf = excluded.crlf,
            base_lines_json = excluded.base_lines_json,
            lines_json = excluded.lines_json,
            history_json = excluded.history_json,
            bom = excluded.bom,
            at_ms = excluded.at_ms",
    )?;
    // The disk hash and the base version fix the base lines. A row with
    // both unchanged keeps its stored base lines, so an edit skips that write.
    let mut keep_base = conn.prepare_cached(
        "UPDATE buffers SET
            version = ?4, trailing_newline = ?5, crlf = ?6, lines_json = ?7, history_json = ?8, at_ms = ?9
         WHERE rel_path = ?1 AND disk_hash = ?2 AND base_version = ?3",
    )?;
    let at_ms = now_ms();
    for buf in buffers {
        debug_assert!(
            buf.version > buf.base_version || !buf.is_dirty(),
            "a dirty buffer must have a version above its base version"
        );
        let rel_path = buf.rel_path.to_string_lossy();
        let base_version = i64::try_from(buf.base_version).unwrap_or(i64::MAX);
        let version = i64::try_from(buf.version).unwrap_or(i64::MAX);
        let trailing_newline = i64::from(buf.trailing_newline);
        let crlf = i64::from(buf.crlf);
        let bom = i64::from(buf.bom);
        let lines_json = serde_json::to_string(&buf.lines)?;
        let history_json = serde_json::to_string(&buf.history)?;
        let updated = keep_base.execute(params![
            rel_path,
            buf.disk_hash,
            base_version,
            version,
            trailing_newline,
            crlf,
            lines_json,
            history_json,
            at_ms,
        ])?;
        if updated == 1 {
            continue;
        }
        let base_lines_json = serde_json::to_string(&buf.base_lines)?;
        stmt.execute(params![
            rel_path,
            buf.disk_hash,
            base_version,
            version,
            trailing_newline,
            crlf,
            base_lines_json,
            lines_json,
            history_json,
            bom,
            at_ms,
        ])?;
    }
    Ok(())
}

fn upsert_tx_log<'a, Iter>(conn: &Connection, records: Iter) -> Result<()>
where
    Iter: IntoIterator<Item = &'a TxRecord>,
{
    let mut stmt = conn.prepare_cached(
        "INSERT INTO tx_log (
            id, actor, intent, status, files_json, added, removed, diff, inverse_ops_json, script,
            staged_at_ms, done_at_ms
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
            CASE WHEN ?11 > 0 THEN ?11 ELSE ?13 END,
            CASE WHEN ?4 = 'staged' THEN 0 WHEN ?12 > 0 THEN ?12 ELSE ?13 END
         )
         ON CONFLICT(id) DO UPDATE SET
            status = excluded.status,
            done_at_ms = CASE WHEN tx_log.status = 'staged' AND excluded.status != 'staged'
                THEN ?13 ELSE tx_log.done_at_ms END",
    )?;
    // Only the status of a tx changes after it is staged, and the store stamps
    // its times: a new row gets ?13, now, unless the record has a time. A row
    // keeps its diff and inverse ops, so a record loaded with
    // `LogDetail::Summary` can be saved.
    let now = now_ms();
    for record in records {
        let id = i64::try_from(record.id).unwrap_or(i64::MAX);
        let status = match record.status {
            TxStatus::Staged => "staged",
            TxStatus::Committed => "committed",
            TxStatus::Reverted => "reverted",
        };
        let files_json = serde_json::to_string(&record.files)?;
        let added = i64::try_from(record.added).unwrap_or(i64::MAX);
        let removed = i64::try_from(record.removed).unwrap_or(i64::MAX);
        let inverse_ops_json = serde_json::to_string(&record.inverse_ops)?;
        let staged_at_ms = i64::try_from(record.staged_at_ms).unwrap_or(0);
        let done_at_ms = i64::try_from(record.done_at_ms).unwrap_or(0);
        stmt.execute(params![
            id,
            record.actor,
            record.intent,
            status,
            files_json,
            added,
            removed,
            record.diff,
            inverse_ops_json,
            record.script,
            staged_at_ms,
            done_at_ms,
            now,
        ])?;
    }
    Ok(())
}
#[cfg(test)]
mod tests;
