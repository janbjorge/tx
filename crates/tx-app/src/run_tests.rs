use super::*;
use crate::persist::PersistDelta;
use crate::store::EventsAfter;
use crate::test_support::setup;
use crate::workspace::WorkspaceSnapshot;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use tx_domain::protocol::Event;

type Calls = Rc<RefCell<Vec<&'static str>>>;

type Seen = (ViewSpec, Vec<String>, Vec<(String, String)>);

struct FakeStore {
    snapshot: WorkspaceSnapshot,
    calls: Calls,
}

impl Store for FakeStore {
    fn begin(&mut self) -> Result<(), String> {
        self.calls.borrow_mut().push("begin");
        Ok(())
    }
    fn begin_read(&mut self) -> Result<(), String> {
        self.calls.borrow_mut().push("begin_read");
        Ok(())
    }
    fn commit(&mut self) -> Result<(), String> {
        self.calls.borrow_mut().push("commit");
        Ok(())
    }
    fn rollback(&mut self) -> Result<(), String> {
        self.calls.borrow_mut().push("rollback");
        Ok(())
    }
    fn load_snapshot(&self, _log: LogDetail) -> Result<Option<WorkspaceSnapshot>, String> {
        Ok(Some(self.snapshot.clone()))
    }
    fn load_snapshot_of(
        &self,
        _log: LogDetail,
        _paths: &[PathBuf],
    ) -> Result<Option<WorkspaceSnapshot>, String> {
        Ok(Some(self.snapshot.clone()))
    }
    fn dirty_candidates(&self) -> Result<(Vec<PathBuf>, usize), String> {
        Ok((Vec::new(), 0))
    }
    fn load_client_sessions(&self) -> Result<Vec<(String, serde_json::Value)>, String> {
        Ok(Vec::new())
    }
    fn apply(&mut self, _delta: &PersistDelta) -> Result<(), String> {
        self.calls.borrow_mut().push("write");
        Ok(())
    }
    fn append_events(&mut self, _events: &[(u64, Event)]) -> Result<(), String> {
        self.calls.borrow_mut().push("write");
        Ok(())
    }
    fn events_after(&self, _seq: u64) -> Result<EventsAfter, String> {
        Ok(EventsAfter::Gap)
    }
}

struct FakeSandbox {
    calls: Calls,
    seen: RefCell<Option<Seen>>,
    code: i32,
}

impl Sandbox for FakeSandbox {
    fn run(
        &self,
        spec: &ViewSpec,
        cmd: &[String],
        env: &[(String, String)],
    ) -> Result<i32, String> {
        self.calls.borrow_mut().push("sandbox");
        *self.seen.borrow_mut() = Some((spec.clone(), cmd.to_vec(), env.to_vec()));
        Ok(self.code)
    }
}

fn replace_line(path: &str, old: &str, new: &str) -> String {
    format!(
        "replace\n  file\n    | {path}\n  target\n    | line\n  where\n    | {old}\n  with\n    | {new}\nend\n"
    )
}

/// Run `actor` over a workspace where alice and bob staged edits.
fn run_as(actor: &str, program_extra: &[(&str, String)]) -> (Vec<(String, Vec<u8>)>, Calls, i32) {
    let (mut ws, disk) = setup(&[
        ("a.txt", "one\ntwo\n"),
        ("b.txt", "clean\n"),
        ("c.txt", "bob_old\n"),
        ("shared.txt", "s1\ns2\n"),
    ]);
    let mut programs = vec![
        ("alice", replace_line("a.txt", "two", "TWO")),
        ("alice", replace_line("shared.txt", "s1", "S1")),
        (
            "alice",
            "create\n  file\n    | new.txt\n  with\n    | fresh\nend\n".to_string(),
        ),
        ("bob", replace_line("c.txt", "bob_old", "bob_new")),
        ("bob", replace_line("shared.txt", "s2", "S2")),
    ];
    programs.extend(program_extra.iter().map(|(who, text)| (*who, text.clone())));
    for (who, program) in &programs {
        let reply = ws.exec(program, who, "test", false).0;
        assert_eq!(reply.exit_code, 0, "{who}: {}", reply.output);
    }
    let before = disk.lock().unwrap().clone();
    let snapshot = WorkspaceSnapshot {
        next_tx_id: ws.next_tx_id(),
        state_seq: ws.state_seq(),
        buffers: ws.buffers.values().cloned().collect(),
        tx_log: ws.tx_log.clone(),
        reads: Vec::new(),
    };
    let calls: Calls = Rc::default();
    let mut store = FakeStore {
        snapshot,
        calls: Rc::clone(&calls),
    };
    let sandbox = FakeSandbox {
        calls: Rc::clone(&calls),
        seen: RefCell::new(None),
        code: 7,
    };
    let cmd = vec!["cargo".to_string(), "test".to_string()];
    let env = vec![("K".to_string(), "V".to_string())];
    let code = run(ws.into_store(), &mut store, actor, &sandbox, &cmd, &env).unwrap();
    assert_eq!(*disk.lock().unwrap(), before, "disk changed");
    let (spec, seen_cmd, seen_env) = sandbox.seen.take().expect("sandbox ran");
    assert_eq!(seen_cmd, cmd);
    assert_eq!(seen_env, env);
    assert_eq!(spec.hidden(), ["target", ".tx"]);
    let mut files: Vec<(String, Vec<u8>)> = spec
        .files()
        .iter()
        .map(|(path, bytes)| (path.display().to_string(), bytes.clone()))
        .collect();
    files.sort();
    (files, calls, code)
}

fn names(files: &[(String, Vec<u8>)]) -> Vec<&str> {
    files.iter().map(|(path, _)| path.as_str()).collect()
}

fn bytes<'a>(files: &'a [(String, Vec<u8>)], path: &str) -> &'a [u8] {
    &files.iter().find(|(name, _)| name == path).unwrap().1
}

#[test]
fn view_holds_own_staged_files_with_exact_bytes_and_new_files() {
    let (files, _calls, _code) = run_as("alice", &[]);
    assert_eq!(bytes(&files, "a.txt"), b"one\nTWO\n");
    assert_eq!(bytes(&files, "new.txt"), b"fresh\n");
}

#[test]
fn view_leaves_out_clean_buffers_and_other_agents_staged_only_files() {
    let (files, _calls, _code) = run_as("alice", &[]);
    assert_eq!(names(&files), ["a.txt", "new.txt", "shared.txt"]);
}

#[test]
fn view_shows_the_full_buffer_of_a_file_that_two_agents_edited() {
    let (files, _calls, _code) = run_as("alice", &[]);
    assert_eq!(bytes(&files, "shared.txt"), b"S1\nS2\n");
    let (bob, _calls, _code) = run_as("bob", &[]);
    assert_eq!(names(&bob), ["c.txt", "shared.txt"]);
    assert_eq!(bytes(&bob, "shared.txt"), b"S1\nS2\n");
}

#[test]
fn view_of_an_actor_with_no_staged_edit_is_empty() {
    let (files, _calls, _code) = run_as("carol", &[]);
    assert_eq!(names(&files), Vec::<&str>::new());
}

#[test]
fn view_leaves_out_a_staged_file_under_a_hidden_name() {
    let create = "create\n  file\n    | target/out.txt\n  with\n    | x\nend\n".to_string();
    let (files, _calls, _code) = run_as("alice", &[("alice", create)]);
    assert_eq!(names(&files), ["a.txt", "new.txt", "shared.txt"]);
}

#[test]
fn run_ends_the_read_transaction_before_the_sandbox_then_records_the_run() {
    let (_files, calls, code) = run_as("alice", &[]);
    assert_eq!(code, 7);
    let calls = calls.borrow();
    assert_eq!(
        *calls,
        [
            "begin_read",
            "commit",
            "sandbox",
            "begin",
            "write",
            "write",
            "commit"
        ]
    );
}
