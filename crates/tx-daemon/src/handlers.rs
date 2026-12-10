use crate::storage::{MAX_CLIENT_SESSIONS, PersistDelta, StorageWriter};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast};
use tx_app::{OsFileStore, TxRecord, Workspace};
use tx_domain::protocol::{Event, Request, Response, StreamFrame};

const MAX_SESSION_ID_LEN: usize = 64;
pub(crate) const MAX_CLIENT_STATE_BYTES: usize = 65_536;

pub(crate) struct DaemonState {
    pub(crate) workspace: Workspace<OsFileStore>,
    pub(crate) client_sessions: BTreeMap<String, serde_json::Value>,
    pub(crate) client_session_order: VecDeque<String>,
    pub(crate) shutting_down: bool,
}

impl DaemonState {
    pub(crate) fn from_ordered_sessions(
        workspace: Workspace<OsFileStore>,
        ordered_sessions: Vec<(String, serde_json::Value)>,
    ) -> Self {
        let mut client_sessions = BTreeMap::new();
        let mut client_session_order = VecDeque::with_capacity(ordered_sessions.len());
        for (session_id, state) in ordered_sessions {
            if client_sessions.insert(session_id.clone(), state).is_none() {
                client_session_order.push_back(session_id);
            }
        }
        Self {
            workspace,
            client_sessions,
            client_session_order,
            shutting_down: false,
        }
    }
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

fn insert_actor_metrics(delta: &mut PersistDelta, ws: &Workspace<OsFileStore>, actor: &str) {
    let Some(totals) = ws.metrics.by_actor().get(actor) else {
        return;
    };
    let peeked = ws
        .metrics
        .peeked_paths()
        .get(actor)
        .cloned()
        .unwrap_or_default();
    delta
        .upsert_metrics
        .insert(actor.to_string(), (totals.clone(), peeked));
}

fn actor_metrics_delta(ws: &Workspace<OsFileStore>, actor: &str) -> PersistDelta {
    let mut delta = PersistDelta::default();
    insert_actor_metrics(&mut delta, ws, actor);
    delta
}

fn find_tx_record(ws: &Workspace<OsFileStore>, tx_id: u64) -> Option<&TxRecord> {
    let index = ws.tx_log.binary_search_by_key(&tx_id, |rec| rec.id).ok()?;
    ws.tx_log.get(index)
}

fn batch_delta(ws: &Workspace<OsFileStore>, actor: &str, exit_code: i32) -> PersistDelta {
    if exit_code == 0 {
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
        insert_actor_metrics(&mut delta, ws, actor);
        return delta;
    }
    if exit_code == 2 {
        return actor_metrics_delta(ws, actor);
    }
    PersistDelta::default()
}

fn undo_delta(ws: &Workspace<OsFileStore>, events: &[Event], exit_code: i32) -> PersistDelta {
    if exit_code != 0 {
        return PersistDelta::default();
    }
    let mut delta = PersistDelta::default();
    for event in events {
        let Event::TxReverted { tx_id, .. } = event else {
            continue;
        };
        let Some(record) = find_tx_record(ws, *tx_id) else {
            continue;
        };
        delta.upsert_tx_log.insert(record.id, record.clone());
        for file in &record.files {
            if let Some(buf) = ws.buffers.get(file) {
                delta.upsert_buffers.insert(file.clone(), buf.clone());
            }
        }
    }
    delta
}

fn commit_delta(ws: &Workspace<OsFileStore>, events: &[Event], actor: &str) -> PersistDelta {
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
        delta.delete_finished_tx_before = ws
            .tx_log
            .iter()
            .find(|rec| rec.status != tx_app::TxStatus::Staged)
            .map(|rec| rec.id);
        for &tx_id in tx_ids {
            if let Some(record) = find_tx_record(ws, tx_id) {
                delta.upsert_tx_log.insert(record.id, record.clone());
            } else {
                delta.delete_tx_ids.insert(tx_id);
            }
        }
        insert_actor_metrics(&mut delta, ws, actor);
    }
    delta
}

fn persisted_buffer_paths(ws: &Workspace<OsFileStore>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for (rel, buf) in &ws.buffers {
        if buf.is_dirty() || !buf.history.is_empty() {
            paths.push(rel.clone());
        }
    }
    paths
}

fn record_cleared_buffers(
    ws: &Workspace<OsFileStore>,
    candidates: impl IntoIterator<Item = PathBuf>,
    delta: &mut PersistDelta,
) {
    for rel in candidates {
        let should_delete = match ws.buffers.get(&rel) {
            None => true,
            Some(buf) => !buf.is_dirty() && buf.history.is_empty(),
        };
        if should_delete {
            delta.delete_buffers.insert(rel);
        }
    }
}

fn reload_delta(
    ws: &Workspace<OsFileStore>,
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
        if let Some(record) = find_tx_record(ws, *tx_id) {
            delta.upsert_tx_log.insert(record.id, record.clone());
        }
    }
    delta
}

fn apply_metrics_request(
    ws: &mut Workspace<OsFileStore>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    match req {
        Request::Find {
            pattern,
            paths,
            max,
            actor,
        } => {
            let persisted_before = persisted_buffer_paths(ws);
            let (resp, events) = ws.find(&pattern, &paths, max, &actor);
            let mut delta = if resp.exit_code == 0 {
                actor_metrics_delta(ws, &actor)
            } else {
                PersistDelta::default()
            };
            record_cleared_buffers(ws, persisted_before, &mut delta);
            (resp, events, delta)
        }
        Request::Peek {
            path,
            start,
            end,
            block,
            actor,
        } => {
            let persisted_before = persisted_buffer_paths(ws);
            let (resp, events) = ws.peek(&path, start, end, block, &actor);
            let mut delta = if resp.exit_code == 0 {
                actor_metrics_delta(ws, &actor)
            } else {
                PersistDelta::default()
            };
            record_cleared_buffers(ws, persisted_before, &mut delta);
            (resp, events, delta)
        }
        Request::Stats { json, by, reset } => {
            let (resp, events) = ws.stats(json, by.as_deref(), reset);
            let delta = if reset {
                PersistDelta {
                    reset_metrics: true,
                    ..PersistDelta::default()
                }
            } else {
                PersistDelta::default()
            };
            (resp, events, delta)
        }
        _ => unreachable!(),
    }
}

fn apply_request(
    ws: &mut Workspace<OsFileStore>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    match req {
        Request::Find { .. } | Request::Peek { .. } | Request::Stats { .. } => {
            apply_metrics_request(ws, req)
        }
        Request::Batch {
            ops,
            actor,
            intent,
            diff,
            expect_subs,
        } => {
            let persisted_before = persisted_buffer_paths(ws);
            let (resp, events) = ws.apply_batch_expecting(&ops, &actor, &intent, diff, expect_subs);
            let mut delta = batch_delta(ws, &actor, resp.exit_code);
            record_cleared_buffers(ws, persisted_before, &mut delta);
            (resp, events, delta)
        }
        Request::Exec {
            program,
            actor,
            intent,
            diff,
        } => {
            let persisted_before = persisted_buffer_paths(ws);
            let (resp, events) = ws.exec(&program, &actor, &intent, diff);
            let mut delta = batch_delta(ws, &actor, resp.exit_code);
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
            let delta = commit_delta(ws, &events, &actor);
            (resp, events, delta)
        }
        Request::Reload { paths } => apply_reload(ws, &paths),
        Request::GetTxFileDiff { tx_id, path } => (
            ws.get_tx_file_diff(tx_id, &path),
            vec![],
            PersistDelta::default(),
        ),
        other => apply_read_only_request(ws, other),
    }
}

fn apply_reload(
    ws: &mut Workspace<OsFileStore>,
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

fn apply_read_only_request(
    ws: &Workspace<OsFileStore>,
    req: Request,
) -> (Response, Vec<Event>, PersistDelta) {
    let resp = match req {
        Request::Status { json } => ws.status(json),
        Request::Log { limit, json, by } => ws.log(limit, json, by.as_deref()),
        Request::Agents { json } => ws.agents(json),
        Request::Diff { path, tx_id, by } => ws.diff(path.as_deref(), tx_id, by.as_deref()),
        Request::ExportPatch { by } => ws.diff(None, None, by.as_deref()),
        Request::ExportTar { out_path, by } => ws.export_tar(&out_path, by.as_deref()),
        Request::NetDiff { by, path } => ws.net_diff(by.as_deref(), path.as_deref()),
        Request::GetStagedFile { path } => ws.get_staged_file(&path),
        Request::Shutdown => Response::ok("daemon stopped\n"),
        _ => unreachable!(),
    };
    (resp, vec![], PersistDelta::default())
}

pub(crate) fn attach_persistence_error(resp: &mut Response, json: bool, err: &str) {
    if let Some(serde_json::Value::Object(map)) = resp.data.as_mut() {
        map.insert(
            "persistence_error".into(),
            serde_json::Value::String(err.to_string()),
        );
    }
    if json {
        if let Some(data) = resp.data.as_ref() {
            resp.output = serde_json::to_string_pretty(data).unwrap_or_default() + "\n";
        }
        return;
    }
    resp.output.push_str("warning: persistence failed: ");
    resp.output.push_str(err);
    resp.output.push('\n');
}

fn apply_snapshot(
    daemon: &DaemonState,
    session: Option<&str>,
    limit: usize,
    by: Option<&str>,
) -> Response {
    let mut view = daemon.workspace.snapshot_view(limit, by);
    if let Some(session_id) = session {
        if let Err(err) = validate_session_id(session_id) {
            return Response::err(3, format!("{err}\n"));
        }
        view.client_state = daemon.client_sessions.get(session_id).cloned();
    }
    let payload = serde_json::to_value(&view).unwrap_or(serde_json::Value::Null);
    Response::ok_with_data(format!("snapshot seq {}\n", view.state_seq), payload)
}

fn apply_put_client_state(
    daemon: &mut DaemonState,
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
    if let Some(position) = daemon
        .client_session_order
        .iter()
        .position(|existing| existing == &session)
    {
        daemon.client_session_order.remove(position);
    }
    daemon.client_session_order.push_back(session.clone());
    daemon
        .client_sessions
        .insert(session.clone(), state.clone());
    let mut delta = PersistDelta::default();
    delta.upsert_client_sessions.insert(session, state);
    while daemon.client_sessions.len() > MAX_CLIENT_SESSIONS {
        let Some(oldest) = daemon.client_session_order.pop_front() else {
            break;
        };
        daemon.client_sessions.remove(&oldest);
        delta.upsert_client_sessions.remove(&oldest);
        delta.delete_client_sessions.insert(oldest);
    }
    (Response::ok("client state saved\n"), delta)
}

fn populate_observation_delta(
    ws: &Workspace<OsFileStore>,
    events: &[Event],
    delta: &mut PersistDelta,
) {
    if events.is_empty() {
        return;
    }
    delta.state_seq = Some(ws.state_seq());
    let mut saw_focus = false;
    let mut saw_conflict = false;
    for event in events {
        match event {
            Event::Focus { .. } => saw_focus = true,
            Event::Conflict { .. } => saw_conflict = true,
            _ => {}
        }
    }
    if saw_focus {
        delta.last_focus = ws.last_focus().cloned();
    }
    if saw_conflict {
        delta.replace_conflicts = Some(ws.recent_conflicts().to_vec());
    }
}

pub(crate) async fn dispatch(
    state: &Arc<Mutex<DaemonState>>,
    writer: &StorageWriter,
    tx_events: &broadcast::Sender<StreamFrame>,
    req: Request,
) -> (Response, bool) {
    let should_shutdown = matches!(req, Request::Shutdown);
    let is_commit = matches!(req, Request::Commit { .. });
    // Replies of read-only requests stay clean; a state change must not hide a lost write.
    let warn_json = match req {
        Request::Status { json } | Request::Commit { json, .. } => Some(json),
        Request::Batch { .. }
        | Request::Exec { .. }
        | Request::Undo { .. }
        | Request::Reload { .. } => Some(false),
        _ => None,
    };
    let mut resp = {
        let mut daemon = state.lock().await;
        if daemon.shutting_down && !should_shutdown {
            return (Response::err(3, "daemon is shutting down\n"), false);
        }
        let (resp, delta) = match req {
            Request::Snapshot { session, limit, by } => (
                apply_snapshot(&daemon, session.as_deref(), limit, by.as_deref()),
                PersistDelta::default(),
            ),
            Request::PutClientState { session, state } => {
                apply_put_client_state(&mut daemon, session, state)
            }
            other => {
                let start_seq = daemon.workspace.state_seq();
                let (resp, events, mut delta) = apply_request(&mut daemon.workspace, other);
                populate_observation_delta(&daemon.workspace, &events, &mut delta);
                // Broadcast while holding the mutex so frames arrive in strict seq order.
                for (offset, event) in events.into_iter().enumerate() {
                    let seq = start_seq.saturating_add(u64::try_from(offset).unwrap_or(0) + 1);
                    let _ = tx_events.send(StreamFrame::Event { seq, event });
                }
                (resp, delta)
            }
        };
        // Enqueue while holding the mutex so SQLite deltas follow exact mutation order.
        if !delta.is_empty() {
            writer.enqueue_delta(delta);
        }
        // A commit reply promises that the write reached SQLite.
        if is_commit {
            writer.flush();
        }
        resp
    };
    if let Some(json) = warn_json
        && let Some(err) = writer.last_error()
    {
        attach_persistence_error(&mut resp, json, &err);
    }
    (resp, should_shutdown)
}
