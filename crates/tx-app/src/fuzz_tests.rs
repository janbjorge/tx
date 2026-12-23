//! Model-based property tests for `tx exec`.
//!
//! A generated case is a file plus a few edits that cannot collide. Each edit is an
//! abstract [`Edit`], kept apart from the notation: [`render_program`] writes it as
//! a program, and [`apply_model`] computes the expected file with plain `Vec` splices.
//! The two must agree with what `tx exec` stages.
//!
//! To cover a new verb or target, add one arm to each of: `Kind` and `edit_from`
//! (generator), `Edit::range` and `Edit::new_lines` (model), `render_edit` (notation).

mod actors;
mod coverage;
mod realistic;
mod reject;
mod undo;

use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::Workspace;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::cmp::Reverse;
use std::ops::Range;
use tx_domain::protocol::Response;
use tx_lang::{Arg, Call, Program, Verb};

const PATH: &str = "f.txt";
/// Contains characters that no generated line holds, so it is in no place.
const ABSENT: &str = "~absent~";

// ---- the file -------------------------------------------------------------------

/// A file as lines plus the two byte-level variations that tx must preserve.
#[derive(Clone, Debug)]
struct File {
    lines: Vec<String>,
    eol: &'static str,
    final_eol: bool,
}

impl File {
    /// Every generated line starts with its own token, so each line of a file
    /// is in exactly one place.
    fn token(line_number: usize) -> String {
        format!("k{line_number:02}")
    }

    fn from_text(content: &str) -> File {
        File {
            lines: content.split_terminator('\n').map(str::to_string).collect(),
            eol: "\n",
            // An empty file takes new lines with a line end after the last.
            final_eol: content.is_empty() || content.ends_with('\n'),
        }
    }

    fn bytes(&self) -> String {
        join_lines(&self.lines, self.eol, self.final_eol)
    }
}

fn join_lines(lines: &[String], eol: &str, final_eol: bool) -> String {
    let mut joined = lines.join(eol);
    if final_eol && !lines.is_empty() {
        joined.push_str(eol);
    }
    joined
}

// ---- the edits ------------------------------------------------------------------

/// Lines are 1-based and inclusive.
#[derive(Clone, Copy, Debug)]
enum Target {
    /// Spelled `old`, with all the lines.
    Old(usize, usize),
    /// Spelled `start` and `end`, with the first and the last line.
    Span(usize, usize),
}

#[derive(Clone, Copy, Debug)]
enum Place {
    Before(usize),
    After(usize),
    Top,
    Bottom,
}

#[derive(Clone, Debug)]
enum Edit {
    Replace { target: Target, with: Vec<String> },
    Delete { target: Target },
    Insert { place: Place, with: Vec<String> },
}

impl Target {
    fn span(self) -> (usize, usize) {
        match self {
            Target::Old(start, end) | Target::Span(start, end) => (start, end),
        }
    }
}

impl Place {
    /// The gap between lines, counted from 0: gap 0 is above the first line.
    fn gap(self, line_count: usize) -> usize {
        match self {
            Place::Before(line) => line - 1,
            Place::After(line) => line,
            Place::Top => 0,
            Place::Bottom => line_count,
        }
    }
}

impl Edit {
    /// The 0-based range of original lines that the edit takes out; an insert
    /// takes out none, so its range is empty and sits at its gap.
    fn range(&self, line_count: usize) -> Range<usize> {
        match self {
            Edit::Replace { target, .. } | Edit::Delete { target } => {
                let (start, end) = target.span();
                start - 1..end
            }
            Edit::Insert { place, .. } => {
                let gap = place.gap(line_count);
                gap..gap
            }
        }
    }

    fn new_lines(&self) -> &[String] {
        match self {
            Edit::Replace { with, .. } | Edit::Insert { with, .. } => with,
            Edit::Delete { .. } => &[],
        }
    }
}

// ---- the model ------------------------------------------------------------------

/// Every edit lands on the ORIGINAL line numbers, so apply them bottom-up: a
/// splice then never shifts a line that a later splice names.
fn apply_model(file: &File, edits: &[Edit]) -> String {
    let line_count = file.lines.len();
    let mut ordered: Vec<&Edit> = edits.iter().collect();
    // At one position the replaced span goes first, so the insert lands above it.
    ordered.sort_by_key(|edit| {
        let range = edit.range(line_count);
        (Reverse(range.start), range.is_empty())
    });
    let mut lines = file.lines.clone();
    for edit in ordered {
        lines.splice(edit.range(line_count), edit.new_lines().iter().cloned());
    }
    join_lines(&lines, file.eol, file.final_eol)
}

// ---- the notation ---------------------------------------------------------------

/// An argument of a program that only gets printed, so it has no line.
fn arg<T>(value: T) -> Arg<T> {
    Arg { line: 0, value }
}

fn printed(verbs: Vec<Verb>) -> String {
    let calls = verbs.into_iter().map(|verb| Call { line: 0, verb });
    Program {
        calls: calls.collect(),
    }
    .to_string()
}

/// The lines `start..=end` of a file as an argument.
fn quoted(file: &File, start: usize, end: usize) -> Arg<Vec<String>> {
    arg(file.lines[start - 1..end].to_vec())
}

fn render_target(file: &File, target: Target) -> tx_lang::Target {
    match target {
        Target::Old(start, end) => tx_lang::Target::Old(quoted(file, start, end)),
        Target::Span(start, end) => tx_lang::Target::Span {
            start: quoted(file, start, start),
            end: quoted(file, end, end),
        },
    }
}

fn render_place(file: &File, place: Place) -> tx_lang::Place {
    match place {
        Place::Before(line) => tx_lang::Place::Before(quoted(file, line, line)),
        Place::After(line) => tx_lang::Place::After(quoted(file, line, line)),
        Place::Top => tx_lang::Place::Top,
        Place::Bottom => tx_lang::Place::Bottom,
    }
}

fn render_edit(file: &File, edit: &Edit) -> Verb {
    let path = arg(PATH.to_string());
    match edit {
        Edit::Replace { target, with } => Verb::Replace {
            file: path,
            target: render_target(file, *target),
            new: arg(with.clone()),
        },
        Edit::Delete { target } => Verb::Delete {
            file: path,
            target: render_target(file, *target),
        },
        Edit::Insert { place, with } => Verb::Insert {
            file: path,
            place: render_place(file, *place),
            new: arg(with.clone()),
        },
    }
}

fn render_verbs(file: &File, edits: &[Edit]) -> Vec<Verb> {
    edits.iter().map(|edit| render_edit(file, edit)).collect()
}

fn render_program(file: &File, edits: &[Edit]) -> String {
    printed(render_verbs(file, edits))
}

/// A `delete` of one line of text.
fn delete_text(path: &str, line: &str) -> Verb {
    Verb::Delete {
        file: arg(path.to_string()),
        target: tx_lang::Target::Old(arg(vec![line.to_string()])),
    }
}

// ---- the generator --------------------------------------------------------------

#[derive(Clone, Debug)]
struct Case {
    file: File,
    edits: Vec<Edit>,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Replace,
    Delete,
    Insert,
}

/// The raw choices behind one edit. Positions are reduced to the file when the
/// seed becomes an edit, so shrinking never needs a rejected case.
#[derive(Clone, Debug)]
struct Seed {
    kind: Kind,
    line: usize,
    extra_lines: usize,
    by_span: bool,
    side: usize,
    with: Vec<String>,
}

fn text_line() -> impl Strategy<Value = String> {
    prop::collection::vec("[a-z]{1,6}", 0..=3).prop_map(|words| words.join(" "))
}

fn with_lines() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(text_line(), 1..=3)
}

fn file_strategy() -> impl Strategy<Value = File> {
    let rows = prop::collection::vec(prop::collection::vec("[a-z]{1,6}", 0..=3), 1..=12);
    (rows, any::<bool>(), any::<bool>()).prop_map(|(rows, crlf, final_eol)| {
        let mut lines = Vec::new();
        for (index, words) in rows.iter().enumerate() {
            let line = format!("{} {}", File::token(index + 1), words.join(" "));
            lines.push(line.trim_end().to_string());
        }
        // A file with no line end at all cannot be CRLF.
        let crlf = crlf && (lines.len() > 1 || final_eol);
        File {
            lines,
            eol: if crlf { "\r\n" } else { "\n" },
            final_eol,
        }
    })
}

fn seed_strategy() -> impl Strategy<Value = Seed> {
    let kind = prop_oneof![Just(Kind::Replace), Just(Kind::Delete), Just(Kind::Insert)];
    (
        kind,
        0usize..12,
        1usize..=3,
        any::<bool>(),
        0usize..4,
        with_lines(),
    )
        .prop_map(|(kind, line, extra_lines, by_span, side, with)| Seed {
            kind,
            line,
            extra_lines,
            by_span,
            side,
            with,
        })
}

fn edit_from(seed: &Seed, line_count: usize) -> Edit {
    let line = seed.line % line_count + 1;
    let end = (line + seed.extra_lines - 1).min(line_count);
    let target = if seed.by_span && end > line {
        Target::Span(line, end)
    } else {
        Target::Old(line, end)
    };
    match seed.kind {
        Kind::Replace => Edit::Replace {
            target,
            with: seed.with.clone(),
        },
        Kind::Delete => Edit::Delete { target },
        Kind::Insert => {
            let place = match seed.side {
                0 => Place::Before(line),
                1 => Place::After(line),
                2 => Place::Top,
                _ => Place::Bottom,
            };
            Edit::Insert {
                place,
                with: seed.with.clone(),
            }
        }
    }
}

/// Two calls collide when they take out a common line, add lines at the
/// same gap, or when an insert sits inside the lines that another one takes out.
fn collide(first: &Range<usize>, second: &Range<usize>) -> bool {
    match (first.is_empty(), second.is_empty()) {
        (false, false) => first.start < second.end && second.start < first.end,
        (true, true) => first.start == second.start,
        (true, false) => second.start < first.start && first.start < second.end,
        (false, true) => first.start < second.start && second.start < first.end,
    }
}

/// Keeps each seed whose edit collides with none that came before it.
fn plan(line_count: usize, seeds: &[Seed]) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    for seed in seeds {
        let edit = edit_from(seed, line_count);
        let range = edit.range(line_count);
        if edits
            .iter()
            .all(|kept| !collide(&kept.range(line_count), &range))
        {
            edits.push(edit);
        }
    }
    edits
}

fn case_strategy() -> impl Strategy<Value = Case> {
    (
        file_strategy(),
        prop::collection::vec(seed_strategy(), 1..=3),
    )
        .prop_map(|(file, seeds)| {
            let edits = plan(file.lines.len(), &seeds);
            Case { file, edits }
        })
}

/// A case and the same edits in another call order.
fn shuffled_case() -> impl Strategy<Value = (Case, Vec<Edit>)> {
    case_strategy().prop_flat_map(|case| {
        let edits = case.edits.clone();
        (Just(case), Just(edits).prop_shuffle())
    })
}

// ---- properties -----------------------------------------------------------------

fn exec_on(file: &File, program: &str) -> (Workspace<MemStore>, Response) {
    let (mut workspace, _disk) = setup(&[(PATH, &file.bytes())]);
    let response = run(&mut workspace, program);
    (workspace, response)
}

proptest! {
    #[test]
    fn exec_matches_model(case in case_strategy()) {
        let program = render_program(&case.file, &case.edits);
        let (workspace, response) = exec_on(&case.file, &program);
        prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
        let expected = apply_model(&case.file, &case.edits);
        prop_assert_eq!(text(&workspace, PATH), expected, "{}", program);
    }

    #[test]
    fn old_and_span_agree(
        file in file_strategy(),
        pick in 0usize..12,
        extra in 1usize..=3,
        delete in any::<bool>(),
        with in with_lines(),
    ) {
        let start = pick % file.lines.len() + 1;
        let end = (start + extra).min(file.lines.len());
        // A span has its `end` below `start`, so it needs two lines. A return
        // and not `prop_assume`, which stops a long run after 1,024 rejects.
        if end == start {
            return Ok(());
        }
        let mut results = Vec::new();
        for target in [Target::Old(start, end), Target::Span(start, end)] {
            let edit = if delete {
                Edit::Delete { target }
            } else {
                Edit::Replace { target, with: with.clone() }
            };
            let program = render_program(&file, &[edit]);
            let (workspace, response) = exec_on(&file, &program);
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            results.push(text(&workspace, PATH));
        }
        prop_assert_eq!(&results[0], &results[1]);
    }

    #[test]
    fn call_order_is_irrelevant((case, shuffled) in shuffled_case()) {
        let mut results = Vec::new();
        for edits in [&case.edits, &shuffled] {
            let program = render_program(&case.file, edits);
            let (workspace, response) = exec_on(&case.file, &program);
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            results.push(text(&workspace, PATH));
        }
        prop_assert_eq!(&results[0], &results[1]);
    }

    #[test]
    fn a_bad_call_stages_nothing(case in case_strategy()) {
        let mut verbs = render_verbs(&case.file, &case.edits);
        verbs.push(delete_text(PATH, ABSENT));
        let program = printed(verbs);
        let (workspace, response) = exec_on(&case.file, &program);
        prop_assert_eq!(response.exit_code, 3, "{}", program);
        assert_nothing_staged(&workspace);
        prop_assert_eq!(text(&workspace, PATH), case.file.bytes());
    }

    #[test]
    fn undo_restores_bytes(case in case_strategy()) {
        let program = render_program(&case.file, &case.edits);
        let (mut workspace, response) = exec_on(&case.file, &program);
        prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
        let (undone, _) = workspace.undo(None, "agent");
        prop_assert_eq!(undone.exit_code, 0, "{}", undone.output);
        prop_assert_eq!(text(&workspace, PATH), case.file.bytes());
    }
}

// ---- checks on the model and the generator --------------------------------------

const WORDS: &str = "alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n";

fn replace(target: Target, with: &[&str]) -> Edit {
    Edit::Replace {
        target,
        with: with.iter().map(|line| (*line).to_string()).collect(),
    }
}

fn insert(place: Place, with: &[&str]) -> Edit {
    Edit::Insert {
        place,
        with: with.iter().map(|line| (*line).to_string()).collect(),
    }
}

/// Each case is copied from a hand-written test in `exec_tests.rs`, so the model
/// is held to what those tests assert rather than to what tx does.
#[test]
fn model_agrees_with_the_hand_written_tests() {
    let cases: [(&str, &str, Vec<Edit>, &str); 6] = [
        (
            // replace_stages_exactly_and_leaves_disk_alone
            "replace",
            WORDS,
            vec![replace(Target::Old(3, 3), &["one\\two"])],
            "alpha\nbravo\none\\two\ndelta\necho\nfoxtrot\ngolf\nhotel\n",
        ),
        (
            // delete_and_insert_stage_exactly (the delete of delta)
            "delete",
            WORDS,
            vec![Edit::Delete {
                target: Target::Old(4, 4),
            }],
            "alpha\nbravo\ncharlie\necho\nfoxtrot\ngolf\nhotel\n",
        ),
        (
            // insert_at_top_and_bottom
            "top and bottom",
            "a\nb\n",
            vec![
                insert(Place::Top, &["top", ""]),
                insert(Place::Bottom, &["end"]),
            ],
            "top\n\na\nb\nend\n",
        ),
        (
            // an_empty_file_takes_top_and_bottom_in_each_order (the top one)
            "empty file",
            "",
            vec![insert(Place::Top, &["a", "b"])],
            "a\nb\n",
        ),
        (
            // two deletes around lines of no text
            "two deletes",
            "a\n\nb\n \t\nc\n",
            vec![
                Edit::Delete {
                    target: Target::Old(1, 2),
                },
                Edit::Delete {
                    target: Target::Old(4, 4),
                },
            ],
            "b\nc\n",
        ),
        (
            // a replace below an insert at the top
            "span and top",
            WORDS,
            vec![
                insert(Place::Top, &["top"]),
                replace(Target::Old(5, 5), &["ECHO"]),
            ],
            "top\nalpha\nbravo\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n",
        ),
    ];
    for (name, start, edits, expected) in cases {
        assert_eq!(
            apply_model(&File::from_text(start), &edits),
            expected,
            "{name}"
        );
    }
}

#[test]
fn generator_health() {
    let config = Config {
        cases: 500,
        failure_persistence: None,
        ..Config::default()
    };
    let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &[7; 32]);
    let mut runner = TestRunner::new_with_rng(config, rng);
    let strategy = case_strategy();
    let mut accepted = 0;
    for _ in 0..500 {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        let program = render_program(&case.file, &case.edits);
        let (_workspace, response) = exec_on(&case.file, &program);
        if response.exit_code == 0 {
            accepted += 1;
        } else {
            eprintln!("refused:\n{program}\n{}", response.output);
        }
    }
    eprintln!("exec accepts {accepted} of 500 generated programs");
    assert_eq!(accepted, 500);
}
