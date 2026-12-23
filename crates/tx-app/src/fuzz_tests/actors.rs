//! Sequences of exec, peek, undo, commit, reload and restore by two actors on
//! one shared file, run as a state machine against a model that is written from
//! the rules in docs/exec.md and ADR-0003 and ADR-0005.
//!
//! The model (`Model`) knows only lines, ids and who touched which line. Every
//! line starts with a token that is unique for the whole run (`u0007.`), so an
//! edit names its lines by token and finds them wherever other edits moved them.
//! The rules it holds:
//!
//! - disk bytes change only at a commit, and then equal the staged bytes;
//! - an edit that quotes a line that no longer exists stages nothing (exit 3),
//!   as does `old` of several lines that are no longer next to each other;
//! - quoted lines need no other check: they match the file as it is now;
//! - a `start`/`end` span is refused (exit 4) when another actor changed its
//!   lines after the last read of the actor;
//! - undo reverts the newest staged tx of its own actor, and refuses when a newer
//!   staged tx is in the file; the model has one file, so that is any newer tx;
//! - commit writes the whole file, and refuses it when another actor has staged
//!   edits in it, unless `--all`;
//! - reload discards the staged edits.

use super::{PATH, arg, join_lines, printed};
use crate::test_support::{Disk, MemStore, setup, text};
use crate::workspace::{TxStatus, Workspace, WorkspaceSnapshot};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use proptest_state_machine::{ReferenceStateMachine, StateMachineTest};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use tx_lang::Verb as CallVerb;

// ---- the steps ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Actor {
    First,
    Second,
}

impl Actor {
    fn name(self) -> &'static str {
        match self {
            Actor::First => "first",
            Actor::Second => "second",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Verb {
    Replace,
    Delete,
    Insert,
}

/// Raw choices behind one edit. They become an edit only against the model
/// state, so shrinking a sequence never leaves a step that cannot run.
#[derive(Clone, Debug)]
struct Seed {
    verb: Verb,
    pick: usize,
    extra: usize,
    side: usize,
    with: Vec<Vec<String>>,
    older: usize,
    span: bool,
}

#[derive(Clone, Debug)]
enum Step {
    Exec(Actor, Seed),
    Peek(Actor),
    Undo(Actor),
    /// `None` is `--all`.
    Commit(Option<Actor>),
    Reload,
    Restore,
}

// ---- the edits ------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Target {
    /// Spelled `old`: lines that are next to each other at the read.
    Old(Vec<usize>),
    /// Spelled `start` and `end`, which quote the first and the last line.
    Span(usize, usize),
}

#[derive(Clone, Debug)]
enum Place {
    Before(usize),
    After(usize),
    Top,
    Bottom,
}

#[derive(Clone, Debug)]
enum Action {
    Replace { target: Target, with: Vec<String> },
    Delete { target: Target },
    Insert { place: Place, with: Vec<String> },
}

fn token(id: usize) -> String {
    format!("u{id:04}.")
}

fn id_of(line: &str) -> usize {
    line[1..5].parse().expect("every line starts with a token")
}

impl Target {
    /// The lines that the program quotes.
    fn quoted(&self) -> Vec<usize> {
        match self {
            Target::Old(ids) => ids.clone(),
            Target::Span(first, last) => vec![*first, *last],
        }
    }
}

impl Action {
    /// The lines that the call quotes.
    fn quoted(&self) -> Vec<usize> {
        match self {
            Action::Replace { target, .. } | Action::Delete { target } => target.quoted(),
            Action::Insert {
                place: Place::Before(id) | Place::After(id),
                ..
            } => vec![*id],
            Action::Insert { .. } => Vec::new(),
        }
    }

    fn is_span(&self) -> bool {
        matches!(
            self,
            Action::Replace {
                target: Target::Span(..),
                ..
            } | Action::Delete {
                target: Target::Span(..)
            }
        )
    }
}

// ---- the notation ---------------------------------------------------------------

/// The text of a line never changes, so the model finds it by its token.
fn render(action: &Action, text_of: &BTreeMap<usize, String>) -> String {
    let file = arg(PATH.to_string());
    let lines = |ids: &[usize]| arg(ids.iter().map(|id| text_of[id].clone()).collect());
    let target = |target: &Target| match target {
        Target::Old(ids) => tx_lang::Target::Old(lines(ids)),
        Target::Span(first, last) => tx_lang::Target::Span {
            start: lines(&[*first]),
            end: lines(&[*last]),
        },
    };
    let verb = match action {
        Action::Replace { target: cut, with } => CallVerb::Replace {
            file,
            target: target(cut),
            new: arg(with.clone()),
        },
        Action::Delete { target: cut } => CallVerb::Delete {
            file,
            target: target(cut),
        },
        Action::Insert { place, with } => CallVerb::Insert {
            file,
            place: match place {
                Place::Before(id) => tx_lang::Place::Before(lines(&[*id])),
                Place::After(id) => tx_lang::Place::After(lines(&[*id])),
                Place::Top => tx_lang::Place::Top,
                Place::Bottom => tx_lang::Place::Bottom,
            },
            new: arg(with.clone()),
        },
    };
    printed(vec![verb])
}

// ---- the model ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Staged,
    /// The quoted lines are not there.
    Missing,
    /// The lines are there but another edit touched them since the read.
    Conflict,
}

/// What the last step must have done; the system under test is held to it.
#[derive(Clone, Debug)]
enum Expect {
    Start,
    Exec { action: Action, outcome: Outcome },
    Peek,
    Undo { done: bool },
    Commit { refused: bool, wrote: bool },
    Reload,
    Restore,
}

#[derive(Clone, Debug)]
struct Read {
    /// Number of edits the file had seen when the actor read it.
    epoch: usize,
    reloads: usize,
    lines: Vec<String>,
}

#[derive(Clone, Debug)]
struct StagedTx {
    actor: Actor,
    /// The index of its touch, which names the tx.
    tx: usize,
    before: Vec<String>,
    before_final_eol: bool,
    delta: Delta,
}

/// Lines `old_len` before the edit became `new_len` after it, from the 0-based
/// line `start`.
#[derive(Clone, Copy, Debug)]
struct Delta {
    start: usize,
    old_len: usize,
    new_len: usize,
}

/// One edit or undo, as the change of line numbers that it made.
#[derive(Clone, Debug)]
struct Touch {
    actor: Actor,
    delta: Delta,
    /// The index of the edit's own touch; an undo carries the one it undid.
    tx: usize,
    undo: bool,
}

/// Reads kept for each actor, oldest first; an older one gives stale lines.
const KEPT_READS: usize = 3;

#[derive(Clone, Debug)]
struct Model {
    eol: &'static str,
    disk: Vec<String>,
    disk_final_eol: bool,
    lines: Vec<String>,
    final_eol: bool,
    next_id: usize,
    /// The text of each line that the file ever had, by its token.
    text_of: BTreeMap<usize, String>,
    stack: Vec<StagedTx>,
    touches: Vec<Touch>,
    /// A reload drops the edit history, so a read from before it is stale.
    reloads: usize,
    /// The edit count at the last write of the file; an actor that never read
    /// the file is checked from there (docs/agents.md).
    base: usize,
    reads: BTreeMap<Actor, Vec<Read>>,
    last: Expect,
}

impl Model {
    fn new(rows: &[Vec<String>], crlf: bool, final_eol: bool) -> Model {
        let mut lines = Vec::new();
        for (index, words) in rows.iter().enumerate() {
            let line = format!("{} {}", token(index + 1), words.join(" "));
            lines.push(line.trim_end().to_string());
        }
        // A file with no line end at all cannot be CRLF, and an empty one has
        // the line end of its first line.
        let crlf = crlf && !lines.is_empty() && (lines.len() > 1 || final_eol);
        let final_eol = final_eol || lines.is_empty();
        let text_of = lines
            .iter()
            .map(|line| (id_of(line), line.clone()))
            .collect();
        Model {
            text_of,
            eol: if crlf { "\r\n" } else { "\n" },
            disk: lines.clone(),
            disk_final_eol: final_eol,
            final_eol,
            next_id: lines.len() + 1,
            lines,
            stack: Vec::new(),
            touches: Vec::new(),
            reloads: 0,
            base: 0,
            reads: BTreeMap::new(),
            last: Expect::Start,
        }
    }

    fn staged_bytes(&self) -> String {
        join_lines(&self.lines, self.eol, self.final_eol)
    }

    fn disk_bytes(&self) -> String {
        join_lines(&self.disk, self.eol, self.disk_final_eol)
    }

    fn ids(&self) -> Vec<usize> {
        self.lines.iter().map(|line| id_of(line)).collect()
    }

    fn fresh_lines(&mut self, with: &[Vec<String>]) -> Vec<String> {
        let mut lines = Vec::new();
        for words in with {
            let line = format!("{} {}", token(self.next_id), words.join(" "));
            let line = line.trim_end().to_string();
            self.text_of.insert(self.next_id, line.clone());
            self.next_id += 1;
            lines.push(line);
        }
        lines
    }

    /// Whether an edit of another actor after `epoch` overlaps `located`, the
    /// current lines of a span. Edits above shift the lines and edits below do
    /// not matter (ADR-0003). The actor's own edits do not count, and the lines
    /// map back across them.
    fn overlapped(&self, epoch: usize, actor: Actor, located: Range<usize>) -> bool {
        let (mut from, mut to) = (located.start, located.end);
        for touch in self.live(epoch).into_iter().rev() {
            let Delta {
                start,
                old_len,
                new_len,
            } = touch.delta;
            if to <= start {
                continue;
            }
            if from >= start + new_len {
                from = from - new_len + old_len;
                to = to - new_len + old_len;
            } else if touch.actor != actor {
                return true;
            } else if old_len == 0 && from >= start && to <= start + new_len {
                // Only lines that the actor inserted: nothing of the file to check.
                return false;
            } else {
                from = from.min(start);
                to = to.max(start + new_len) - new_len + old_len;
            }
        }
        false
    }

    /// The touches after `epoch` that count. An edit and its undo that both
    /// came after it change nothing together, so neither counts.
    fn live(&self, epoch: usize) -> Vec<&Touch> {
        let after = &self.touches[epoch..];
        let undone: Vec<usize> = after
            .iter()
            .filter(|touch| touch.undo && touch.tx >= epoch)
            .map(|touch| touch.tx)
            .collect();
        after
            .iter()
            .filter(|touch| !undone.contains(&touch.tx))
            .collect()
    }

    fn resolve(&mut self, actor: Actor, seed: &Seed) -> Action {
        let kept = self.reads.get(&actor).map_or(0, Vec::len);
        // The lines come from any retained read; the check is from the last one.
        let source = match kept {
            0 => self.lines.clone(),
            _ => self.reads[&actor][seed.older % kept].lines.clone(),
        };
        let with = self.fresh_lines(&seed.with);
        if source.is_empty() {
            let place = if seed.side.is_multiple_of(2) {
                Place::Top
            } else {
                Place::Bottom
            };
            return Action::Insert { place, with };
        }
        let first = seed.pick % source.len();
        let last = (first + seed.extra - 1).min(source.len() - 1);
        let first_id = id_of(&source[first]);
        let target = if seed.span && last > first {
            Target::Span(first_id, id_of(&source[last]))
        } else {
            Target::Old(
                source[first..=last]
                    .iter()
                    .map(|line| id_of(line))
                    .collect(),
            )
        };
        match seed.verb {
            Verb::Replace => Action::Replace { target, with },
            Verb::Delete => Action::Delete { target },
            Verb::Insert => Action::Insert {
                place: match seed.side {
                    0 => Place::Before(first_id),
                    1 => Place::After(first_id),
                    2 => Place::Top,
                    _ => Place::Bottom,
                },
                with,
            },
        }
    }

    fn judge(&self, actor: Actor, action: &Action) -> Outcome {
        let quoted = action.quoted();
        let current = self.ids();
        if quoted.iter().any(|id| !current.contains(id)) {
            return Outcome::Missing;
        }
        let at = |id: usize| current.iter().position(|line| *line == id).unwrap();
        if !action.is_span() {
            // `old` of several lines must still be one block of lines.
            let whole = quoted.is_empty()
                || current.get(at(quoted[0])..at(quoted[0]) + quoted.len()) == Some(&quoted[..]);
            return if whole {
                Outcome::Staged
            } else {
                Outcome::Missing
            };
        }
        let lines = at(quoted[0])..at(quoted[1]) + 1;
        let kept = self.reads.get(&actor).map_or(0, Vec::len);
        let (epoch, reloads) = match kept.checked_sub(1) {
            Some(index) => (
                self.reads[&actor][index].epoch,
                self.reads[&actor][index].reloads,
            ),
            None => (self.base, self.reloads),
        };
        if reloads < self.reloads || self.overlapped(epoch, actor, lines) {
            return Outcome::Conflict;
        }
        Outcome::Staged
    }

    fn span_range(&self, target: &Target) -> Range<usize> {
        let ids = self.ids();
        let at = |id: usize| ids.iter().position(|line| *line == id).unwrap();
        match target {
            Target::Old(old) => at(old[0])..at(old[0]) + old.len(),
            Target::Span(first, last) => at(*first)..at(*last) + 1,
        }
    }

    fn gap(&self, place: &Place) -> usize {
        let at = |id: &usize| self.ids().iter().position(|line| line == id).unwrap();
        match place {
            Place::Before(id) => at(id),
            Place::After(id) => at(id) + 1,
            Place::Top => 0,
            Place::Bottom => self.lines.len(),
        }
    }

    fn stage(&mut self, actor: Actor, action: &Action) {
        let (range, fresh) = match action {
            Action::Replace { target, with } => (self.span_range(target), with.clone()),
            Action::Delete { target } => (self.span_range(target), Vec::new()),
            Action::Insert { place, with } => (self.gap(place)..self.gap(place), with.clone()),
        };
        let delta = Delta {
            start: range.start,
            old_len: range.len(),
            new_len: fresh.len(),
        };
        let tx = self.touches.len();
        self.stack.push(StagedTx {
            actor,
            tx,
            before: self.lines.clone(),
            before_final_eol: self.final_eol,
            delta,
        });
        self.lines.splice(range, fresh);
        self.touches.push(Touch {
            actor,
            delta,
            tx,
            undo: false,
        });
    }

    fn exec(&mut self, actor: Actor, seed: &Seed) {
        let action = self.resolve(actor, seed);
        let outcome = self.judge(actor, &action);
        if outcome == Outcome::Staged {
            self.stage(actor, &action);
        }
        self.last = Expect::Exec { action, outcome };
    }

    fn peek(&mut self, actor: Actor) {
        let reads = self.reads.entry(actor).or_default();
        reads.push(Read {
            epoch: self.touches.len(),
            reloads: self.reloads,
            lines: self.lines.clone(),
        });
        if reads.len() > KEPT_READS {
            reads.remove(0);
        }
        self.last = Expect::Peek;
    }

    fn undo(&mut self, actor: Actor) {
        let done = self
            .stack
            .last()
            .is_some_and(|staged| staged.actor == actor);
        if done {
            let staged = self.stack.pop().expect("checked above");
            let delta = Delta {
                start: staged.delta.start,
                old_len: staged.delta.new_len,
                new_len: staged.delta.old_len,
            };
            self.touches.push(Touch {
                actor,
                delta,
                tx: staged.tx,
                undo: true,
            });
            self.lines = staged.before;
            self.final_eol = staged.before_final_eol;
        }
        self.last = Expect::Undo { done };
    }

    fn commit(&mut self, actor: Option<Actor>) {
        let dirty = self.staged_bytes() != self.disk_bytes();
        let own = self
            .stack
            .iter()
            .any(|staged| actor.is_none_or(|me| staged.actor == me));
        let foreign = actor.is_some_and(|me| self.stack.iter().any(|staged| staged.actor != me));
        let refused = dirty && own && foreign;
        let wrote = dirty && own && !refused;
        if wrote {
            // Written empty, the file takes the defaults of a new one; tx keeps the
            // line end style of a buffer that it holds empty without a write.
            if self.lines.is_empty() {
                self.final_eol = true;
                self.eol = "\n";
            }
            self.disk = self.lines.clone();
            self.disk_final_eol = self.final_eol;
            self.base = self.touches.len();
        }
        // A commit marks the txs committed, also when edits cancelled out, and
        // then whoever runs it.
        if wrote || !dirty {
            self.stack.clear();
        }
        self.last = Expect::Commit { refused, wrote };
    }

    /// What a load takes from the bytes on disk: an empty file takes new lines
    /// with a line end, and a file with no line end has no CRLF to keep.
    fn settle(&mut self) {
        if self.lines.is_empty() {
            self.final_eol = true;
        }
        if self.lines.len() <= 1 && !self.final_eol || self.lines.is_empty() {
            self.eol = "\n";
        }
        self.disk_final_eol = self.final_eol;
    }

    fn reload(&mut self) {
        self.lines = self.disk.clone();
        self.final_eol = self.disk_final_eol;
        self.settle();
        self.stack.clear();
        self.reloads += 1;
        self.base = self.touches.len();
        self.last = Expect::Reload;
    }
}

// ---- the generators -------------------------------------------------------------

fn word() -> impl Strategy<Value = String> {
    // Braces, quotes, and wide characters are the text that the notation
    // reader has to take as it comes.
    let odd = prop::sample::select(vec![
        "{", "}", "{}", "a{b}", "é", "日本", "x\ty", "\"\"\"", "'''",
    ]);
    prop_oneof![4 => "[a-z]{1,5}", 1 => odd.prop_map(str::to_string)]
}

fn words() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(word(), 0..=3)
}

fn actor() -> impl Strategy<Value = Actor> {
    prop_oneof![Just(Actor::First), Just(Actor::Second)]
}

fn seed() -> impl Strategy<Value = Seed> {
    let verb = prop_oneof![Just(Verb::Replace), Just(Verb::Delete), Just(Verb::Insert)];
    (
        verb,
        0usize..16,
        1usize..=3,
        0usize..4,
        prop::collection::vec(words(), 1..=3),
        any::<usize>(),
        prop::bool::weighted(0.6),
    )
        .prop_map(|(verb, pick, extra, side, with, older, span)| Seed {
            verb,
            pick,
            extra,
            side,
            with,
            older,
            span,
        })
}

fn step() -> impl Strategy<Value = Step> {
    let commit = prop_oneof![Just(None), actor().prop_map(Some)];
    prop_oneof![
        8 => (actor(), seed()).prop_map(|(who, seed)| Step::Exec(who, seed)),
        4 => actor().prop_map(Step::Peek),
        2 => actor().prop_map(Step::Undo),
        2 => commit.prop_map(Step::Commit),
        1 => Just(Step::Reload),
        1 => Just(Step::Restore),
    ]
}

impl ReferenceStateMachine for Model {
    type State = Model;
    type Transition = Step;

    fn init_state() -> BoxedStrategy<Model> {
        (
            prop::collection::vec(words(), 0..=8),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(|(rows, crlf, final_eol)| Model::new(&rows, crlf, final_eol))
            .boxed()
    }

    fn transitions(_state: &Model) -> BoxedStrategy<Step> {
        step().boxed()
    }

    fn apply(mut state: Model, transition: &Step) -> Model {
        match transition {
            Step::Exec(actor, seed) => state.exec(*actor, seed),
            Step::Peek(actor) => state.peek(*actor),
            Step::Undo(actor) => state.undo(*actor),
            Step::Commit(actor) => state.commit(*actor),
            Step::Reload => state.reload(),
            Step::Restore => state.last = Expect::Restore,
        }
        state
    }
}

// ---- the system under test ------------------------------------------------------

struct Sut {
    workspace: Workspace<MemStore>,
    disk: Disk,
}

fn disk_text(disk: &Disk) -> String {
    let files = disk.lock().unwrap();
    String::from_utf8(files[Path::new(PATH)].clone()).unwrap()
}

fn staged_count(workspace: &Workspace<MemStore>) -> usize {
    let mut count = 0;
    for tx in &workspace.tx_log {
        count += usize::from(tx.status == TxStatus::Staged);
    }
    count
}

/// What a crashed service keeps: the buffers.
fn snapshot(workspace: &Workspace<MemStore>) -> WorkspaceSnapshot {
    let buffers: Vec<_> = workspace.buffers.values().cloned().collect();
    WorkspaceSnapshot {
        next_tx_id: workspace.next_tx_id(),
        state_seq: workspace.state_seq(),
        buffers,
        tx_log: workspace.tx_log.clone(),
        reads: workspace.read_entries(),
    }
}

impl Sut {
    fn exec(&mut self, actor: Actor, program: &str, outcome: Outcome) {
        let staged_before = staged_count(&self.workspace);
        let response = self
            .workspace
            .exec(program, actor.name(), "actors", false)
            .0;
        let case = format!("{program}\n{}", response.output);
        let code = match outcome {
            Outcome::Staged => 0,
            Outcome::Missing => 3,
            Outcome::Conflict => 4,
        };
        assert_eq!(response.exit_code, code, "{case}");
        let added = usize::from(outcome == Outcome::Staged);
        let staged_after = staged_count(&self.workspace);
        assert_eq!(staged_after, staged_before + added, "{case}");
    }

    fn peek(&mut self, actor: Actor) {
        let response = self.workspace.peek(PATH, None, None, None, actor.name()).0;
        assert_eq!(response.exit_code, 0, "{}", response.output);
    }

    fn restore(&mut self) {
        let snapshot = snapshot(&self.workspace);
        let store = MemStore {
            files: Arc::clone(&self.disk),
        };
        let mut restored = Workspace::new(store);
        restored.restore_snapshot(snapshot);
        let old = &self.workspace;
        let (log_before, log_after) = (
            format!("{:?}", old.tx_log),
            format!("{:?}", restored.tx_log),
        );
        assert_eq!(log_after, log_before);
        assert_eq!(restored.next_tx_id(), old.next_tx_id());
        assert_eq!(restored.read_entries(), old.read_entries());
        for (path, buffer) in &old.buffers {
            let kept = &restored.buffers[path];
            assert_eq!(kept.to_bytes(), buffer.to_bytes());
            assert_eq!(kept.version, buffer.version);
            assert_eq!(
                format!("{:?}", kept.history),
                format!("{:?}", buffer.history)
            );
        }
        self.workspace = restored;
    }
}

struct ActorsTest;

impl StateMachineTest for ActorsTest {
    type SystemUnderTest = Sut;
    type Reference = Model;

    fn init_test(model: &Model) -> Sut {
        let (mut workspace, disk) = setup(&[(PATH, &model.disk_bytes())]);
        workspace.ensure_loaded(Path::new(PATH)).unwrap();
        Sut { workspace, disk }
    }

    fn apply(mut sut: Sut, model: &Model, step: Step) -> Sut {
        let disk_before = disk_text(&sut.disk);
        match (&step, &model.last) {
            (Step::Exec(actor, _), Expect::Exec { action, outcome }) => {
                sut.exec(*actor, &render(action, &model.text_of), *outcome);
            }
            (Step::Peek(actor), _) => sut.peek(*actor),
            (Step::Undo(actor), Expect::Undo { done }) => {
                let response = sut.workspace.undo(None, actor.name()).0;
                assert_eq!(response.exit_code == 0, *done, "{}", response.output);
            }
            (Step::Commit(actor), Expect::Commit { refused, wrote }) => {
                let name = actor.map_or("first", Actor::name);
                let response = sut.workspace.commit(&[], name, actor.is_none(), false).0;
                let case = format!("{step:?}\n{}", response.output);
                assert_eq!(response.exit_code != 0, *refused, "{case}");
                assert_eq!(disk_text(&sut.disk) != disk_before, *wrote, "{case}");
            }
            (Step::Reload, _) => {
                let response = sut.workspace.reload(&[]).0;
                assert_eq!(response.exit_code, 0, "{}", response.output);
            }
            (Step::Restore, _) => sut.restore(),
            (_, expected) => unreachable!("{step:?} {expected:?}"),
        }
        if !matches!(step, Step::Commit(_)) {
            assert_eq!(
                disk_text(&sut.disk),
                disk_before,
                "disk changed outside a commit"
            );
        }
        sut
    }

    fn check_invariants(sut: &Sut, model: &Model) {
        assert_eq!(disk_text(&sut.disk), model.disk_bytes(), "disk");
        assert_eq!(text(&sut.workspace, PATH), model.staged_bytes(), "staged");
        let staged = staged_count(&sut.workspace);
        assert_eq!(staged, model.stack.len(), "staged txs");
    }
}

/// The cases to run. `PROPTEST_CASES` overrides a `proptest_config`, so the test
/// below runs the cases itself: a case is a sequence of about a dozen workspace
/// calls, and the 100000-case CI run would take over ten seconds at full count.
fn config() -> Config {
    let defaults = Config::default();
    Config {
        cases: if defaults.cases > 1000 {
            defaults.cases / 4
        } else {
            defaults.cases
        },
        failure_persistence: None,
        ..defaults
    }
}

#[test]
fn actors_agree_with_the_model() {
    let mut runner = TestRunner::new(config());
    let result = runner.run(&Model::sequential_strategy(1..24), |case| {
        let (start, steps, seen) = case;
        ActorsTest::test_sequential(config(), start, steps, seen);
        Ok(())
    });
    if let Err(failure) = result {
        panic!("{failure}");
    }
}

// ---- generator health -----------------------------------------------------------

fn label(model: &Model) -> &'static str {
    match &model.last {
        Expect::Exec {
            action,
            outcome: Outcome::Staged,
            ..
        } => {
            if action.is_span() {
                "span staged"
            } else {
                "exec staged"
            }
        }
        Expect::Exec {
            outcome: Outcome::Missing,
            ..
        } => "exec missing",
        Expect::Exec { .. } => "exec conflict",
        Expect::Undo { done: true } => "undo done",
        Expect::Undo { done: false } => "undo refused",
        Expect::Commit { wrote: true, .. } => "commit wrote",
        Expect::Commit { refused: true, .. } => "commit refused",
        _ => "other",
    }
}

#[test]
fn generator_health() {
    const SEQUENCES: usize = 400;
    let config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &[11; 32]);
    let mut runner = TestRunner::new_with_rng(config, rng);
    let sequences = Model::sequential_strategy(1..24);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..SEQUENCES {
        let (start, steps, _) = sequences.new_tree(&mut runner).unwrap().current();
        let mut model = start;
        for step in &steps {
            model = Model::apply(model, step);
            *counts.entry(label(&model)).or_default() += 1;
        }
    }
    eprintln!("actors steps: {counts:?}");
    for wanted in [
        "exec staged",
        "span staged",
        "exec missing",
        "exec conflict",
        "undo done",
        "undo refused",
        "commit wrote",
        "commit refused",
    ] {
        let seen = counts.get(wanted).copied().unwrap_or(0);
        assert!(seen >= 5, "{wanted}: {counts:?}");
    }
}
