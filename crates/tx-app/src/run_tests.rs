use super::*;
use crate::persist::PersistDelta;
use crate::service::{Handled, handle};
use crate::store::{EventsAfter, LogDetail};
use crate::test_support::{Disk, MemStore};
use crate::workspace::WorkspaceSnapshot;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use tx_domain::protocol::{ConflictInfo, FocusInfo, Request};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap()
}

// ---- in-memory store ------------------------------------------------------

#[derive(Clone, Default)]
struct State {
    next_tx_id: u64,
    seq: u64,
    buffers: BTreeMap<PathBuf, Buffer>,
    tx_log: BTreeMap<u64, TxRecord>,
    last_focus: Option<FocusInfo>,
    conflicts: Vec<ConflictInfo>,
    reads: BTreeMap<(String, PathBuf), u64>,
}

impl State {
    fn snapshot(&self, only: Option<&[PathBuf]>) -> Option<WorkspaceSnapshot> {
        if self.next_tx_id == 0 {
            return None;
        }
        let mut buffers = Vec::new();
        for (path, buffer) in &self.buffers {
            if only.is_none_or(|paths| paths.contains(path)) {
                buffers.push(buffer.clone());
            }
        }
        let mut reads = Vec::new();
        for ((actor, path), version) in &self.reads {
            reads.push((actor.clone(), path.clone(), *version));
        }
        Some(WorkspaceSnapshot {
            next_tx_id: self.next_tx_id,
            state_seq: self.seq,
            buffers,
            tx_log: self.tx_log.values().cloned().collect(),
            last_focus: self.last_focus.clone(),
            recent_conflicts: self.conflicts.clone(),
            reads,
        })
    }

    fn apply(&mut self, delta: &PersistDelta) {
        if let Some(next) = delta.next_tx_id {
            self.next_tx_id = next;
        }
        if let Some(seq) = delta.state_seq {
            self.seq = seq;
        }
        if let Some(focus) = &delta.last_focus {
            self.last_focus = Some(focus.clone());
        }
        if let Some(conflicts) = &delta.replace_conflicts {
            self.conflicts = conflicts.clone();
        }
        for (path, buffer) in &delta.upsert_buffers {
            self.buffers.insert(path.clone(), buffer.clone());
        }
        for path in &delta.delete_buffers {
            self.buffers.remove(path);
        }
        for (id, record) in &delta.upsert_tx_log {
            self.tx_log.insert(*id, record.clone());
        }
        for id in &delta.delete_tx_ids {
            self.tx_log.remove(id);
        }
        for (key, version) in &delta.upsert_reads {
            self.reads.insert(key.clone(), *version);
        }
    }
}

/// The shared state of a fake database. One writer at a time, as in SQLite.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    busy: Mutex<bool>,
    idle: Condvar,
}

struct MemoryStore {
    shared: Arc<Shared>,
    working: State,
    writing: bool,
}

impl MemoryStore {
    fn new(shared: &Arc<Shared>) -> Self {
        Self {
            shared: Arc::clone(shared),
            working: State::default(),
            writing: false,
        }
    }

    fn release(&mut self) {
        if self.writing {
            self.writing = false;
            *lock(&self.shared.busy) = false;
            self.shared.idle.notify_all();
        }
    }
}

impl Drop for MemoryStore {
    fn drop(&mut self) {
        self.release();
    }
}

impl Store for MemoryStore {
    fn begin(&mut self) -> Result<(), String> {
        let mut busy = lock(&self.shared.busy);
        while *busy {
            busy = self.shared.idle.wait(busy).unwrap();
        }
        *busy = true;
        drop(busy);
        self.writing = true;
        self.working = lock(&self.shared.state).clone();
        Ok(())
    }

    fn begin_read(&mut self) -> Result<(), String> {
        self.working = lock(&self.shared.state).clone();
        Ok(())
    }

    fn commit(&mut self) -> Result<(), String> {
        if self.writing {
            *lock(&self.shared.state) = self.working.clone();
        }
        self.release();
        Ok(())
    }

    fn rollback(&mut self) -> Result<(), String> {
        self.release();
        Ok(())
    }

    fn load_snapshot(&self, _log: LogDetail) -> Result<Option<WorkspaceSnapshot>, String> {
        Ok(self.working.snapshot(None))
    }

    fn load_snapshot_of(
        &self,
        _log: LogDetail,
        paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>, String> {
        Ok(self.working.snapshot(Some(paths)))
    }

    fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize), String> {
        let mut dirty = Vec::new();
        for (path, buffer) in &self.working.buffers {
            if buffer.is_dirty() || !buffer.history.is_empty() {
                dirty.push(path.clone());
            }
        }
        Ok((dirty, self.working.buffers.len()))
    }

    fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>, String> {
        Ok(Vec::new())
    }

    fn apply(&mut self, delta: &PersistDelta) -> Result<(), String> {
        self.working.apply(delta);
        Ok(())
    }

    fn append_events(&mut self, _events: &[(u64, Event)]) -> Result<(), String> {
        Ok(())
    }

    fn events_after(&self, _seq: u64) -> Result<EventsAfter, String> {
        Ok(EventsAfter::Events(Vec::new()))
    }
}

// ---- fake host ------------------------------------------------------------

#[derive(Default)]
struct AgentView {
    layer: Files,
    manifest: Option<Manifest>,
    written: BTreeMap<PathBuf, Change>,
}

/// What the next command of an agent does.
struct Scripted {
    outcome: RunOutcome,
    writes: Vec<(&'static str, Change)>,
}

#[derive(Default)]
struct LockTable {
    held: Mutex<BTreeSet<String>>,
    freed: Condvar,
}

struct Held {
    table: Arc<LockTable>,
    agent: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        lock(&self.table.held).remove(&self.agent);
        self.table.freed.notify_all();
    }
}

/// Lets two commands wait for each other, with a time limit.
struct Meeting {
    arrived: Mutex<usize>,
    changed: Condvar,
    need: usize,
}

impl Meeting {
    fn arrive(&self) -> bool {
        let mut arrived = lock(&self.arrived);
        *arrived += 1;
        self.changed.notify_all();
        let (_guard, result) = self
            .changed
            .wait_timeout_while(arrived, Duration::from_secs(5), |count| *count < self.need)
            .unwrap();
        !result.timed_out()
    }
}

struct FakeHost {
    views: Mutex<BTreeMap<String, AgentView>>,
    scripts: Mutex<BTreeMap<String, VecDeque<Scripted>>>,
    locks: Arc<LockTable>,
    step: AtomicUsize,
    fail_at: AtomicUsize,
    ops_applied: AtomicUsize,
    runs: AtomicUsize,
    seen: Mutex<Vec<(String, Files)>>,
    during_run: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    log: Mutex<Vec<String>>,
    pause: Duration,
    meeting: Mutex<Option<Arc<Meeting>>>,
    met: Mutex<Vec<bool>>,
}

impl FakeHost {
    fn new() -> Self {
        Self {
            views: Mutex::default(),
            scripts: Mutex::default(),
            locks: Arc::default(),
            step: AtomicUsize::new(0),
            fail_at: AtomicUsize::new(usize::MAX),
            ops_applied: AtomicUsize::new(0),
            runs: AtomicUsize::new(0),
            seen: Mutex::default(),
            during_run: Mutex::default(),
            log: Mutex::default(),
            pause: Duration::ZERO,
            meeting: Mutex::default(),
            met: Mutex::default(),
        }
    }

    /// Make step `index` fail, counting from now. Each call of a mutating
    /// method is one step, and so is each op of `apply`.
    fn fail_at_step(&self, index: usize) {
        self.step.store(0, Ordering::SeqCst);
        self.fail_at.store(index, Ordering::SeqCst);
    }

    fn heal(&self) -> usize {
        self.fail_at.store(usize::MAX, Ordering::SeqCst);
        self.step.swap(0, Ordering::SeqCst)
    }

    fn tick(&self, what: &str) -> Result<(), String> {
        let step = self.step.fetch_add(1, Ordering::SeqCst);
        if step == self.fail_at.load(Ordering::SeqCst) {
            return Err(format!("crash at step {step}: {what}"));
        }
        Ok(())
    }

    fn script(&self, agent: &str, outcome: RunOutcome, writes: Vec<(&'static str, Change)>) {
        lock(&self.scripts)
            .entry(agent.to_string())
            .or_default()
            .push_back(Scripted { outcome, writes });
    }

    fn layer(&self, agent: &str) -> Files {
        lock(&self.views)
            .entry(agent.to_string())
            .or_default()
            .layer
            .clone()
    }

    fn written(&self, agent: &str) -> BTreeMap<PathBuf, Change> {
        lock(&self.views)
            .entry(agent.to_string())
            .or_default()
            .written
            .clone()
    }

    fn manifest(&self, agent: &str) -> Option<Manifest> {
        lock(&self.views)
            .entry(agent.to_string())
            .or_default()
            .manifest
            .clone()
    }
}

impl ViewHost for FakeHost {
    type Guard = Held;

    fn lock(&self, agent: &str) -> Result<Held, String> {
        let mut held = lock(&self.locks.held);
        while held.contains(agent) {
            held = self.locks.freed.wait(held).unwrap();
        }
        held.insert(agent.to_string());
        Ok(Held {
            table: Arc::clone(&self.locks),
            agent: agent.to_string(),
        })
    }

    fn read_manifest(&self, agent: &str) -> Result<Option<Manifest>, String> {
        Ok(self.manifest(agent))
    }

    fn reset_layer(&self, agent: &str) -> Result<(), String> {
        self.tick("reset_layer")?;
        lock(&self.views)
            .entry(agent.to_string())
            .or_default()
            .layer
            .clear();
        Ok(())
    }

    fn remove_manifest(&self, agent: &str) -> Result<(), String> {
        self.tick("remove_manifest")?;
        lock(&self.views)
            .entry(agent.to_string())
            .or_default()
            .manifest = None;
        Ok(())
    }

    fn apply(&self, agent: &str, ops: &[LayerOp]) -> Result<(), String> {
        for op in ops {
            self.tick("apply")?;
            self.ops_applied.fetch_add(1, Ordering::SeqCst);
            let mut views = lock(&self.views);
            let layer = &mut views.entry(agent.to_string()).or_default().layer;
            match op {
                LayerOp::Write { path, content } => {
                    layer.insert(path.clone(), content.clone());
                }
                LayerOp::Remove { path } => {
                    layer.remove(path);
                }
            }
        }
        Ok(())
    }

    fn write_manifest(&self, agent: &str, manifest: &Manifest) -> Result<(), String> {
        self.tick("write_manifest")?;
        lock(&self.views)
            .entry(agent.to_string())
            .or_default()
            .manifest = Some(manifest.clone());
        Ok(())
    }

    fn run(&self, agent: &str, _command: &Command) -> Result<RunOutcome, String> {
        self.tick("run")?;
        self.runs.fetch_add(1, Ordering::SeqCst);
        lock(&self.log).push(format!("start {agent}"));
        lock(&self.seen).push((agent.to_string(), self.layer(agent)));
        let meeting = lock(&self.meeting).clone();
        if let Some(meeting) = meeting {
            let met = meeting.arrive();
            lock(&self.met).push(met);
        }
        std::thread::sleep(self.pause);
        let hook = lock(&self.during_run).take();
        if let Some(hook) = hook {
            hook();
        }
        let script = lock(&self.scripts)
            .get_mut(agent)
            .and_then(VecDeque::pop_front)
            .unwrap_or(Scripted {
                outcome: RunOutcome::Exited(0),
                writes: Vec::new(),
            });
        let mut views = lock(&self.views);
        let written = &mut views.entry(agent.to_string()).or_default().written;
        for (path, change) in script.writes {
            written.insert(PathBuf::from(path), change);
        }
        drop(views);
        lock(&self.log).push(format!("end {agent}"));
        Ok(script.outcome)
    }

    fn changes(&self, agent: &str) -> Result<BTreeMap<PathBuf, Change>, String> {
        self.tick("changes")?;
        Ok(self.written(agent))
    }

    fn clear(&self, agent: &str, paths: &BTreeSet<PathBuf>) -> Result<(), String> {
        self.tick("clear")?;
        let mut views = lock(&self.views);
        let written = &mut views.entry(agent.to_string()).or_default().written;
        for path in paths {
            written.remove(path);
        }
        Ok(())
    }
}

struct FakeTracked(BTreeSet<PathBuf>);

impl Tracked for FakeTracked {
    fn tracked(&self) -> Result<BTreeSet<PathBuf>, String> {
        Ok(self.0.clone())
    }
}

// ---- fixture --------------------------------------------------------------

const TEXT: &str = "one\ntwo\nthree\nfour\nfive\n";
const WRITE_BACK: &str = "tx run write-back";

struct Fixture {
    disk: Disk,
    shared: Arc<Shared>,
    host: FakeHost,
    tracked: FakeTracked,
}

fn command() -> Command {
    Command {
        program: "build".into(),
        args: vec!["--all".into()],
    }
}

fn change(text: &str) -> Change {
    Change::Written(text.as_bytes().to_vec())
}

fn replace_program(path: &str, from: &str, to: &str) -> String {
    format!(
        "replace\n  file\n    | {path}\n  target\n    | line\n  where\n    | {from}\n  with\n    | {to}\nend\n"
    )
}

/// Stage one edit by `actor` in the shared store, as `tx exec` does.
fn stage(shared: &Arc<Shared>, disk: &Disk, actor: &str, program: String) -> Handled {
    let files = MemStore {
        files: Arc::clone(disk),
    };
    let mut store = MemoryStore::new(shared);
    let request = Request::Exec {
        program,
        actor: actor.into(),
        intent: "test".into(),
        diff: false,
    };
    let handled = handle(files, &mut store, request).unwrap();
    assert_eq!(handled.response.exit_code, 0, "{}", handled.response.output);
    handled
}

impl Fixture {
    fn new(entries: &[(&str, &str)]) -> Self {
        let mut map = BTreeMap::new();
        let mut tracked = BTreeSet::new();
        for (path, content) in entries {
            map.insert(PathBuf::from(path), content.as_bytes().to_vec());
            tracked.insert(PathBuf::from(path));
        }
        Self {
            disk: Arc::new(Mutex::new(map)),
            shared: Arc::default(),
            host: FakeHost::new(),
            tracked: FakeTracked(tracked),
        }
    }

    fn edit(&self, actor: &str, path: &str, from: &str, to: &str) {
        stage(
            &self.shared,
            &self.disk,
            actor,
            replace_program(path, from, to),
        );
    }

    fn run(&self, agent: &str) -> RunReport {
        let disk = Arc::clone(&self.disk);
        let files = move || MemStore {
            files: Arc::clone(&disk),
        };
        let mut store = MemoryStore::new(&self.shared);
        let command = command();
        let job = Job {
            agent,
            command: &command,
        };
        run(files, &mut store, &self.host, &self.tracked, &job)
    }

    /// The layer that the staged state wants for `agent` now.
    fn wanted(&self, agent: &str) -> Files {
        let disk = Arc::clone(&self.disk);
        let files = MemStore { files: disk };
        let mut store = MemoryStore::new(&self.shared);
        let view = transact(files, &mut store, None, false, |workspace| {
            Ok((build_view(workspace, agent)?, Vec::new()))
        });
        view.unwrap().layer
    }

    fn buffer(&self, path: &str) -> Vec<String> {
        lock(&self.shared.state).buffers[Path::new(path)]
            .lines
            .clone()
    }

    fn txs(&self) -> Vec<TxRecord> {
        lock(&self.shared.state).tx_log.values().cloned().collect()
    }

    fn write_backs(&self) -> Vec<TxRecord> {
        let mut found = Vec::new();
        for record in self.txs() {
            if record.intent == WRITE_BACK && record.status == TxStatus::Staged {
                found.push(record);
            }
        }
        found
    }
}

fn files_of(entries: &[(&str, &str)]) -> Files {
    let mut files = Files::new();
    for (path, content) in entries {
        files.insert(PathBuf::from(path), content.as_bytes().to_vec());
    }
    files
}

fn lines_of(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in text.split_whitespace() {
        lines.push(line.to_string());
    }
    lines
}

fn path_set(names: &[&str]) -> BTreeSet<PathBuf> {
    let mut set = BTreeSet::new();
    for name in names {
        set.insert(PathBuf::from(name));
    }
    set
}

// ---- view content ---------------------------------------------------------

#[test]
fn view_holds_only_the_edits_of_the_agent() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("b.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.edit("bob", "a.txt", "five", "FIVE");
    fixture.edit("bob", "b.txt", "two", "TWO");
    let alice = fixture.run("alice");
    assert_eq!(alice.error, None);
    let (_, seen) = lock(&fixture.host.seen)[0].clone();
    // Alice sees her edit, not the edit of bob, and no file without her edits.
    assert_eq!(
        seen,
        files_of(&[("a.txt", "ONE\ntwo\nthree\nfour\nfive\n")])
    );
    assert_eq!(fixture.run("bob").error, None);
    let (_, seen) = lock(&fixture.host.seen)[1].clone();
    let both = files_of(&[
        ("a.txt", "one\ntwo\nthree\nfour\nFIVE\n"),
        ("b.txt", "one\nTWO\nthree\nfour\nfive\n"),
    ]);
    assert_eq!(seen, both);
}

#[test]
fn view_of_an_agent_without_staged_edits_is_empty() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("bob", "a.txt", "one", "ONE");
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.layer("alice"), Files::new());
}

fn peek(fixture: &Fixture, actor: &str, path: &str) {
    let files = MemStore {
        files: Arc::clone(&fixture.disk),
    };
    let mut store = MemoryStore::new(&fixture.shared);
    let request = Request::Peek {
        path: path.into(),
        start: None,
        end: None,
        block: None,
        actor: actor.into(),
    };
    handle(files, &mut store, request).unwrap();
}

/// Bob edits a line that alice inserted. Alice can unwind bob, but bob
/// cannot unwind alice and keep a line that depends on her insert.
#[test]
fn overlapping_edits_of_another_agent_refuse_the_run_and_name_it() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    let insert = "insert\n  file\n    | a.txt\n  place\n    | after line\n  where\n    | two\n  with\n    | extra\nend\n";
    stage(&fixture.shared, &fixture.disk, "alice", insert.into());
    peek(&fixture, "bob", "a.txt");
    fixture.edit("bob", "a.txt", "extra", "EXTRA");
    let report = fixture.run("bob");
    let message = report.error.clone().unwrap();
    assert!(message.contains("alice"), "{message}");
    assert!(message.contains("a.txt"), "{message}");
    assert!(!message.contains("bob,"), "{message}");
    assert_eq!(report.outcome, None);
    assert_eq!(report.exit_code(), 125);
    assert_eq!(fixture.host.runs.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.host.layer("bob"), Files::new());
    // Alice can still run: she unwinds the edit of bob without trouble.
    assert_eq!(fixture.run("alice").error, None);
    let expected = files_of(&[("a.txt", "one\ntwo\nextra\nthree\nfour\nfive\n")]);
    assert_eq!(fixture.host.layer("alice"), expected);
}

#[test]
fn edits_that_do_not_overlap_do_not_refuse_the_run() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "two", "TWO");
    fixture.edit("bob", "a.txt", "four", "FOUR");
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.run("bob").error, None);
}

// ---- sync -----------------------------------------------------------------

#[test]
fn first_run_writes_the_layer_and_a_second_run_applies_nothing() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.ops_applied.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.host.layer("alice"), fixture.wanted("alice"));
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.ops_applied.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.host.runs.load(Ordering::SeqCst), 2);
}

#[test]
fn a_changed_staged_file_is_the_only_op_of_the_next_run() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("b.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.edit("alice", "b.txt", "one", "ONE");
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.ops_applied.load(Ordering::SeqCst), 2);
    fixture.edit("alice", "b.txt", "five", "FIVE");
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.ops_applied.load(Ordering::SeqCst), 3);
    assert_eq!(fixture.host.layer("alice"), fixture.wanted("alice"));
}

#[test]
fn a_broken_manifest_resets_the_layer_before_the_plan() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    assert_eq!(fixture.run("alice").error, None);
    let mut views = lock(&fixture.host.views);
    let view = views.get_mut("alice").unwrap();
    view.manifest = None;
    view.layer.insert(PathBuf::from("junk.txt"), b"x".to_vec());
    drop(views);
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.layer("alice"), fixture.wanted("alice"));
}

// ---- crash safety ---------------------------------------------------------

const DONE: &str = "ONE\ntwo\nTHREE\nfour\nfive\n";

fn crash_fixture() -> Fixture {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("c.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.edit("alice", "c.txt", "one", "ONE");
    for _ in 0..3 {
        fixture.host.script(
            "alice",
            RunOutcome::Exited(0),
            vec![("a.txt", change(DONE))],
        );
    }
    fixture
}

#[test]
fn a_crash_at_any_step_of_phase_two_recovers_on_the_next_run() {
    let probe = crash_fixture();
    assert_eq!(probe.run("alice").error, None);
    let steps = probe.host.heal();
    assert!(
        steps >= 8,
        "reset, remove, two ops, write, run, changes, clear"
    );
    for step in 0..steps {
        let fixture = crash_fixture();
        fixture.host.fail_at_step(step);
        let crashed = fixture.run("alice");
        assert!(crashed.error.is_some(), "step {step} did not fail");
        assert_eq!(crashed.exit_code(), 125, "step {step}");
        fixture.host.heal();
        let wanted = fixture.wanted("alice");
        let healthy = fixture.run("alice");
        assert_eq!(healthy.error, None, "step {step}");
        assert_eq!(fixture.host.layer("alice"), wanted, "step {step}");
        assert_eq!(fixture.write_backs().len(), 1, "step {step}");
        assert_eq!(fixture.buffer("a.txt"), lines_of(DONE), "step {step}");
        assert_eq!(
            fixture.host.written("alice"),
            BTreeMap::new(),
            "step {step}"
        );
        // The next run shows the staged result, with nothing left to do.
        assert_eq!(fixture.run("alice").error, None, "step {step}");
        let expected = fixture.wanted("alice");
        assert_eq!(fixture.host.layer("alice"), expected, "step {step}");
        assert_eq!(expected[Path::new("a.txt")], DONE.as_bytes(), "step {step}");
        assert_eq!(fixture.write_backs().len(), 1, "step {step}");
    }
}

fn undo(fixture: &Fixture, tx_id: u64) {
    let files = MemStore {
        files: Arc::clone(&fixture.disk),
    };
    let mut store = MemoryStore::new(&fixture.shared);
    let request = Request::Undo {
        tx_id: Some(tx_id),
        actor: "alice".into(),
    };
    let handled = handle(files, &mut store, request).unwrap();
    assert_eq!(handled.response.exit_code, 0, "{}", handled.response.output);
}

/// A crash after a partial apply must not leave a manifest that says the
/// layer is current. Here the old manifest equals the wanted one again after
/// an undo, so a kept manifest would hide the half-written layer.
#[test]
fn regression_partial_apply_then_undo_then_rerun_restores_the_layer() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("c.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    assert_eq!(fixture.run("alice").error, None);
    let old_manifest = fixture.host.manifest("alice").unwrap();
    fixture.edit("alice", "a.txt", "five", "FIVE");
    fixture.edit("alice", "c.txt", "one", "ONE");
    let newest = fixture.txs().last().unwrap().id;
    // Steps: remove_manifest, write a.txt, write c.txt (crash).
    fixture.host.fail_at_step(2);
    assert!(fixture.run("alice").error.is_some());
    fixture.host.heal();
    assert_eq!(fixture.host.manifest("alice"), None);
    assert!(fixture.host.layer("alice").contains_key(Path::new("a.txt")));
    undo(&fixture, newest);
    undo(&fixture, newest - 1);
    let wanted = fixture.wanted("alice");
    assert_eq!(
        Manifest::of(&wanted),
        old_manifest,
        "the old manifest would match"
    );
    assert_eq!(fixture.run("alice").error, None);
    assert_eq!(fixture.host.layer("alice"), wanted);
    assert_eq!(wanted.len(), 1);
}

// ---- write-back -----------------------------------------------------------

#[test]
fn tracked_text_is_staged_as_the_agent_with_a_minimal_hunk() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.host.script(
        "alice",
        RunOutcome::Exited(0),
        vec![("a.txt", change(DONE))],
    );
    let report = fixture.run("alice");
    assert_eq!(report.error, None);
    assert_eq!(report.staged, path_set(&["a.txt"]));
    assert!(report.skipped.is_empty());
    let staged = fixture.write_backs();
    assert_eq!(staged.len(), 1);
    assert_eq!(staged[0].actor, "alice");
    assert_eq!((staged[0].added, staged[0].removed), (1, 1));
    assert_eq!(fixture.buffer("a.txt"), lines_of(DONE));
    assert_eq!(fixture.host.written("alice"), BTreeMap::new());
}

#[test]
fn untracked_paths_are_never_staged() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    let output = vec![("target/out.o", change("object"))];
    fixture.host.script("alice", RunOutcome::Exited(0), output);
    let report = fixture.run("alice");
    assert_eq!(report.error, None);
    assert!(report.staged.is_empty());
    assert!(fixture.write_backs().is_empty());
    assert!(
        fixture
            .host
            .written("alice")
            .contains_key(Path::new("target/out.o"))
    );
}

#[test]
fn binary_and_unformatted_text_is_skipped_and_stays_in_the_write_layer() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("b.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    let writes = vec![
        ("a.txt", Change::Written(vec![0xff, 0xfe, 0x00])),
        ("b.txt", change("one\ntwo")),
    ];
    fixture.host.script("alice", RunOutcome::Exited(0), writes);
    let report = fixture.run("alice");
    assert_eq!(report.error, None);
    assert!(report.staged.is_empty());
    let mut skipped = BTreeMap::new();
    skipped.insert(PathBuf::from("a.txt"), SkipReason::NotText);
    skipped.insert(PathBuf::from("b.txt"), SkipReason::NotText);
    assert_eq!(report.skipped, skipped);
    assert!(fixture.write_backs().is_empty());
    assert_eq!(fixture.host.written("alice").len(), 2);
}

#[test]
fn removed_and_symlinked_tracked_files_are_skipped() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("b.txt", TEXT)]);
    let writes = vec![("a.txt", Change::Removed), ("b.txt", Change::Symlink)];
    fixture.host.script("alice", RunOutcome::Exited(0), writes);
    let report = fixture.run("alice");
    assert_eq!(report.skipped[Path::new("a.txt")], SkipReason::Removed);
    assert_eq!(report.skipped[Path::new("b.txt")], SkipReason::Symlink);
    assert!(fixture.txs().is_empty());
}

#[test]
fn write_back_runs_after_a_failed_command() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.host.script(
        "alice",
        RunOutcome::Exited(3),
        vec![("a.txt", change(DONE))],
    );
    let report = fixture.run("alice");
    assert_eq!(report.outcome, Some(RunOutcome::Exited(3)));
    assert_eq!(report.exit_code(), 3);
    assert_eq!(report.staged, path_set(&["a.txt"]));
    assert_eq!(fixture.buffer("a.txt"), lines_of(DONE));
}

#[test]
fn a_file_without_staged_edits_of_the_agent_is_staged_from_disk() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("c.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.edit("bob", "c.txt", "five", "FIVE");
    let output = vec![("c.txt", change("one\ntwo\nTHREE\nfour\nfive\n"))];
    fixture.host.script("alice", RunOutcome::Exited(0), output);
    let report = fixture.run("alice");
    assert_eq!(report.error, None);
    assert_eq!(report.staged, path_set(&["c.txt"]));
    assert_eq!(fixture.buffer("c.txt"), lines_of("one two THREE four FIVE"));
}

#[test]
fn an_edit_of_another_agent_above_does_not_move_the_write_back() {
    for alice_first in [true, false] {
        let fixture = Fixture::new(&[("a.txt", TEXT)]);
        let top = "insert\n  file\n    | a.txt\n  place\n    | before line\n  where\n    | one\n  with\n    | zero\nend\n";
        if alice_first {
            fixture.edit("alice", "a.txt", "five", "FIVE");
            stage(&fixture.shared, &fixture.disk, "bob", top.into());
        } else {
            stage(&fixture.shared, &fixture.disk, "bob", top.into());
            fixture.edit("alice", "a.txt", "five", "FIVE");
        }
        let output = vec![("a.txt", change("one\ntwo\nTHREE\nfour\nFIVE\n"))];
        fixture.host.script("alice", RunOutcome::Exited(0), output);
        let report = fixture.run("alice");
        assert_eq!(report.error, None, "alice first: {alice_first}");
        let expected = lines_of("zero one two THREE four FIVE");
        assert_eq!(
            fixture.buffer("a.txt"),
            expected,
            "alice first: {alice_first}"
        );
    }
}

fn bob_edits_during_the_run(fixture: &Fixture, from: &'static str, to: &'static str) {
    let shared = Arc::clone(&fixture.shared);
    let disk = Arc::clone(&fixture.disk);
    *lock(&fixture.host.during_run) = Some(Box::new(move || {
        stage(&shared, &disk, "bob", replace_program("a.txt", from, to));
    }));
}

#[test]
fn an_edit_made_meanwhile_on_other_lines_rebases_the_write_back() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    bob_edits_during_the_run(&fixture, "two", "deux");
    let output = vec![("a.txt", change("ONE\ntwo\nthree\nFOUR\nfive\n"))];
    fixture.host.script("alice", RunOutcome::Exited(0), output);
    let report = fixture.run("alice");
    assert_eq!(report.error, None);
    assert_eq!(
        fixture.buffer("a.txt"),
        lines_of("ONE deux three FOUR five")
    );
}

#[test]
fn a_conflict_with_an_edit_made_meanwhile_stages_nothing() {
    let fixture = Fixture::new(&[("a.txt", TEXT), ("c.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    bob_edits_during_the_run(&fixture, "four", "quatre");
    let writes = vec![
        ("a.txt", change("ONE\ntwo\nthree\nFOUR\nfive\n")),
        ("c.txt", change("one\ntwo\nthree\nfour\nFIVE\n")),
    ];
    fixture.host.script("alice", RunOutcome::Exited(0), writes);
    let report = fixture.run("alice");
    let message = report.error.clone().unwrap();
    assert!(message.starts_with("write-back failed"), "{message}");
    assert_eq!(report.outcome, Some(RunOutcome::Exited(0)));
    assert_eq!(report.exit_code(), 125);
    assert!(report.staged.is_empty());
    assert!(fixture.write_backs().is_empty());
    // The second file did not stage either, and both stay in the write layer.
    assert!(
        !fixture
            .shared
            .state
            .lock()
            .unwrap()
            .buffers
            .contains_key(Path::new("c.txt"))
    );
    assert_eq!(fixture.host.written("alice").len(), 2);
    assert_eq!(
        fixture.buffer("a.txt"),
        lines_of("ONE two three quatre five")
    );
}

#[test]
fn a_crash_between_staging_and_clear_only_clears_on_the_next_run() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.edit("alice", "a.txt", "one", "ONE");
    assert_eq!(fixture.run("alice").error, None);
    fixture.host.script(
        "alice",
        RunOutcome::Exited(0),
        vec![("a.txt", change(DONE))],
    );
    // Steps: run, changes, clear (crash).
    fixture.host.fail_at_step(2);
    let crashed = fixture.run("alice");
    assert!(crashed.error.unwrap().contains("clear"));
    fixture.host.heal();
    assert_eq!(fixture.write_backs().len(), 1);
    assert_eq!(fixture.host.written("alice").len(), 1);
    let healed = fixture.run("alice");
    assert_eq!(healed.error, None);
    assert!(healed.staged.is_empty(), "the content was staged already");
    assert_eq!(fixture.write_backs().len(), 1);
    assert_eq!(fixture.host.written("alice"), BTreeMap::new());
    assert_eq!(fixture.buffer("a.txt"), lines_of(DONE));
}

// ---- concurrency ----------------------------------------------------------

#[test]
fn two_agents_run_at_the_same_time_with_independent_layers() {
    let mut fixture = Fixture::new(&[("a.txt", TEXT), ("b.txt", TEXT)]);
    fixture.host.pause = Duration::from_millis(20);
    *lock(&fixture.host.meeting) = Some(Arc::new(Meeting {
        arrived: Mutex::new(0),
        changed: Condvar::new(),
        need: 2,
    }));
    fixture.edit("alice", "a.txt", "one", "ONE");
    fixture.edit("bob", "b.txt", "one", "UNO");
    let alice = vec![("a.txt", change("ONE\ntwo\nthree\nfour\nFIVE\n"))];
    let bob = vec![("b.txt", change("UNO\nTWO\nthree\nfour\nfive\n"))];
    fixture.host.script("alice", RunOutcome::Exited(0), alice);
    fixture.host.script("bob", RunOutcome::Exited(0), bob);
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| fixture.run("alice"));
        let second = scope.spawn(|| fixture.run("bob"));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(first.error, None);
    assert_eq!(second.error, None);
    assert_eq!(
        *lock(&fixture.host.met),
        vec![true, true],
        "the runs overlapped"
    );
    assert_eq!(fixture.buffer("a.txt"), lines_of("ONE two three four FIVE"));
    assert_eq!(fixture.buffer("b.txt"), lines_of("UNO TWO three four five"));
    let seen = lock(&fixture.host.seen).clone();
    for (agent, layer) in seen {
        let own = if agent == "alice" { "a.txt" } else { "b.txt" };
        let names: Vec<&PathBuf> = layer.keys().collect();
        assert_eq!(names, vec![&PathBuf::from(own)], "{agent}");
    }
}

#[test]
fn the_same_agent_twice_runs_one_command_at_a_time() {
    let mut fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture.host.pause = Duration::from_millis(30);
    fixture.edit("alice", "a.txt", "one", "ONE");
    std::thread::scope(|scope| {
        let first = scope.spawn(|| fixture.run("alice"));
        let second = scope.spawn(|| fixture.run("alice"));
        assert_eq!(first.join().unwrap().error, None);
        assert_eq!(second.join().unwrap().error, None);
    });
    let expected = ["start alice", "end alice", "start alice", "end alice"];
    assert_eq!(*lock(&fixture.host.log), expected);
}

// ---- exit codes -----------------------------------------------------------

#[test]
fn exit_codes_follow_the_unix_wrapper_conventions() {
    assert_eq!(exit_code(Some(RunOutcome::Exited(0)), false), 0);
    assert_eq!(exit_code(Some(RunOutcome::Exited(3)), false), 3);
    assert_eq!(exit_code(Some(RunOutcome::Signaled(2)), false), 130);
    assert_eq!(exit_code(Some(RunOutcome::Signaled(9)), false), 137);
    assert_eq!(exit_code(Some(RunOutcome::NotFound), false), 127);
    assert_eq!(exit_code(Some(RunOutcome::NotExecutable), false), 126);
    assert_eq!(exit_code(None, false), 125);
}

#[test]
fn a_failure_of_tx_gives_125_whatever_the_command_did() {
    let outcomes = [
        Some(RunOutcome::Exited(0)),
        Some(RunOutcome::Exited(3)),
        Some(RunOutcome::Signaled(9)),
        Some(RunOutcome::NotFound),
        Some(RunOutcome::NotExecutable),
        None,
    ];
    for outcome in outcomes {
        assert_eq!(exit_code(outcome, true), 125, "{outcome:?}");
    }
}

#[test]
fn a_report_gives_the_exit_code_and_the_signal_of_the_command() {
    let cases = [
        (RunOutcome::Exited(7), 7, None),
        (RunOutcome::Signaled(2), 130, Some(2)),
        (RunOutcome::NotFound, 127, None),
        (RunOutcome::NotExecutable, 126, None),
    ];
    for (outcome, code, signal) in cases {
        let fixture = Fixture::new(&[("a.txt", TEXT)]);
        fixture.host.script("alice", outcome, Vec::new());
        let report = fixture.run("alice");
        assert_eq!(report.outcome, Some(outcome));
        assert_eq!(report.exit_code(), code);
        assert_eq!(report.signal(), signal);
    }
}

#[test]
fn a_failure_before_the_command_starts_gives_125_and_no_signal() {
    let fixture = Fixture::new(&[("a.txt", TEXT)]);
    fixture
        .host
        .script("alice", RunOutcome::Signaled(9), Vec::new());
    fixture.host.fail_at_step(0);
    let report = fixture.run("alice");
    assert_eq!(report.exit_code(), 125);
    assert_eq!(report.signal(), None);
    assert_eq!(report.outcome, None);
    assert!(report.error.unwrap().contains("cannot sync the view"));
}

#[test]
fn outcomes_read_well_on_stderr() {
    assert_eq!(
        RunOutcome::Exited(3).to_string(),
        "the command exited with 3"
    );
    assert_eq!(
        RunOutcome::Signaled(9).to_string(),
        "a signal stopped the command: 9"
    );
    assert_eq!(
        RunOutcome::NotFound.to_string(),
        "the command was not found"
    );
    assert_eq!(
        RunOutcome::NotExecutable.to_string(),
        "the command cannot run"
    );
}
