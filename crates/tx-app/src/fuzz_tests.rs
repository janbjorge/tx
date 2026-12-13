//! Model-based property tests for `tx exec`.
//!
//! A generated case is a file plus a few edits that cannot collide. Each edit is an
//! abstract [`Edit`], kept apart from the notation: [`render_program`] writes it as
//! a program, and [`apply_model`] computes the expected file with plain `Vec` splices.
//! The two must agree with what `tx exec` stages.
//!
//! To cover a new verb or target, add one arm to each of: `Kind` and `edit_from`
//! (generator), `Edit::range` and `Edit::new_lines` (model), `render_edit` (notation).
//!
//! New lines carry no leading white space, so the alignment that `replace` and
//! `insert` apply to the indent of the target is the identity.

mod actors;
mod coverage;
mod indent;
mod realistic;
mod reject;

use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::Workspace;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::cmp::Reverse;
use std::ops::Range;
use tx_domain::protocol::Response;

const PATH: &str = "f.txt";
/// Contains characters that no generated line holds, so `where` finds nothing.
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
    /// Every generated line starts with its own token; the two digits make no
    /// token a substring of another, so `where { token }` finds exactly one line.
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

/// Lines are 1-based and inclusive, as in the notation.
#[derive(Clone, Copy, Debug)]
enum Target {
    /// Spelled `target { line }` and `where { token }`.
    Line(usize),
    /// Spelled `target { lines N..M }` with the tokens of both ends.
    Lines(usize, usize),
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
            Target::Line(line) => (line, line),
            Target::Lines(start, end) => (start, end),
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

fn render_program(edits: &[Edit]) -> String {
    let statements: Vec<String> = edits.iter().map(render_edit).collect();
    statements.join("\n")
}

fn render_edit(edit: &Edit) -> String {
    match edit {
        Edit::Replace { target, with } => format!(
            "replace {{\n  file {{ {PATH} }}\n{}{}}}\n",
            target_fields(*target),
            with_field(with)
        ),
        Edit::Delete { target } => {
            format!(
                "delete {{\n  file {{ {PATH} }}\n{}}}\n",
                target_fields(*target)
            )
        }
        Edit::Insert { place, with } => format!(
            "insert {{\n  file {{ {PATH} }}\n{}{}}}\n",
            place_fields(*place),
            with_field(with)
        ),
    }
}

fn target_fields(target: Target) -> String {
    match target {
        Target::Line(line) => {
            format!("  target {{ line }}\n  where {{ {} }}\n", File::token(line))
        }
        Target::Lines(start, end) => format!(
            "  target {{ lines {start}..{end} }}\n  first {{ {} }}\n  last {{ {} }}\n",
            File::token(start),
            File::token(end)
        ),
    }
}

/// An even line takes the form with no anchors, `place { after lines N..N }`,
/// so both forms of a place of one line run.
fn place_fields(place: Place) -> String {
    match place {
        Place::Before(line) | Place::After(line) if line % 2 == 0 => {
            let word = if matches!(place, Place::Before(_)) {
                "before"
            } else {
                "after"
            };
            format!("  place {{ {word} lines {line}..{line} }}\n")
        }
        Place::Before(line) => {
            format!(
                "  place {{ before line }}\n  where {{ {} }}\n",
                File::token(line)
            )
        }
        Place::After(line) => {
            format!(
                "  place {{ after line }}\n  where {{ {} }}\n",
                File::token(line)
            )
        }
        Place::Top => "  place { before first line }\n".to_string(),
        Place::Bottom => "  place { after last line }\n".to_string(),
    }
}

/// One line takes the one-line form, which `with {  }` spells as the empty line.
fn with_field(lines: &[String]) -> String {
    if let [only] = lines {
        return if only.is_empty() {
            "  with { }\n".to_string()
        } else {
            format!("  with {{ {only} }}\n")
        };
    }
    let mut field = "  with {\n".to_string();
    for line in lines {
        field.push_str("    ");
        field.push_str(line);
        field.push('\n');
    }
    field.push_str("  }\n");
    field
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
    by_where: bool,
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
        .prop_map(|(kind, line, extra_lines, by_where, side, with)| Seed {
            kind,
            line,
            extra_lines,
            by_where,
            side,
            with,
        })
}

fn edit_from(seed: &Seed, line_count: usize) -> Edit {
    let line = seed.line % line_count + 1;
    let end = (line + seed.extra_lines - 1).min(line_count);
    let target = if seed.by_where && end == line {
        Target::Line(line)
    } else {
        Target::Lines(line, end)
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

/// Two statements collide when they take out a common line, add lines at the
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

/// A case and the same edits in another statement order.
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
        let program = render_program(&case.edits);
        let (workspace, response) = exec_on(&case.file, &program);
        prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
        let expected = apply_model(&case.file, &case.edits);
        prop_assert_eq!(text(&workspace, PATH), expected, "{}", program);
    }

    #[test]
    fn spellings_agree(
        file in file_strategy(),
        pick in 0usize..12,
        delete in any::<bool>(),
        with in with_lines(),
    ) {
        let line = pick % file.lines.len() + 1;
        let mut results = Vec::new();
        for target in [Target::Line(line), Target::Lines(line, line)] {
            let edit = if delete {
                Edit::Delete { target }
            } else {
                Edit::Replace { target, with: with.clone() }
            };
            let program = render_program(&[edit]);
            let (workspace, response) = exec_on(&file, &program);
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            results.push(text(&workspace, PATH));
        }
        prop_assert_eq!(&results[0], &results[1]);
    }

    #[test]
    fn statement_order_is_irrelevant((case, shuffled) in shuffled_case()) {
        let mut results = Vec::new();
        for edits in [&case.edits, &shuffled] {
            let program = render_program(edits);
            let (workspace, response) = exec_on(&case.file, &program);
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            results.push(text(&workspace, PATH));
        }
        prop_assert_eq!(&results[0], &results[1]);
    }

    #[test]
    fn bad_statement_stages_nothing(case in case_strategy()) {
        let bad = format!(
            "delete {{\n  file {{ {PATH} }}\n  target {{ line }}\n  where {{ {ABSENT} }}\n}}\n"
        );
        let program = format!("{}\n{bad}", render_program(&case.edits));
        let (workspace, response) = exec_on(&case.file, &program);
        prop_assert_ne!(response.exit_code, 0, "{}", program);
        assert_nothing_staged(&workspace);
        prop_assert_eq!(text(&workspace, PATH), case.file.bytes());
    }

    #[test]
    fn undo_restores_bytes(case in case_strategy()) {
        let program = render_program(&case.edits);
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
            vec![replace(Target::Line(3), &["one\\two"])],
            "alpha\nbravo\none\\two\ndelta\necho\nfoxtrot\ngolf\nhotel\n",
        ),
        (
            // delete_insert_stage_exactly (the delete of delta)
            "delete",
            WORDS,
            vec![Edit::Delete {
                target: Target::Line(4),
            }],
            "alpha\nbravo\ncharlie\necho\nfoxtrot\ngolf\nhotel\n",
        ),
        (
            // insert_before_first_and_after_last_line
            "top and bottom",
            "a\nb\n",
            vec![
                insert(Place::Top, &["top", ""]),
                insert(Place::Bottom, &["end"]),
            ],
            "top\n\na\nb\nend\n",
        ),
        (
            // insert_into_an_empty_file_at_both_places (the top one)
            "empty file",
            "",
            vec![insert(Place::Top, &["a", "b"])],
            "a\nb\n",
        ),
        (
            // an_empty_first_or_last_checks_a_line_with_no_text
            "two deletes",
            "a\n\nb\n \t\nc\n",
            vec![
                Edit::Delete {
                    target: Target::Lines(1, 2),
                },
                Edit::Delete {
                    target: Target::Lines(4, 4),
                },
            ],
            "b\nc\n",
        ),
        (
            // lines_target_rebases_across_unrelated_staged_edit, with the top
            // insert in the same program instead of an earlier one
            "span and top",
            WORDS,
            vec![
                insert(Place::Top, &["top"]),
                replace(Target::Lines(5, 5), &["ECHO"]),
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
        let program = render_program(&case.edits);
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
