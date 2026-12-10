use anyhow::{Context, Result};
use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tx_app::{InverseSplice, TxRecord, TxStatus, WorkspaceSnapshot};
use tx_domain::buffer::{Buffer, LineDelta};
use tx_domain::metrics::{MetricsTotals, MetricsTracker};
use tx_domain::protocol::{ConflictInfo, FocusInfo};

pub(crate) const MAX_CLIENT_SESSIONS: usize = 64;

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
];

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

    pub fn len(&self) -> usize {
        self.0.len()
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
    pub reset_metrics: bool,
    pub upsert_metrics: BTreeMap<String, (MetricsTotals, BTreeSet<String>)>,
    pub upsert_client_sessions: OrderedSessions,
    pub delete_client_sessions: BTreeSet<String>,
}

impl PersistDelta {
    pub fn is_empty(&self) -> bool {
        self.next_tx_id.is_none()
            && self.state_seq.is_none()
            && self.last_focus.is_none()
            && self.replace_conflicts.is_none()
            && self.upsert_buffers.is_empty()
            && self.delete_buffers.is_empty()
            && self.upsert_tx_log.is_empty()
            && self.delete_finished_tx_before.is_none()
            && self.delete_tx_ids.is_empty()
            && !self.reset_metrics
            && self.upsert_metrics.is_empty()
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
        if other.reset_metrics {
            self.upsert_metrics.clear();
            self.reset_metrics = true;
        }
        for (actor, entry) in other.upsert_metrics {
            self.upsert_metrics.insert(actor, entry);
        }
        for (session_id, state) in other.upsert_client_sessions {
            self.delete_client_sessions.remove(&session_id);
            self.upsert_client_sessions.insert(session_id, state);
        }
        for session_id in other.delete_client_sessions {
            self.upsert_client_sessions.remove(&session_id);
            self.delete_client_sessions.insert(session_id);
        }
    }
}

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

    pub fn load_snapshot(&self) -> Result<Option<WorkspaceSnapshot>> {
        let meta_next_tx_id = load_meta_u64(&self.conn, "next_tx_id")?;
        let meta_state_seq = load_meta_u64(&self.conn, "state_seq")?;
        let last_focus = load_last_focus(&self.conn)?;
        let recent_conflicts = load_recent_conflicts(&self.conn)?;
        let buffers = load_buffers(&self.conn)?;
        let tx_log = load_tx_log(&self.conn)?;
        let metrics = load_metrics(&self.conn)?;
        let has_data = meta_next_tx_id.is_some()
            || meta_state_seq.is_some()
            || last_focus.is_some()
            || !recent_conflicts.is_empty()
            || !buffers.is_empty()
            || !tx_log.is_empty()
            || !metrics.by_actor().is_empty();
        if !has_data {
            return Ok(None);
        }
        Ok(Some(WorkspaceSnapshot {
            next_tx_id: meta_next_tx_id.unwrap_or(1),
            state_seq: meta_state_seq.unwrap_or(0),
            buffers,
            tx_log,
            metrics,
            last_focus,
            recent_conflicts,
        }))
    }

    #[cfg(test)]
    pub fn load_client_sessions(&self) -> Result<BTreeMap<String, serde_json::Value>> {
        let ordered = self.load_client_sessions_ordered()?;
        let mut sessions = BTreeMap::new();
        for (session_id, state) in ordered {
            sessions.insert(session_id, state);
        }
        Ok(sessions)
    }

    pub fn load_client_sessions_ordered(&self) -> Result<Vec<(String, serde_json::Value)>> {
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
        tx.execute("DELETE FROM metrics", [])?;
        let mut metrics_entries = BTreeMap::new();
        let empty_paths: BTreeSet<String> = BTreeSet::new();
        for (actor, totals) in snapshot.metrics.by_actor() {
            let paths = snapshot
                .metrics
                .peeked_paths()
                .get(actor)
                .unwrap_or(&empty_paths);
            metrics_entries.insert(actor.clone(), (totals.clone(), paths.clone()));
        }
        upsert_metrics(&tx, &metrics_entries)?;
        tx.commit()?;
        Ok(())
    }

    pub fn apply_delta(&mut self, delta: &PersistDelta) -> Result<()> {
        if delta.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(next_tx_id) = delta.next_tx_id {
            write_meta_value(&tx, "next_tx_id", &next_tx_id.to_string())?;
        }
        if let Some(state_seq) = delta.state_seq {
            write_meta_value(&tx, "state_seq", &state_seq.to_string())?;
        }
        if let Some(focus) = &delta.last_focus {
            write_last_focus(&tx, focus)?;
        }
        if let Some(conflicts) = &delta.replace_conflicts {
            replace_recent_conflicts(&tx, conflicts)?;
        }
        if !delta.delete_buffers.is_empty() {
            delete_buffers(&tx, &delta.delete_buffers)?;
        }
        if !delta.upsert_buffers.is_empty() {
            upsert_buffers(&tx, delta.upsert_buffers.values())?;
        }
        if !delta.upsert_tx_log.is_empty() {
            upsert_tx_log(&tx, delta.upsert_tx_log.values())?;
        }
        for &tx_id in &delta.delete_tx_ids {
            let tx_id = i64::try_from(tx_id).unwrap_or(i64::MAX);
            tx.execute("DELETE FROM tx_log WHERE id = ?1", params![tx_id])?;
        }
        if let Some(before) = delta.delete_finished_tx_before {
            let before = i64::try_from(before).unwrap_or(i64::MAX);
            tx.execute(
                "DELETE FROM tx_log WHERE status != 'staged' AND id < ?1",
                params![before],
            )?;
        }
        if delta.reset_metrics {
            tx.execute("DELETE FROM metrics", [])?;
        }
        if !delta.upsert_metrics.is_empty() {
            upsert_metrics(&tx, &delta.upsert_metrics)?;
        }
        if !delta.delete_client_sessions.is_empty() {
            delete_client_sessions(&tx, &delta.delete_client_sessions)?;
        }
        if !delta.upsert_client_sessions.is_empty() {
            upsert_client_sessions(&tx, &delta.upsert_client_sessions)?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn configure_connection(conn: &Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_millis(5000))
        .context("failed to set sqlite busy_timeout")?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")
        .context("failed to configure sqlite busy_timeout pragma")?;
    enable_wal_mode(conn)?;
    conn.execute_batch(
        "PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA mmap_size = 268435456;",
    )
    .context("failed to configure sqlite pragmas")
}

fn enable_wal_mode(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(5000);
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
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let apply_result = (|| -> Result<()> {
        let current_version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let newest = MIGRATIONS.last().map_or(0, |&(version, _)| version);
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

fn load_buffers(conn: &Connection) -> Result<Vec<Buffer>> {
    let mut stmt = conn.prepare_cached(
        "SELECT rel_path, disk_hash, base_version, version, trailing_newline, crlf,
                base_lines_json, lines_json, history_json, bom
         FROM buffers",
    )?;
    let mut rows = stmt.query([])?;
    let mut buffers = Vec::new();
    while let Some(row) = rows.next()? {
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
        buffers.push(Buffer {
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
            disk_fingerprint: None,
        });
    }
    Ok(buffers)
}

fn load_tx_log(conn: &Connection) -> Result<Vec<TxRecord>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, actor, intent, status, files_json, added, removed, diff, inverse_ops_json, script
         FROM tx_log
         ORDER BY id ASC",
    )?;
    let mut rows = stmt.query([])?;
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
            diff,
            inverse_ops,
        });
    }
    Ok(records)
}

fn load_metrics(conn: &Connection) -> Result<MetricsTracker> {
    let mut stmt =
        conn.prepare_cached("SELECT actor, totals_json, peeked_paths_json FROM metrics")?;
    let mut rows = stmt.query([])?;
    let mut by_actor: BTreeMap<String, MetricsTotals> = BTreeMap::new();
    let mut peeked_paths: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let actor: String = row.get(0)?;
        let totals_json: String = row.get(1)?;
        let peeked_json: String = row.get(2)?;
        let totals: MetricsTotals = serde_json::from_str(&totals_json)?;
        let paths: BTreeSet<String> = serde_json::from_str(&peeked_json)?;
        by_actor.insert(actor.clone(), totals);
        if !paths.is_empty() {
            peeked_paths.insert(actor, paths);
        }
    }
    Ok(MetricsTracker::from_parts(by_actor, peeked_paths))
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

fn delete_buffers(conn: &Connection, paths: &BTreeSet<PathBuf>) -> Result<()> {
    let mut stmt = conn.prepare_cached("DELETE FROM buffers WHERE rel_path = ?1")?;
    for path in paths {
        let rel_path = path.to_string_lossy();
        stmt.execute(params![rel_path])?;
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
            base_lines_json, lines_json, history_json, bom
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(rel_path) DO UPDATE SET
            disk_hash = excluded.disk_hash,
            base_version = excluded.base_version,
            version = excluded.version,
            trailing_newline = excluded.trailing_newline,
            crlf = excluded.crlf,
            base_lines_json = excluded.base_lines_json,
            lines_json = excluded.lines_json,
            history_json = excluded.history_json,
            bom = excluded.bom",
    )?;
    // The disk hash and the base version fix the base lines. A row with
    // both unchanged keeps its stored base lines, so an edit skips that write.
    let mut keep_base = conn.prepare_cached(
        "UPDATE buffers SET
            version = ?4, trailing_newline = ?5, crlf = ?6, lines_json = ?7, history_json = ?8
         WHERE rel_path = ?1 AND disk_hash = ?2 AND base_version = ?3",
    )?;
    for buf in buffers {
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
            id, actor, intent, status, files_json, added, removed, diff, inverse_ops_json, script
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
            status = excluded.status,
            diff = excluded.diff,
            inverse_ops_json = excluded.inverse_ops_json",
    )?;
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
        ])?;
    }
    Ok(())
}

fn upsert_metrics(
    conn: &Connection,
    entries: &BTreeMap<String, (MetricsTotals, BTreeSet<String>)>,
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO metrics (actor, totals_json, peeked_paths_json)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(actor) DO UPDATE SET
            totals_json = excluded.totals_json,
            peeked_paths_json = excluded.peeked_paths_json",
    )?;
    for (actor, (totals, paths)) in entries {
        let totals_json = serde_json::to_string(totals)?;
        let peeked_json = serde_json::to_string(paths)?;
        stmt.execute(params![actor, totals_json, peeked_json])?;
    }
    Ok(())
}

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
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_db_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        std::env::temp_dir().join(format!("tx_storage_{label}_{nanos}.db"))
    }

    fn seeded_snapshot(count: u64) -> WorkspaceSnapshot {
        let mut buffers = Vec::new();
        let mut tx_log = Vec::new();
        for index in 1..=count {
            let rel_path = PathBuf::from(format!("src/file_{index}.rs"));
            let mut buf = Buffer::from_bytes(rel_path.clone(), b"alpha\nbeta\n").expect("buf");
            buf.lines[0] = format!("ALPHA_{index}");
            buf.version = 2;
            buffers.push(buf);
            tx_log.push(TxRecord {
                id: index,
                actor: "agent-1".into(),
                intent: format!("edit {index}"),
                script: String::new(),
                status: TxStatus::Staged,
                files: vec![rel_path],
                added: 1,
                removed: 1,
                diff: String::new(),
                inverse_ops: Vec::new(),
            });
        }
        let mut metrics = MetricsTracker::default();
        metrics.record_peek("agent-1", "src/file_1.rs", 100, 20);
        WorkspaceSnapshot {
            next_tx_id: count + 1,
            state_seq: count * 2,
            buffers,
            tx_log,
            metrics,
            last_focus: None,
            recent_conflicts: Vec::new(),
        }
    }

    #[test]
    fn migrations_are_idempotent_and_set_user_version() {
        let path = temp_db_path("migrate");
        let store = SqliteStore::open(&path).expect("open first");
        let version: u32 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("query version");
        assert_eq!(version, 6);
        drop(store);

        let reopened = SqliteStore::open(&path).expect("open second");
        let version_after: u32 = reopened
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("query version");
        assert_eq!(version_after, 6);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn open_rejects_a_database_from_a_newer_version() {
        let path = temp_db_path("newer-db");
        drop(SqliteStore::open(&path).expect("open first"));
        rusqlite::Connection::open(&path)
            .expect("open sabotage conn")
            .execute_batch("PRAGMA user_version = 99;")
            .expect("set newer version");

        let err = SqliteStore::open(&path).err().expect("newer db must fail");
        let text = format!("{err:#}");
        assert!(text.contains("99") && text.contains('6'), "got: {text}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn snapshot_roundtrip_preserves_buffers_log_and_metrics() {
        let path = temp_db_path("roundtrip");
        let mut store = SqliteStore::open(&path).expect("open");
        assert!(store.load_snapshot().expect("empty load").is_none());

        let mut buf =
            Buffer::from_bytes(PathBuf::from("src/lib.rs"), b"alpha\nbeta\n").expect("buf");
        buf.lines[0] = "ALPHA".into();
        buf.version = 2;

        let mut metrics = MetricsTracker::default();
        metrics.record_peek("agent-1", "src/lib.rs", 200, 40);
        metrics.record_edit("agent-1", 10, 20);

        let snapshot = WorkspaceSnapshot {
            next_tx_id: 2,
            state_seq: 5,
            buffers: vec![buf],
            tx_log: vec![TxRecord {
                id: 1,
                actor: "agent-1".into(),
                intent: "uppercase alpha".into(),
                script: "sub {\n  file { a.rs }\n}".into(),
                status: TxStatus::Staged,
                files: vec![PathBuf::from("src/lib.rs")],
                added: 1,
                removed: 1,
                diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n".into(),
                inverse_ops: vec![InverseSplice {
                    path: PathBuf::from("src/lib.rs"),
                    start: 1,
                    inserted_len: 1,
                    removed_lines: vec!["alpha".into()],
                }],
            }],
            metrics,
            last_focus: Some(FocusInfo {
                actor: "agent-1".into(),
                path: "src/lib.rs".into(),
                start: 1,
                end: 2,
                action: "peek".into(),
            }),
            recent_conflicts: vec![ConflictInfo {
                actor: "bot-b".into(),
                path: "src/lib.rs".into(),
                reason: "CONFLICT".into(),
            }],
        };

        store.save_snapshot(&snapshot).expect("save");
        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");

        assert_eq!(loaded.next_tx_id, 2);
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].lines, vec!["ALPHA", "beta"]);
        assert_eq!(loaded.buffers[0].base_version, 1);
        assert_eq!(loaded.buffers[0].version, 2);
        assert_eq!(loaded.tx_log.len(), 1);
        assert_eq!(loaded.tx_log[0].actor, "agent-1");
        assert_eq!(loaded.tx_log[0].script, "sub {\n  file { a.rs }\n}");
        assert_eq!(loaded.metrics.summary(None).totals.peeks, 1);
        assert_eq!(loaded.metrics.summary(None).totals.edits, 1);

        let _ = std::fs::remove_file(&path);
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
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 20);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn metrics_only_save_does_not_rewrite_buffers_or_tx_log() {
        let path = temp_db_path("metrics_only_proof");
        let mut store = SqliteStore::open(&path).expect("open");

        let mut snapshot = seeded_snapshot(20);
        store.save_snapshot(&snapshot).expect("initial save");

        snapshot
            .metrics
            .record_peek("agent-1", "src/file_2.rs", 100, 20);
        let totals = snapshot
            .metrics
            .by_actor()
            .get("agent-1")
            .expect("actor totals")
            .clone();
        let peeked = snapshot
            .metrics
            .peeked_paths()
            .get("agent-1")
            .cloned()
            .unwrap_or_default();
        let mut delta = PersistDelta::default();
        delta
            .upsert_metrics
            .insert("agent-1".into(), (totals, peeked));

        let before = store.conn.total_changes();
        store.apply_delta(&delta).expect("metrics-only delta");
        let after = store.conn.total_changes();
        let row_changes = after - before;

        assert!(
            row_changes <= 2,
            "metrics-only save caused {row_changes} SQLite row changes (expected <= 2)"
        );

        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.buffers.len(), 20);
        assert_eq!(loaded.tx_log.len(), 20);
        assert_eq!(loaded.metrics.summary(None).totals.peeks, 2);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn incremental_buffer_and_tx_log_delta_only_touches_changed_rows() {
        let path = temp_db_path("incremental_delta");
        let mut store = SqliteStore::open(&path).expect("open");

        let snapshot = seeded_snapshot(20);
        store.save_snapshot(&snapshot).expect("initial save");

        let changed_path = PathBuf::from("src/file_5.rs");
        let mut updated_buf =
            Buffer::from_bytes(changed_path.clone(), b"alpha\nbeta\n").expect("buf");
        updated_buf.lines[0] = "UPDATED_5".into();
        updated_buf.version = 3;

        let new_record = TxRecord {
            id: 21,
            actor: "agent-2".into(),
            intent: "update file 5".into(),
            script: String::new(),
            status: TxStatus::Staged,
            files: vec![changed_path.clone()],
            added: 1,
            removed: 1,
            diff: String::new(),
            inverse_ops: Vec::new(),
        };

        let mut delta = PersistDelta {
            next_tx_id: Some(22),
            ..PersistDelta::default()
        };
        delta.upsert_buffers.insert(changed_path, updated_buf);
        delta.upsert_tx_log.insert(21, new_record);

        let before = store.conn.total_changes();
        store.apply_delta(&delta).expect("incremental delta");
        let after = store.conn.total_changes();
        let row_changes = after - before;
        assert_eq!(
            row_changes, 3,
            "expected 3 row changes (meta + 1 buffer + 1 tx), got {row_changes}"
        );

        let mut delete_delta = PersistDelta::default();
        delete_delta
            .delete_buffers
            .insert(PathBuf::from("src/file_10.rs"));
        let before_del = store.conn.total_changes();
        store.apply_delta(&delete_delta).expect("delete delta");
        let after_del = store.conn.total_changes();
        assert_eq!(after_del - before_del, 1);

        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 22);
        assert_eq!(loaded.buffers.len(), 19);
        assert_eq!(loaded.tx_log.len(), 21);
        let updated = loaded
            .buffers
            .iter()
            .find(|buf| buf.rel_path == Path::new("src/file_5.rs"))
            .expect("updated buffer present");
        assert_eq!(updated.version, 3);
        assert_eq!(updated.lines[0], "UPDATED_5");
        assert!(
            loaded
                .buffers
                .iter()
                .all(|buf| buf.rel_path != Path::new("src/file_10.rs"))
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delta_merge_coalesces_conflicts_resets_and_deletes_in_place() {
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
        first.upsert_metrics.insert(
            "bot-old".into(),
            (MetricsTotals::default(), BTreeSet::new()),
        );
        combined.merge(first);

        let mut reset_and_delete = PersistDelta {
            next_tx_id: Some(3),
            reset_metrics: true,
            ..PersistDelta::default()
        };
        reset_and_delete.delete_buffers.insert(path_a.clone());
        reset_and_delete.delete_buffers.insert(path_b.clone());
        combined.merge(reset_and_delete);

        let mut re_upsert = PersistDelta::default();
        re_upsert.upsert_buffers.insert(path_a.clone(), buf_a2);
        re_upsert.upsert_metrics.insert(
            "bot-new".into(),
            (MetricsTotals::default(), BTreeSet::new()),
        );
        combined.merge(re_upsert);

        assert_eq!(combined.next_tx_id, Some(5));
        assert!(combined.upsert_buffers.contains_key(&path_a));
        assert_eq!(combined.upsert_buffers[&path_a].version, 3);
        assert!(!combined.delete_buffers.contains(&path_a));
        assert!(!combined.upsert_buffers.contains_key(&path_b));
        assert!(combined.delete_buffers.contains(&path_b));
        assert!(combined.reset_metrics);
        assert!(!combined.upsert_metrics.contains_key("bot-old"));
        assert!(combined.upsert_metrics.contains_key("bot-new"));
    }

    #[test]
    fn delete_finished_tx_before_drops_only_older_finished_rows() {
        let path = temp_db_path("delete_finished_tx_before");
        let mut store = SqliteStore::open(&path).expect("open");
        let mut snapshot = seeded_snapshot(5);
        for record in &mut snapshot.tx_log[1..] {
            record.status = TxStatus::Committed;
        }
        store.save_snapshot(&snapshot).expect("save");

        let delta = PersistDelta {
            delete_finished_tx_before: Some(4),
            ..PersistDelta::default()
        };
        store.apply_delta(&delta).expect("delta");

        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        let ids: Vec<u64> = loaded.tx_log.iter().map(|record| record.id).collect();
        assert_eq!(ids, vec![1, 4, 5]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delete_tx_ids_removes_only_named_rows() {
        let path = temp_db_path("delete_tx_ids");
        let mut store = SqliteStore::open(&path).expect("open");
        store.save_snapshot(&seeded_snapshot(3)).expect("save");

        let delta = PersistDelta {
            delete_tx_ids: BTreeSet::from([2]),
            ..PersistDelta::default()
        };
        store.apply_delta(&delta).expect("delta");

        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        let ids: Vec<u64> = loaded.tx_log.iter().map(|record| record.id).collect();
        assert_eq!(ids, vec![1, 3]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_snapshot_restores_metrics_only_database_without_meta_row() {
        let path = temp_db_path("metrics_only_load");
        let mut store = SqliteStore::open(&path).expect("open");

        let mut tracker = MetricsTracker::default();
        tracker.record_find("scout", 64);
        tracker.record_peek("scout", "demo.txt", 400, 80);

        let mut delta = PersistDelta::default();
        delta.upsert_metrics.insert(
            "scout".into(),
            (
                tracker.by_actor()["scout"].clone(),
                tracker.peeked_paths()["scout"].clone(),
            ),
        );
        store.apply_delta(&delta).expect("apply metrics delta");

        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("metrics-only snapshot exists");
        assert_eq!(loaded.next_tx_id, 1);
        assert!(loaded.buffers.is_empty());
        assert!(loaded.tx_log.is_empty());
        assert_eq!(loaded.metrics.summary(None).totals.finds, 1);
        assert_eq!(loaded.metrics.summary(None).totals.peeks, 1);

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
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 3);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delta_persists_state_seq_observation_and_client_sessions() {
        let path = temp_db_path("sessions");
        let mut store = SqliteStore::open(&path).expect("open");

        let mut first = PersistDelta {
            state_seq: Some(4),
            last_focus: Some(FocusInfo {
                actor: "alice".into(),
                path: "src/lib.rs".into(),
                start: 10,
                end: 20,
                action: "peek".into(),
            }),
            replace_conflicts: Some(vec![ConflictInfo {
                actor: "bob".into(),
                path: "src/lib.rs".into(),
                reason: "overlap".into(),
            }]),
            ..PersistDelta::default()
        };
        first.upsert_client_sessions.insert(
            "default".into(),
            serde_json::json!({"view_mode": "files", "scroll": 7}),
        );

        let mut second = PersistDelta {
            state_seq: Some(9),
            ..PersistDelta::default()
        };
        second.upsert_client_sessions.insert(
            "default".into(),
            serde_json::json!({"view_mode": "stream", "scroll": 12}),
        );
        second.upsert_client_sessions.insert(
            "side".into(),
            serde_json::json!({"view_mode": "files", "scroll": 0}),
        );

        first.merge(second);
        store.apply_delta(&first).expect("apply merged delta");

        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot()
            .expect("load snapshot")
            .expect("snapshot exists");
        assert_eq!(loaded.state_seq, 9);
        assert_eq!(
            loaded.last_focus.as_ref().map(|focus| focus.actor.as_str()),
            Some("alice")
        );
        assert_eq!(loaded.recent_conflicts.len(), 1);
        assert_eq!(loaded.recent_conflicts[0].reason, "overlap");

        let sessions = reopened.load_client_sessions().expect("load sessions");
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions["default"]["scroll"], 12);
        assert_eq!(sessions["side"]["view_mode"], "files");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one scenario: fail, restore the table, retry"
    )]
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

        let mut tracker = MetricsTracker::default();
        tracker.record_peek("scout", "src/retry.rs", 120, 30);
        let mut metrics_delta = PersistDelta::default();
        metrics_delta.upsert_metrics.insert(
            "scout".into(),
            (
                tracker.by_actor()["scout"].clone(),
                tracker.peeked_paths()["scout"].clone(),
            ),
        );

        writer.enqueue_delta(metrics_delta);
        writer.flush();
        assert!(
            writer.last_error().is_none(),
            "retry after restoring meta must succeed and clear last_error"
        );

        writer.finish();
        let reopened = SqliteStore::open(&path).expect("reopen");
        let loaded = reopened
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 7);
        assert_eq!(loaded.state_seq, 11);
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].lines[0], "after");
        assert_eq!(loaded.tx_log.len(), 1);
        assert_eq!(loaded.tx_log[0].id, 6);
        assert_eq!(loaded.metrics.summary(None).totals.peeks, 1);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn open_waits_for_busy_timeout_when_another_connection_holds_lock() {
        use std::sync::mpsc;
        use std::time::Duration;

        let path = temp_db_path("open_busy_timeout");
        let (locked_tx, locked_rx) = mpsc::channel();
        let holder_path = path.clone();

        let holder = thread::spawn(move || {
            let conn = Connection::open(&holder_path).expect("holder open");
            conn.execute_batch("BEGIN IMMEDIATE;")
                .expect("holder begin immediate");
            locked_tx.send(()).expect("signal lock acquired");
            thread::sleep(Duration::from_millis(150));
            conn.execute_batch("COMMIT;").expect("holder commit");
        });

        locked_rx.recv().expect("wait for lock");
        let open_result = SqliteStore::open(&path);
        holder.join().expect("holder thread");

        assert!(
            open_result.is_ok(),
            "SqliteStore::open should wait via busy_timeout instead of failing immediately: {:?}",
            open_result.err()
        );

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
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.next_tx_id, 9);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn migration_v1_to_v2_to_v3_to_v4_preserves_sessions_and_defaults_base_version() {
        let path = temp_db_path("migrate_v1_v2_v3_v4");
        {
            let conn = Connection::open(&path).expect("open raw");
            conn.execute_batch(include_str!("../migrations/0001_init.sql"))
                .expect("apply v1");
            conn.execute_batch("PRAGMA user_version = 1;")
                .expect("set v1");
            conn.execute(
                "INSERT INTO buffers (
                    rel_path, disk_hash, version, trailing_newline, crlf,
                    base_lines_json, lines_json, history_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params!["src/old.rs", "hash", 2, 1, 0, r#"["a"]"#, r#"["b"]"#, "[]"],
            )
            .expect("insert legacy buffer");
            conn.execute_batch(include_str!("../migrations/0002_sessions.sql"))
                .expect("apply v2");
            conn.execute_batch("PRAGMA user_version = 2;")
                .expect("set v2");
            conn.execute(
                "INSERT INTO client_sessions (session_id, state_json) VALUES (?1, ?2)",
                params!["legacy", r#"{"scroll":4}"#],
            )
            .expect("insert legacy session");
        }

        let mut store = SqliteStore::open(&path).expect("migrate to v4");
        let version: u32 = store
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("query version");
        assert_eq!(version, 6);

        let loaded = store
            .load_snapshot()
            .expect("load snapshot")
            .expect("snapshot exists");
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].base_version, 1);
        assert_eq!(loaded.buffers[0].version, 2);

        let legacy_seq: i64 = store
            .conn
            .query_row(
                "SELECT updated_seq FROM client_sessions WHERE session_id = 'legacy'",
                [],
                |row| row.get(0),
            )
            .expect("query legacy updated_seq");
        assert_eq!(legacy_seq, 0);

        let mut delta = PersistDelta::default();
        delta
            .upsert_client_sessions
            .insert("fresh".into(), serde_json::json!({"scroll": 9}));
        store.apply_delta(&delta).expect("upsert fresh");

        let ordered = store
            .load_client_sessions_ordered()
            .expect("load ordered sessions");
        assert_eq!(ordered.len(), 2);
        assert_eq!(ordered[0].0, "legacy");
        assert_eq!(ordered[1].0, "fresh");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delete_client_sessions_merges_and_deletes_from_sqlite() {
        let path = temp_db_path("delete_client_sessions");
        let mut store = SqliteStore::open(&path).expect("open");

        let mut seed = PersistDelta::default();
        seed.upsert_client_sessions
            .insert("keep".into(), serde_json::json!({"scroll": 1}));
        seed.upsert_client_sessions
            .insert("drop_me".into(), serde_json::json!({"scroll": 2}));
        seed.upsert_client_sessions
            .insert("revive".into(), serde_json::json!({"scroll": 3}));
        store.apply_delta(&seed).expect("seed sessions");

        let mut delete_step = PersistDelta::default();
        delete_step.delete_client_sessions.insert("drop_me".into());
        delete_step.delete_client_sessions.insert("revive".into());

        let mut revive_step = PersistDelta::default();
        revive_step
            .upsert_client_sessions
            .insert("revive".into(), serde_json::json!({"scroll": 99}));

        let mut merged = PersistDelta::default();
        merged.merge(delete_step);
        merged.merge(revive_step);
        assert!(merged.delete_client_sessions.contains("drop_me"));
        assert!(!merged.delete_client_sessions.contains("revive"));
        assert!(merged.upsert_client_sessions.contains_key("revive"));

        store.apply_delta(&merged).expect("apply delete and revive");
        let sessions = store.load_client_sessions().expect("load sessions");
        assert_eq!(sessions.len(), 2);
        assert!(sessions.contains_key("keep"));
        assert!(!sessions.contains_key("drop_me"));
        assert_eq!(sessions["revive"]["scroll"], 99);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_client_sessions_caps_at_max_and_orders_by_recency() {
        let path = temp_db_path("bounded_client_sessions");
        let mut store = SqliteStore::open(&path).expect("open");

        let total = MAX_CLIENT_SESSIONS + 10;
        for index in 0..total {
            let mut delta = PersistDelta::default();
            delta.upsert_client_sessions.insert(
                format!("sess-{index:03}"),
                serde_json::json!({"index": index}),
            );
            store.apply_delta(&delta).expect("insert session");
        }

        // Touch the very first session so it becomes the most recent.
        let mut touch = PersistDelta::default();
        touch.upsert_client_sessions.insert(
            "sess-000".into(),
            serde_json::json!({"index": 0, "touched": true}),
        );
        store.apply_delta(&touch).expect("touch sess-000");

        let ordered = store
            .load_client_sessions_ordered()
            .expect("load ordered sessions");
        assert_eq!(ordered.len(), MAX_CLIENT_SESSIONS);
        assert_eq!(ordered.first().expect("oldest").0, "sess-011");
        assert_eq!(ordered.last().expect("newest").0, "sess-000");

        let map = store.load_client_sessions().expect("load map sessions");
        assert_eq!(map.len(), MAX_CLIENT_SESSIONS);
        assert!(map.contains_key("sess-000"));
        assert!(!map.contains_key("sess-001"));
        assert!(!map.contains_key("sess-010"));
        assert!(map.contains_key("sess-011"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn buffer_upsert_rewrites_base_lines_only_when_the_base_changes() {
        let path = temp_db_path("base_lines_write");
        let mut store = SqliteStore::open(&path).expect("open");
        let rel_path = PathBuf::from("src/a.rs");
        let mut buf = Buffer::from_bytes(rel_path.clone(), b"alpha\n").expect("buf");
        let mut delta = PersistDelta::default();
        delta.upsert_buffers.insert(rel_path.clone(), buf.clone());
        store.apply_delta(&delta).expect("insert");
        store
            .conn
            .execute_batch("UPDATE buffers SET base_lines_json = '[\"kept\"]';")
            .expect("mark stored base");

        buf.lines[0] = "beta".into();
        buf.version = 2;
        delta.upsert_buffers.insert(rel_path.clone(), buf.clone());
        store.apply_delta(&delta).expect("edit");
        let loaded = store.load_snapshot().expect("load").expect("snapshot");
        assert_eq!(*loaded.buffers[0].base_lines, vec!["kept"]);
        assert_eq!(loaded.buffers[0].lines, vec!["beta"]);

        buf.base_version = 2;
        delta.upsert_buffers.insert(rel_path, buf);
        store.apply_delta(&delta).expect("commit");
        let loaded = store.load_snapshot().expect("load").expect("snapshot");
        assert_eq!(*loaded.buffers[0].base_lines, vec!["alpha"]);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn buffer_base_version_survives_sqlite_roundtrip() {
        let path = temp_db_path("base_version_roundtrip");
        let mut store = SqliteStore::open(&path).expect("open");

        let mut buf =
            Buffer::from_bytes(PathBuf::from("src/lib.rs"), b"alpha\nbeta\n").expect("buf");
        buf.lines[0] = "ALPHA".into();
        buf.base_version = 3;
        buf.version = 4;

        let snapshot = WorkspaceSnapshot {
            next_tx_id: 2,
            state_seq: 1,
            buffers: vec![buf],
            tx_log: Vec::new(),
            metrics: MetricsTracker::default(),
            last_focus: None,
            recent_conflicts: Vec::new(),
        };

        store.save_snapshot(&snapshot).expect("save");
        let loaded = store
            .load_snapshot()
            .expect("load")
            .expect("snapshot exists");
        assert_eq!(loaded.buffers.len(), 1);
        assert_eq!(loaded.buffers[0].base_version, 3);
        assert_eq!(loaded.buffers[0].version, 4);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn bom_survives_sqlite_roundtrip() {
        let path = temp_db_path("bom_roundtrip");
        let mut store = SqliteStore::open(&path).expect("open");
        let buf =
            Buffer::from_bytes(PathBuf::from("a.py"), b"\xEF\xBB\xBF# header\n").expect("buf");
        let mut delta = PersistDelta::default();
        delta.upsert_buffers.insert(PathBuf::from("a.py"), buf);
        store.apply_delta(&delta).expect("save");
        let loaded = store.load_snapshot().expect("load").expect("snapshot");
        assert_eq!(loaded.buffers[0].to_bytes(), b"\xEF\xBB\xBF# header\n");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn merged_client_session_deltas_preserve_recency_order() {
        let path = temp_db_path("session_recency_merge");
        let mut store = SqliteStore::open(&path).expect("open");

        let mut first = PersistDelta::default();
        first
            .upsert_client_sessions
            .insert("sess-z".into(), serde_json::json!({"scroll": 1}));

        let mut second = PersistDelta::default();
        second
            .upsert_client_sessions
            .insert("sess-a".into(), serde_json::json!({"scroll": 2}));

        first.merge(second);
        store.apply_delta(&first).expect("apply merged delta");

        let ordered = store
            .load_client_sessions_ordered()
            .expect("load ordered sessions");
        let ids: Vec<&str> = ordered.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["sess-z", "sess-a"]);

        let _ = std::fs::remove_file(&path);
    }
}
