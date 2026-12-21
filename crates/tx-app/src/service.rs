//! One request against the durable state. `handle` opens a store
//! transaction, loads the state, runs the use case, saves the change and
//! commits. A request that never writes opens a read transaction, which
//! does not wait for the write lock. Every `tx` process calls `handle`.

use crate::exec::{program_creates, program_paths};
use crate::persist::{MAX_CLIENT_SESSIONS, PersistDelta};
use crate::store::{FileStore, LogDetail, Store};
use crate::workspace::{TxStatus, Workspace, WorkspaceSnapshot};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use tx_domain::protocol::{Event, Request, Response};

const MAX_SESSION_ID_LEN: usize = 64;
/// The largest client state that `PutClientState` accepts, in JSON bytes.
pub(crate) const MAX_CLIENT_STATE_BYTES: usize = 65_536;

/// The reply to one request and the events that it recorded. Each event
/// has its sequence number.
#[derive(Debug)]
pub struct Handled {
    pub response: Response,
    pub events: Vec<(u64, Event)>,
}

/// The part of the transaction log that `req` reads. Only these requests
/// read the diff or the inverse operations of a transaction.
pub(crate) fn log_detail(req: &Request) -> LogDetail {
    match req {
        Request::Log { .. }
        | Request::Diff { .. }
        | Request::NetDiff { .. }
        | Request::Undo { .. }
        | Request::Snapshot { .. } => LogDetail::Full,
        _ => LogDetail::Summary,
    }
}

/// Whether `req` never writes to the store. Such a request runs in a
/// read transaction. This match has no wildcard, so a new request kind
/// must be classified here.
fn is_read_only(req: &Request) -> bool {
    match req {
        Request::Status { .. }
        | Request::Log { .. }
        | Request::Agents { .. }
        | Request::Diff { .. }
        | Request::NetDiff { .. }
        | Request::Ls { .. }
        | Request::Snapshot { .. } => true,
        // Peek records focus. Find may record a read or a dropped buffer, so
        // `handle` runs it in a read transaction first.
        Request::Find { .. }
        | Request::Peek { .. }
        | Request::Outline { .. }
        | Request::Exec { .. }
        | Request::Undo { .. }
        | Request::Commit { .. }
        | Request::Reload { .. }
        | Request::PutClientState { .. } => false,
    }
}

/// A deferred read transaction can fail a write with `SQLITE_BUSY_SNAPSHOT`.
/// So a read-only request that wants to write fails instead.
fn forbid_writes(delta: &PersistDelta, events: &[Event]) -> Result<(), String> {
    if delta.is_empty() && events.is_empty() {
        return Ok(());
    }
    Err("a read-only request tried to write".into())
}

/// How a request runs in its store transaction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Write,
    /// A read transaction. A request that wants to write there fails.
    Read,
    /// A read transaction that stops when the request has something to save.
    Probe,
}

/// The end of one run: the reply, or the file store back for a rerun.
enum Ran<F> {
    Done(Handled),
    /// The reply of a probe whose only changes are new reads and find
    /// events, with the `state_seq` that the probe saw and the file store.
    /// The reads stay true only while no other request saved state since
    /// the probe, because a reload can replace the buffer that a read
    /// names. If the state moved, the request runs again as a write. The
    /// events get their numbers when they are saved.
    SaveReads(Handled, Box<PersistDelta>, Vec<Event>, u64, F),
    NeedsWrite(F),
}

fn finish<S: Store, T>(store: &mut S, result: Result<T, String>) -> Result<T, String> {
    let result = result.and_then(|value| {
        store.commit()?;
        Ok(value)
    });
    if result.is_err() {
        let _ = store.rollback();
    }
    result
}

/// Run `req` in one store transaction. A request that never writes uses a
/// read transaction, so it does not wait for the write lock. A `find` also
/// starts in a read transaction, so its walk of the tree does not hold the
/// write lock. It runs again in a write transaction only when it has a read
/// to save. A commit writes the source files before the store commits. A
/// crash between the two leaves buffers whose disk hash no longer matches.
/// The next request that loads one fails with `STALE` until `tx reload`
/// drops it.
pub fn handle<F: FileStore, S: Store>(
    mut files: F,
    store: &mut S,
    req: Request,
) -> Result<Handled, String> {
    if matches!(req, Request::Find { .. }) {
        store.begin_read()?;
        match run(files, store, req.clone(), Mode::Probe) {
            Ok(Ran::Done(handled)) => return finish(store, Ok(handled)),
            Ok(Ran::SaveReads(mut handled, mut delta, events, probe_seq, returned)) => {
                store.rollback()?;
                store.begin()?;
                match save_if_unmoved(store, probe_seq, &mut delta, events) {
                    Ok(Some(numbered)) => {
                        handled.events = numbered;
                        return finish(store, Ok(handled));
                    }
                    Ok(None) => {
                        files = returned;
                        store.rollback()?;
                    }
                    Err(err) => return finish(store, Err(err)),
                }
            }
            Ok(Ran::NeedsWrite(returned)) => {
                files = returned;
                store.rollback()?;
            }
            Err(err) => return finish(store, Err(err)),
        }
    }
    let mode = if is_read_only(&req) {
        store.begin_read()?;
        Mode::Read
    } else {
        store.begin()?;
        Mode::Write
    };
    let result = run(files, store, req, mode).map(|ran| match ran {
        Ran::Done(handled) => handled,
        Ran::SaveReads(..) | Ran::NeedsWrite(_) => unreachable!("only a probe asks for more"),
    });
    finish(store, result)
}

fn run<F: FileStore, S: Store>(
    files: F,
    store: &mut S,
    req: Request,
    mode: Mode,
) -> Result<Ran<F>, String> {
    let (loaded, open_rows) = load(&files, store, &req)?;
    let mut ws = Workspace::new(files);
    ws.open_rows = open_rows;
    if let Some(snapshot) = loaded {
        ws.restore_snapshot(snapshot);
    }
    let start_seq = ws.state_seq();
    let reads_before = ws.read_entries();
    let versions_before = buffer_versions(&ws);
    let acted = describe(&req);
    let (response, mut events, mut delta) = match req {
        Request::Snapshot { session, limit, by } => {
            let sessions = store.load_client_sessions()?;
            let resp = snapshot_reply(&ws, &sessions, session.as_deref(), limit, by.as_deref());
            (resp, Vec::new(), PersistDelta::default())
        }
        Request::PutClientState { session, state } => {
            let sessions = store.load_client_sessions()?;
            let (resp, delta) = put_client_state(sessions, session, state);
            (resp, Vec::new(), delta)
        }
        other => apply_request(&mut ws, other),
    };
    record_dropped_rows(&mut ws, acted.as_ref(), &delta, &mut events);
    record_refusal(&mut ws, acted, &response, &mut events);
    record_state_seq(&ws, &events, &mut delta);
    record_new_reads(&ws, &reads_before, &mut delta);
    record_reloaded_buffers(&ws, &versions_before, &mut delta);
    if mode == Mode::Probe
        && events
            .iter()
            .all(|event| matches!(event, Event::Find { .. }))
    {
        // A find event gets its number in the write transaction that saves it.
        let state_seq = delta.state_seq.take();
        if delta.is_empty_but_reads() && !(delta.is_empty() && events.is_empty()) {
            let handled = Handled {
                response,
                events: Vec::new(),
            };
            return Ok(Ran::SaveReads(
                handled,
                Box::new(delta),
                events,
                start_seq,
                ws.into_store(),
            ));
        }
        delta.state_seq = state_seq;
    }
    if mode == Mode::Probe && !(delta.is_empty() && events.is_empty()) {
        return Ok(Ran::NeedsWrite(ws.into_store()));
    }
    if mode != Mode::Write {
        forbid_writes(&delta, &events)?;
    }
    let numbered = save(store, start_seq, events, &delta)?;
    Ok(Ran::Done(Handled {
        response,
        events: numbered,
    }))
}

/// A reload that drops a buffer row also drops its reads, and the file
/// then restarts at v1. A reload that reverts no staged tx records no
/// event, so a find probe that read the old row would not see that the
/// state moved. Record an `Action` event, so that it moves.
fn record_dropped_rows<F: FileStore>(
    ws: &mut Workspace<F>,
    acted: Option<&(String, &'static str, String)>,
    delta: &PersistDelta,
    events: &mut Vec<Event>,
) {
    let Some((actor, verb, target)) = acted else {
        return;
    };
    if *verb != "reload" || delta.delete_buffers.is_empty() || !events.is_empty() {
        return;
    }
    events.push(Event::Action {
        actor: actor.clone(),
        verb: (*verb).into(),
        target: target.clone(),
        exit_code: 0,
        detail: format!("dropped {} buffers", delta.delete_buffers.len()),
    });
    ws.record_events(events);
}

/// A refusal changes no state, so no use case records it. Record an
/// `Action` event, so that watch can show it.
fn record_refusal<F: FileStore>(
    ws: &mut Workspace<F>,
    acted: Option<(String, &'static str, String)>,
    response: &Response,
    events: &mut Vec<Event>,
) {
    let Some((actor, verb, target)) = acted else {
        return;
    };
    if !events.is_empty() || response.exit_code == 0 {
        return;
    }
    events.push(Event::Action {
        actor,
        verb: verb.into(),
        target,
        exit_code: response.exit_code,
        detail: response.output.lines().next().unwrap_or_default().into(),
    });
    ws.record_events(events);
}

/// The actor, verb and target of a request that names an actor, for its
/// `Action` event when it fails.
fn describe(req: &Request) -> Option<(String, &'static str, String)> {
    let (actor, verb, target) = match req {
        Request::Find { actor, pattern, .. } => (actor.as_str(), "find", pattern.clone()),
        Request::Peek { actor, path, .. } => (actor.as_str(), "peek", path.clone()),
        Request::Outline { actor, path, .. } => (actor.as_str(), "outline", path.clone()),
        Request::Exec { actor, intent, .. } => (actor.as_str(), "exec", intent.clone()),
        Request::Undo { actor, tx_id } => (
            actor.as_str(),
            "undo",
            tx_id.map_or_else(String::new, |id| format!("tx#{id}")),
        ),
        Request::Commit { actor, paths, .. } => (actor.as_str(), "commit", paths.join(" ")),
        Request::Reload { paths } => ("reload", "reload", paths.join(" ")),
        _ => return None,
    };
    Some((actor.into(), verb, target))
}

/// Persist `delta` and `events`. The events get numbers after `start_seq`.
fn save<S: Store>(
    store: &mut S,
    start_seq: u64,
    events: Vec<Event>,
    delta: &PersistDelta,
) -> Result<Vec<(u64, Event)>, String> {
    store.apply(delta)?;
    let mut numbered = Vec::with_capacity(events.len());
    for (offset, event) in events.into_iter().enumerate() {
        let seq = start_seq.saturating_add(u64::try_from(offset).unwrap_or(0) + 1);
        numbered.push((seq, event));
    }
    if !numbered.is_empty() {
        store.append_events(&numbered)?;
    }
    Ok(numbered)
}

/// As `save_probe`, but `None` when another request saved state after the
/// probe read `state_seq`. The caller then runs the request again.
fn save_if_unmoved<S: Store>(
    store: &mut S,
    probe_seq: u64,
    delta: &mut PersistDelta,
    events: Vec<Event>,
) -> Result<Option<Vec<(u64, Event)>>, String> {
    if store.state_seq()? != probe_seq {
        return Ok(None);
    }
    save_probe(store, delta, events).map(Some)
}

/// Save what a probe found in a write transaction. Another request may
/// have saved events since the probe read `state_seq`, so the events get
/// numbers after the stored one.
pub(crate) fn save_probe<S: Store>(
    store: &mut S,
    delta: &mut PersistDelta,
    events: Vec<Event>,
) -> Result<Vec<(u64, Event)>, String> {
    if events.is_empty() {
        store.apply(delta)?;
        return Ok(Vec::new());
    }
    let start_seq = store.state_seq()?;
    let count = u64::try_from(events.len()).unwrap_or(u64::MAX);
    delta.state_seq = Some(start_seq.saturating_add(count));
    save(store, start_seq, events, delta)
}

fn load<F: FileStore, S: Store>(
    files: &F,
    store: &S,
    req: &Request,
) -> Result<(Option<WorkspaceSnapshot>, Option<usize>), String> {
    if matches!(req, Request::PutClientState { .. }) {
        // It needs only the client sessions, so it loads no snapshot.
        return Ok((None, None));
    }
    let log = log_detail(req);
    let Some(mut paths) = touched_paths(files, req) else {
        return Ok((store.load_snapshot(log)?, None));
    };
    let mut open_rows = None;
    if matches!(
        req,
        Request::Ls { .. }
            | Request::Status { .. }
            | Request::Diff { .. }
            | Request::NetDiff { .. }
            | Request::Commit { .. }
    ) {
        // These requests act on every buffer with staged edits, besides
        // the ones they name. A clean buffer has nothing for them.
        let (dirty, rows) = store.dirty_candidates()?;
        paths.extend(dirty);
        paths.sort();
        paths.dedup();
        open_rows = Some(rows);
    }
    if matches!(req, Request::Exec { program, .. } if program_creates(program)) {
        // A create must see every staged new file to refuse a case twin.
        let (dirty, _) = store.dirty_candidates()?;
        paths.extend(dirty);
        paths.sort();
        paths.dedup();
    }
    Ok((store.load_snapshot_of(log, &paths)?, open_rows))
}

/// The buffers that `req` names. Loading only those
/// keeps a request fast in a workspace with many staged files. `None`
/// means every buffer.
fn touched_paths<F: FileStore>(files: &F, req: &Request) -> Option<Vec<PathBuf>> {
    let raw = match req {
        Request::Log { .. }
        | Request::Agents { .. }
        | Request::Snapshot { .. }
        | Request::PutClientState { .. }
        | Request::Ls { .. }
        | Request::Status { .. } => Vec::new(),
        Request::Peek { path, .. } | Request::Outline { path, .. } => vec![path.clone()],
        Request::Diff { path, .. } | Request::NetDiff { path, .. } => {
            path.iter().cloned().collect()
        }
        Request::Commit { paths, .. } => paths.clone(),
        // A program that does not parse fails before it reads a buffer.
        Request::Exec { program, .. } => program_paths(program).unwrap_or_default(),
        _ => return None,
    };
    let mut paths = Vec::with_capacity(raw.len());
    for item in raw {
        // A path that does not resolve fails in the use case with its own error.
        paths.push(files.resolve_rel_path(&item).ok()?);
    }
    Some(paths)
}

fn validate_session_id(session: &str) -> Result<(), String> {
    if session.is_empty() || session.len() > MAX_SESSION_ID_LEN {
        return Err(format!(
            "session id must be 1..={MAX_SESSION_ID_LEN} characters"
        ));
    }
    if !session.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("session id must contain only printable ASCII characters".into());
    }
    Ok(())
}

fn edit_delta<F: FileStore>(ws: &Workspace<F>, exit_code: i32) -> PersistDelta {
    if exit_code != 0 {
        return PersistDelta::default();
    }
    let mut delta = PersistDelta {
        next_tx_id: Some(ws.next_tx_id()),
        ..PersistDelta::default()
    };
    if let Some(record) = ws.tx_log.last() {
        delta.upsert_tx_log.insert(record.id, record.clone());
        for file in &record.files {
            if let Some(buf) = ws.buffers.get(file) {
                delta.upsert_buffers.insert(file.clone(), buf.clone());
            }
        }
    }
    delta
}

fn undo_delta<F: FileStore>(ws: &Workspace<F>, events: &[Event], exit_code: i32) -> PersistDelta {
    if exit_code != 0 {
        return PersistDelta::default();
    }
    let mut delta = PersistDelta::default();
    for event in events {
        let Event::TxReverted { tx_id, .. } = event else {
            continue;
        };
        let Some(record) = ws.tx_record(*tx_id) else {
            continue;
        };
        delta.upsert_tx_log.insert(record.id, record.clone());
        for file in &record.files {
            if let Some(buf) = ws.buffers.get(file) {
                delta.upsert_buffers.insert(file.clone(), buf.clone());
            }
        }
    }
    prune_finished_tx_rows(ws, &mut delta);
    delta
}

/// Delete finished tx rows older than the oldest finished tx left in the
/// log, after `drop_old_finished_txs` trimmed it in memory.
fn prune_finished_tx_rows<F: FileStore>(ws: &Workspace<F>, delta: &mut PersistDelta) {
    delta.delete_finished_tx_before = ws
        .tx_log
        .iter()
        .find(|rec| rec.status != TxStatus::Staged)
        .map(|rec| rec.id);
}

fn commit_delta<F: FileStore>(ws: &Workspace<F>, events: &[Event]) -> PersistDelta {
    let mut delta = PersistDelta::default();
    for event in events {
        let Event::Committed { files, tx_ids, .. } = event else {
            continue;
        };
        for file in files {
            let rel = PathBuf::from(file);
            if let Some(buf) = ws.buffers.get(&rel) {
                delta.upsert_buffers.insert(rel, buf.clone());
            }
        }
        prune_finished_tx_rows(ws, &mut delta);
        for &tx_id in tx_ids {
            if let Some(record) = ws.tx_record(tx_id) {
                delta.upsert_tx_log.insert(record.id, record.clone());
            } else {
                delta.delete_tx_ids.insert(tx_id);
            }
        }
    }
    delta
}

fn persisted_buffer_paths<F: FileStore>(ws: &Workspace<F>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for (rel, buf) in &ws.buffers {
        if buf.is_dirty() || !buf.history.is_empty() || buf.version > 1 {
            paths.push(rel.clone());
        }
    }
    paths
}

fn buffer_versions<F: FileStore>(ws: &Workspace<F>) -> BTreeMap<PathBuf, u64> {
    let mut versions = BTreeMap::new();
    for (rel, buf) in &ws.buffers {
        versions.insert(rel.clone(), buf.version);
    }
    versions
}

/// Store a buffer that a reload moved to a new version, also when the
/// request failed or left it clean. Without the row, the next request
/// would load the file as v1 again and a client could name a version
/// that now points at other text.
fn record_reloaded_buffers<F: FileStore>(
    ws: &Workspace<F>,
    before: &BTreeMap<PathBuf, u64>,
    delta: &mut PersistDelta,
) {
    for (rel, buf) in &ws.buffers {
        if buf.version > 1 && before.get(rel) != Some(&buf.version) {
            delta
                .upsert_buffers
                .entry(rel.clone())
                .or_insert_with(|| buf.clone());
        }
    }
}

/// Delete the stored row of each candidate buffer that the request dropped
/// or left clean with no history.
fn record_cleared_buffers<F: FileStore>(
    ws: &Workspace<F>,
    candidates: impl IntoIterator<Item = PathBuf>,
    delta: &mut PersistDelta,
) {
    for rel in candidates {
        let should_delete = match ws.buffers.get(&rel) {
            None => true,
            Some(buf) => !buf.is_dirty() && buf.history.is_empty() && buf.version <= 1,
        };
        if should_delete {
            delta.delete_buffers.insert(rel);
        }
    }
}

fn reload_delta<F: FileStore>(
    ws: &Workspace<F>,
    mut candidates: BTreeSet<PathBuf>,
    events: &[Event],
    exit_code: i32,
) -> PersistDelta {
    if exit_code != 0 {
        return PersistDelta::default();
    }
    for rel in ws.buffers.keys() {
        candidates.insert(rel.clone());
    }
    let mut delta = PersistDelta::default();
    record_cleared_buffers(ws, candidates, &mut delta);
    for event in events {
        let Event::TxReverted { tx_id, .. } = event else {
            continue;
        };
        if let Some(record) = ws.tx_record(*tx_id) {
            delta.upsert_tx_log.insert(record.id, record.clone());
        } else {
            // Dropped from the log by the cap in this request; it is reverted.
            delta.delete_tx_ids.insert(*tx_id);
        }
    }
    prune_finished_tx_rows(ws, &mut delta);
    delta
}

fn apply_read_request<F: FileStore>(
    ws: &mut Workspace<F>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    let persisted_before = persisted_buffer_paths(ws);
    let (resp, events) = match req {
        Request::Find {
            pattern,
            paths,
            max,
            actor,
        } => ws.find(&pattern, &paths, max, &actor),
        Request::Peek {
            path,
            start,
            end,
            block,
            actor,
        } => ws.peek(&path, start, end, block, &actor),
        Request::Outline { path, line, actor } => ws.outline(&path, line, &actor),
        _ => unreachable!("apply_read_request takes only find, peek and outline"),
    };
    let mut delta = PersistDelta::default();
    record_cleared_buffers(ws, persisted_before, &mut delta);
    (resp, events, delta)
}

fn apply_request<F: FileStore>(
    ws: &mut Workspace<F>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    match req {
        Request::Find { .. } | Request::Peek { .. } | Request::Outline { .. } => {
            apply_read_request(ws, req)
        }
        Request::Exec {
            program,
            actor,
            intent,
            diff,
        } => {
            let persisted_before = persisted_buffer_paths(ws);
            let (resp, events) = ws.exec(&program, &actor, &intent, diff);
            let mut delta = edit_delta(ws, resp.exit_code);
            record_cleared_buffers(ws, persisted_before, &mut delta);
            (resp, events, delta)
        }
        Request::Undo { tx_id, actor } => {
            let (resp, events) = ws.undo(tx_id, &actor);
            let delta = undo_delta(ws, &events, resp.exit_code);
            (resp, events, delta)
        }
        Request::Commit {
            paths,
            actor,
            json,
            all,
        } => {
            let (resp, events) = ws.commit(&paths, &actor, all, json);
            let delta = commit_delta(ws, &events);
            (resp, events, delta)
        }
        Request::Reload { paths } => apply_reload(ws, &paths),
        other => (
            apply_read_only_request(ws, other),
            Vec::new(),
            PersistDelta::default(),
        ),
    }
}

fn apply_reload<F: FileStore>(
    ws: &mut Workspace<F>,
    paths: &[String],
) -> (Response, Vec<Event>, PersistDelta) {
    let mut candidates = BTreeSet::new();
    for rel in ws.buffers.keys() {
        candidates.insert(rel.clone());
    }
    let (resp, events) = ws.reload(paths);
    let delta = reload_delta(ws, candidates, &events, resp.exit_code);
    (resp, events, delta)
}

fn apply_read_only_request<F: FileStore>(ws: &Workspace<F>, req: Request) -> Response {
    match req {
        Request::Ls {
            paths,
            pattern,
            max,
        } => ws.ls(&paths, pattern.as_deref(), max),
        Request::Status { json } => ws.status(json),
        Request::Log {
            limit,
            json,
            by,
            path,
        } => ws.log(limit, json, by.as_deref(), path.as_deref()),
        Request::Agents { json } => ws.agents(json),
        Request::Diff { path, tx_id, by } => ws.diff(path.as_deref(), tx_id, by.as_deref()),
        Request::NetDiff { by, path } => ws.net_diff(by.as_deref(), path.as_deref()),
        _ => unreachable!("apply_request routes every other request"),
    }
}

fn snapshot_reply<F: FileStore>(
    ws: &Workspace<F>,
    sessions: &[(String, serde_json::Value)],
    session: Option<&str>,
    limit: usize,
    by: Option<&str>,
) -> Response {
    let mut view = ws.snapshot_view(limit, by);
    if let Some(session_id) = session {
        if let Err(err) = validate_session_id(session_id) {
            return Response::err(3, format!("{err}\n"));
        }
        for (stored_id, state) in sessions {
            if stored_id == session_id {
                view.client_state = Some(state.clone());
            }
        }
    }
    let payload = serde_json::to_value(&view).unwrap_or(serde_json::Value::Null);
    Response::ok_with_data(format!("snapshot seq {}\n", view.state_seq), payload)
}

/// Save one client session. `sessions` holds the stored sessions, oldest
/// first. The oldest sessions above `MAX_CLIENT_SESSIONS` are deleted.
fn put_client_state(
    sessions: Vec<(String, serde_json::Value)>,
    session: String,
    state: serde_json::Value,
) -> (Response, PersistDelta) {
    if let Err(err) = validate_session_id(&session) {
        return (
            Response::err(3, format!("{err}\n")),
            PersistDelta::default(),
        );
    }
    let encoded_len = serde_json::to_vec(&state).map_or(usize::MAX, |bytes| bytes.len());
    if encoded_len > MAX_CLIENT_STATE_BYTES {
        return (
            Response::err(
                3,
                format!("client state exceeds {MAX_CLIENT_STATE_BYTES} byte limit\n"),
            ),
            PersistDelta::default(),
        );
    }
    let mut order = VecDeque::with_capacity(sessions.len() + 1);
    for (stored_id, _) in sessions {
        if stored_id != session {
            order.push_back(stored_id);
        }
    }
    order.push_back(session.clone());
    let mut delta = PersistDelta::default();
    delta.upsert_client_sessions.insert(session, state);
    while order.len() > MAX_CLIENT_SESSIONS {
        let Some(oldest) = order.pop_front() else {
            break;
        };
        delta.delete_client_sessions.insert(oldest);
    }
    (Response::ok("client state saved\n"), delta)
}

/// Save each changed read. A file without a stored buffer needs it too:
/// another actor may change and commit that file before the next edit.
/// The store drops a read that no request saves for a long time.
fn record_new_reads<F: FileStore>(
    ws: &Workspace<F>,
    before: &[(String, PathBuf, u64, String)],
    delta: &mut PersistDelta,
) {
    for entry in ws.read_entries() {
        if before.binary_search(&entry).is_ok() {
            continue;
        }
        let (actor, rel, version, disk_hash) = entry;
        delta
            .upsert_reads
            .insert((actor, rel), (version, disk_hash));
    }
}

fn record_state_seq<F: FileStore>(ws: &Workspace<F>, events: &[Event], delta: &mut PersistDelta) {
    if !events.is_empty() {
        delta.state_seq = Some(ws.state_seq());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_only_request_that_leaves_no_trace_passes() {
        assert!(forbid_writes(&PersistDelta::default(), &[]).is_ok());
    }

    #[test]
    fn a_read_only_request_may_not_save_a_delta() {
        let delta = PersistDelta {
            state_seq: Some(1),
            ..PersistDelta::default()
        };
        assert!(forbid_writes(&delta, &[]).is_err());
    }

    #[test]
    fn a_read_only_request_may_not_record_an_event() {
        let event = Event::TxReverted {
            tx_id: 1,
            actor: "bot".into(),
        };
        assert!(forbid_writes(&PersistDelta::default(), &[event]).is_err());
    }
}
