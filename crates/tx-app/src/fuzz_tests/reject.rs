//! Programs that tx must refuse, and programs at the edge that it must accept.
//!
//! The oracle is the documented rule set (docs/exec.md), written here from the
//! rules and not from the implementation:
//!
//! - Two calls cannot take out a common line, add lines at the same place, or
//!   put a place strictly inside lines that another call takes out (a move
//!   included, against its own source). A place at the edge of a span is fine.
//! - `old` and `start` are in exactly one place. `end` is the first match
//!   below `start`, and not only blank lines.
//! - A refusal stages nothing, in any file, and has the documented exit code: 3
//!   for a place, a check or a bad program, 4 for a conflict.
//! - An accepted program gives the bytes of a plain splice model.

use super::{ABSENT, File, PATH, Place, Target, arg, delete_text, exec_on, file_strategy};
use super::{join_lines, printed, render_place, render_target, with_lines};
use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::Workspace;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::ops::Range;
use tx_domain::protocol::Response;
use tx_lang::Verb;

const OTHER: &str = "g.txt";

/// Cases that run two programs or write two files cost about four plain ones, so
/// they take a quarter of the configured count to stay inside the time budget.
fn scaled_config() -> ProptestConfig {
    let base = ProptestConfig::default();
    ProptestConfig {
        cases: (base.cases / 4).max(32),
        ..base
    }
}

// ---- overlap: calls against each other --------------------------------------

/// Lines are 1-based and inclusive; a gap counts from 0, so gap 0 is above line 1.
#[derive(Clone, Debug)]
enum Op {
    Replace {
        span: (usize, usize),
        with: Vec<String>,
        spell: usize,
    },
    Delete {
        span: (usize, usize),
        spell: usize,
    },
    Insert {
        gap: usize,
        with: Vec<String>,
        spell: usize,
    },
    Move {
        span: (usize, usize),
        gap: usize,
        spell: usize,
    },
}

/// What an op touches, in 0-based half-open terms: lines it takes out, or a gap.
#[derive(Clone, Debug)]
enum Piece {
    Lines(Range<usize>),
    Gap(usize),
}

impl Op {
    fn pieces(&self) -> Vec<Piece> {
        match self {
            Op::Replace { span, .. } | Op::Delete { span, .. } => {
                vec![Piece::Lines(span.0 - 1..span.1)]
            }
            Op::Insert { gap, .. } => vec![Piece::Gap(*gap)],
            Op::Move { span, gap, .. } => {
                vec![Piece::Lines(span.0 - 1..span.1), Piece::Gap(*gap)]
            }
        }
    }
}

fn pieces_collide(first: &Piece, second: &Piece) -> bool {
    match (first, second) {
        (Piece::Lines(one), Piece::Lines(two)) => one.start < two.end && two.start < one.end,
        (Piece::Gap(one), Piece::Gap(two)) => one == two,
        (Piece::Lines(lines), Piece::Gap(gap)) | (Piece::Gap(gap), Piece::Lines(lines)) => {
            lines.start < *gap && *gap < lines.end
        }
    }
}

fn conflict(pieces: &[Piece]) -> bool {
    for (index, first) in pieces.iter().enumerate() {
        for second in &pieces[index + 1..] {
            if pieces_collide(first, second) {
                return true;
            }
        }
    }
    false
}

fn all_pieces(ops: &[Op]) -> Vec<Piece> {
    ops.iter().flat_map(Op::pieces).collect()
}

fn mark(removed: &mut [bool], span: (usize, usize)) {
    for slot in &mut removed[span.0 - 1..span.1] {
        *slot = true;
    }
}

/// The file after ops that do not conflict. At one position the added lines come
/// first, then the replacement, then the line itself when it stays.
fn expected(file: &File, ops: &[Op]) -> String {
    let count = file.lines.len();
    let mut removed = vec![false; count];
    let mut added: Vec<Vec<String>> = vec![Vec::new(); count + 1];
    let mut replacement: Vec<Vec<String>> = vec![Vec::new(); count];
    for op in ops {
        match op {
            Op::Replace { span, with, .. } => {
                mark(&mut removed, *span);
                replacement[span.0 - 1] = with.clone();
            }
            Op::Delete { span, .. } => mark(&mut removed, *span),
            Op::Insert { gap, with, .. } => added[*gap].extend(with.iter().cloned()),
            Op::Move { span, gap, .. } => {
                mark(&mut removed, *span);
                added[*gap].extend(file.lines[span.0 - 1..span.1].iter().cloned());
            }
        }
    }
    let mut lines = Vec::new();
    for position in 0..=count {
        lines.extend(added[position].iter().cloned());
        if position < count {
            lines.extend(replacement[position].iter().cloned());
            if !removed[position] {
                lines.push(file.lines[position].clone());
            }
        }
    }
    join_lines(&lines, file.eol, file.final_eol)
}

fn span_target(span: (usize, usize), spell: usize) -> Target {
    if span.0 < span.1 && spell.is_multiple_of(2) {
        Target::Span(span.0, span.1)
    } else {
        Target::Old(span.0, span.1)
    }
}

/// A place at a gap, spelled in one of the ways the notation has for it.
fn place_at(gap: usize, count: usize, spell: usize) -> Place {
    let mut spellings = Vec::new();
    if gap == 0 {
        spellings.push(Place::Top);
    }
    if gap == count {
        spellings.push(Place::Bottom);
    }
    if gap < count {
        spellings.push(Place::Before(gap + 1));
    }
    if gap > 0 {
        spellings.push(Place::After(gap));
    }
    spellings[spell % spellings.len()]
}

fn render_op(file: &File, op: &Op) -> Verb {
    let count = file.lines.len();
    let path = arg(PATH.to_string());
    let target = |span, spell| render_target(file, span_target(span, spell));
    let place = |gap, spell| render_place(file, place_at(gap, count, spell));
    match op {
        Op::Replace { span, with, spell } => Verb::Replace {
            file: path,
            target: target(*span, *spell),
            new: arg(with.clone()),
        },
        Op::Delete { span, spell } => Verb::Delete {
            file: path,
            target: target(*span, *spell),
        },
        Op::Insert { gap, with, spell } => Verb::Insert {
            file: path,
            place: place(*gap, *spell),
            new: arg(with.clone()),
        },
        Op::Move { span, gap, spell } => Verb::Move {
            file: path,
            target: target(*span, *spell),
            to: None,
            place: place(*gap, *spell / 2),
        },
    }
}

fn render_ops(file: &File, ops: &[Op]) -> String {
    printed(ops.iter().map(|op| render_op(file, op)).collect())
}

/// Raw choices; positions are reduced to the file later, so shrinking stays valid.
#[derive(Clone, Debug)]
struct OpSeed {
    kind: usize,
    start: usize,
    length: usize,
    gap: usize,
    spell: usize,
    with: Vec<String>,
}

fn op_seed() -> impl Strategy<Value = OpSeed> {
    (
        0usize..4,
        0usize..6,
        1usize..=3,
        0usize..7,
        0usize..8,
        with_lines(),
    )
        .prop_map(|(kind, start, length, gap, spell, with)| OpSeed {
            kind,
            start,
            length,
            gap,
            spell,
            with,
        })
}

fn op_from(seed: &OpSeed, count: usize) -> Op {
    let start = seed.start % count + 1;
    let span = (start, (start + seed.length - 1).min(count));
    let gap = seed.gap % (count + 1);
    let spell = seed.spell;
    let with = seed.with.clone();
    match seed.kind {
        0 => Op::Replace { span, with, spell },
        1 => Op::Delete { span, spell },
        2 => Op::Insert { gap, with, spell },
        _ => Op::Move { span, gap, spell },
    }
}

/// A short file, so that generated calls often meet.
fn small_file() -> impl Strategy<Value = File> {
    file_strategy().prop_map(|mut file| {
        file.lines.truncate(6);
        file
    })
}

fn overlap_case() -> impl Strategy<Value = (File, Vec<Op>)> {
    (small_file(), prop::collection::vec(op_seed(), 2..=3)).prop_map(|(file, seeds)| {
        let count = file.lines.len();
        let ops = seeds.iter().map(|seed| op_from(seed, count)).collect();
        (file, ops)
    })
}

proptest! {
    #[test]
    fn overlapping_calls_are_refused_and_the_rest_accepted(
        (file, ops) in overlap_case()
    ) {
        let program = render_ops(&file, &ops);
        let (workspace, response) = exec_on(&file, &program);
        if conflict(&all_pieces(&ops)) {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes(), "{}", program);
        } else {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), expected(&file, &ops), "{}", program);
        }
    }
}

/// The edges by hand, so a planted off-by-one has a short, readable catch.
#[test]
fn spans_that_touch_are_accepted_and_spans_that_share_a_line_are_refused() {
    let file = File::from_text("k01 a\nk02 b\nk03 c\nk04 d\n");
    let delete = |start: usize, end: usize| Op::Delete {
        span: (start, end),
        spell: 1,
    };
    let cases = [
        (vec![delete(1, 2), delete(3, 4)], 0),
        (vec![delete(1, 2), delete(2, 3)], 3),
        (vec![delete(2, 2), delete(2, 2)], 3),
        (vec![delete(1, 3), delete(2, 2)], 3),
        (vec![delete(3, 4), delete(1, 3)], 3),
    ];
    for (ops, code) in cases {
        let program = render_ops(&file, &ops);
        let (_workspace, response) = exec_on(&file, &program);
        assert_eq!(response.exit_code, code, "{program}\n{}", response.output);
        assert_eq!(
            code == 3,
            response.output.contains("--> program:"),
            "{}",
            response.output
        );
    }
}

/// Gap 1 is above line 2 and gap 3 is below line 3: both are edges of 2..3.
/// Gap 2 sits between the two lines that the span takes out.
#[test]
fn a_place_at_the_edge_of_a_span_is_accepted_and_one_inside_is_refused() {
    let file = File::from_text("k01 a\nk02 b\nk03 c\nk04 d\n");
    let span = Op::Delete {
        span: (2, 3),
        spell: 1,
    };
    for gap in 0..=4 {
        let insert = Op::Insert {
            gap,
            with: vec!["new".to_string()],
            spell: 0,
        };
        let program = render_ops(&file, &[span.clone(), insert]);
        let (_workspace, response) = exec_on(&file, &program);
        let code = if gap == 2 { 3 } else { 0 };
        assert_eq!(
            response.exit_code, code,
            "gap {gap}\n{program}\n{}",
            response.output
        );
        assert_eq!(
            code == 3,
            response.output.contains("--> program:"),
            "{}",
            response.output
        );
    }
}

#[test]
fn a_move_into_its_own_source_is_refused_and_to_its_edge_is_accepted() {
    let file = File::from_text("k01 a\nk02 b\nk03 c\nk04 d\n");
    for gap in 0..=4 {
        let ops = [Op::Move {
            span: (2, 3),
            gap,
            spell: 0,
        }];
        let program = render_ops(&file, &ops);
        let (workspace, response) = exec_on(&file, &program);
        let code = if gap == 2 { 3 } else { 0 };
        assert_eq!(
            response.exit_code, code,
            "gap {gap}\n{program}\n{}",
            response.output
        );
        if code == 3 {
            assert_nothing_staged(&workspace);
        } else {
            assert_eq!(text(&workspace, PATH), expected(&file, &ops), "gap {gap}");
        }
    }
}

// ---- quoted lines: how many places -------------------------------------------------

/// Lines from a small pool, so that quoted lines are often in several places.
const POOL: [&str; 4] = ["a", "b", "", "  a"];

fn pool_lines(count: Range<usize>) -> impl Strategy<Value = Vec<String>> {
    let line = prop::sample::select(POOL.to_vec()).prop_map(str::to_string);
    prop::collection::vec(line, count)
}

fn pool_file() -> impl Strategy<Value = File> {
    pool_lines(1..9).prop_map(|lines| File {
        lines,
        eol: "\n",
        final_eol: true,
    })
}

fn places(lines: &[String], want: &[String]) -> Vec<usize> {
    (0..lines.len())
        .filter(|at| lines[*at..].starts_with(want))
        .collect()
}

fn without(file: &File, range: Range<usize>) -> String {
    let mut lines = file.lines.clone();
    lines.drain(range);
    join_lines(&lines, file.eol, file.final_eol)
}

/// The text of a file that the failed program may never have loaded; the disk is
/// untouched until a commit, so the original bytes stand for it.
fn current(workspace: &Workspace<MemStore>, path: &str, original: &str) -> String {
    match workspace.buffers.get(std::path::Path::new(path)) {
        Some(buffer) => String::from_utf8(buffer.to_bytes()).unwrap(),
        None => original.to_string(),
    }
}

/// A refusal has an allowed exit code, stages nothing, and is a diagnostic that
/// names the program line; a bare conflict report from the buffers, which reads
/// `CONFLICT` and has no program line, would mean the check of the call missed it.
fn assert_refused(
    workspace: &Workspace<MemStore>,
    response: &Response,
    allowed: &[i32],
    context: &str,
) -> Result<(), TestCaseError> {
    let code = response.exit_code;
    prop_assert!(
        allowed.contains(&code),
        "exit {} not in {:?}\n{}",
        code,
        allowed,
        context
    );
    prop_assert!(
        response.output.contains("--> program:"),
        "no program line in\n{}\n{}",
        response.output,
        context
    );
    assert_nothing_staged(workspace);
    Ok(())
}

proptest! {
    #[test]
    fn old_must_be_in_exactly_one_place(file in pool_file(), old in pool_lines(1..3)) {
        let program = printed(vec![Verb::Delete {
            file: arg(PATH.to_string()),
            target: tx_lang::Target::Old(arg(old.clone())),
        }]);
        let (workspace, response) = exec_on(&file, &program);
        if let [only] = places(&file.lines, &old)[..] {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), without(&file, only..only + old.len()));
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes());
        }
    }

    #[test]
    fn a_span_needs_one_start_and_an_end_below_it(
        file in pool_file(),
        start in pool_lines(1..3),
        end in pool_lines(1..3),
    ) {
        let program = printed(vec![Verb::Delete {
            file: arg(PATH.to_string()),
            target: tx_lang::Target::Span {
                start: arg(start.clone()),
                end: arg(end.clone()),
            },
        }]);
        let (workspace, response) = exec_on(&file, &program);
        let blank = end.iter().all(|line| line.trim().is_empty());
        let span = match places(&file.lines, &start)[..] {
            [at] if !blank => places(&file.lines, &end)
                .into_iter()
                .find(|below| *below >= at + start.len())
                .map(|below| at..below + end.len()),
            _ => None,
        };
        if let Some(span) = span {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), without(&file, span));
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes());
        }
    }
}

#[test]
fn a_file_changed_on_disk_after_staging_is_refused_with_4() {
    let file = File::from_text("k01 a\nk02 b\nk03 c\n");
    let (mut workspace, disk) = setup(&[(PATH, &file.bytes())]);
    let delete = |line: &str| printed(vec![delete_text(PATH, line)]);
    assert_eq!(run(&mut workspace, &delete("k01 a")).exit_code, 0);
    disk.lock()
        .unwrap()
        .insert(PATH.into(), b"k01 a\nk02 b\nk03 c\nk04 d\n".to_vec());
    let response = run(&mut workspace, &delete("k03 c"));
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_eq!(workspace.tx_log.len(), 1);
    assert_eq!(text(&workspace, PATH), "k02 b\nk03 c\n");
}

// ---- create ------------------------------------------------------------------------

fn create(path: &str, lines: &[String]) -> Verb {
    Verb::Create {
        file: arg(path.to_string()),
        new: arg(lines.to_vec()),
    }
}

proptest! {
    #[test]
    fn create_needs_a_path_that_no_file_has(
        file in file_strategy(),
        content in prop::collection::vec("[a-z]{1,6}", 1..=3),
        scenario in 0usize..6,
    ) {
        let other = File::from_text("k01 x\nk02 y\n");
        let (mut workspace, _disk) = setup(&[(PATH, &file.bytes()), (OTHER, &other.bytes())]);
        let made = format!("{}\n", content.join("\n"));
        let new = create("new.txt", &content);
        let new_again = printed(vec![new.clone()]);
        let program = printed(match scenario {
            0 => vec![create(PATH, &content)],
            1 | 3 => vec![new],
            2 => vec![new.clone(), new],
            4 => vec![new, delete_text("new.txt", "k01")],
            _ => vec![delete_text(PATH, ABSENT), create(OTHER, &content)],
        });
        let response = run(&mut workspace, &program);
        if scenario == 1 || scenario == 3 {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, "new.txt"), made.clone());
        } else {
            let allowed: &[i32] = &[3];
            assert_refused(&workspace, &response, allowed, &program)?;
            // A refused program must leave the path free for a later create.
            if scenario != 0 && scenario != 5 {
                let later = run(&mut workspace, &new_again);
                prop_assert_eq!(later.exit_code, 0, "{}\n{}", program, later.output);
            }
            prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes());
        }
        if scenario == 3 {
            let again = run(&mut workspace, &program);
            prop_assert_eq!(again.exit_code, 3, "{}", again.output);
            prop_assert_eq!(text(&workspace, "new.txt"), made);
            prop_assert_eq!(workspace.tx_log.len(), 1);
        }
    }
}

// ---- several files -------------------------------------------------------------------

proptest! {
    #![proptest_config(scaled_config())]

    /// Each call resolves or none stages, in any file.
    #[test]
    fn one_failing_call_stages_nothing_in_any_file(
        first in small_file(),
        second in small_file(),
        missing in any::<bool>(),
    ) {
        let (mut workspace, _disk) = setup(&[(PATH, &first.bytes()), (OTHER, &second.bytes())]);
        let (path, line) = if missing {
            ("zz.txt", second.lines[0].as_str())
        } else {
            (OTHER, ABSENT)
        };
        let program = printed(vec![delete_text(PATH, &first.lines[0]), delete_text(path, line)]);
        let response = run(&mut workspace, &program);
        assert_refused(&workspace, &response, &[3], &program)?;
        prop_assert_eq!(current(&workspace, PATH, &first.bytes()), first.bytes());
        prop_assert_eq!(current(&workspace, OTHER, &second.bytes()), second.bytes());
    }
}

#[test]
fn a_file_named_twice_in_one_pattern_is_a_bad_program() {
    let file = File::from_text("k01 a\nk02 b\n");
    let program = "replace(\n    files=[\"f.txt\", \"f.txt\"],\n    find=r\"\"\"k\"\"\",\n    new=r\"\"\"m\"\"\",\n)\nstage()\n";
    let (workspace, response) = exec_on(&file, program);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_nothing_staged(&workspace);
}

// ---- pattern replace: every file and the groups ---------------------------------------

/// Lines of the letters a and b (and one multi-byte letter), in either line end, so that short patterns match often. The first
/// line always holds "ab", so every group case has a match.
fn pattern_file() -> impl Strategy<Value = File> {
    let rows = prop::collection::vec(prop::collection::vec("[abé]{1,3}", 0..=3), 1..=8);
    (rows, any::<bool>(), any::<bool>()).prop_map(|(rows, final_eol, crlf)| {
        let mut lines = Vec::new();
        for (index, words) in rows.iter().enumerate() {
            let lead = if index == 0 { " ab" } else { "" };
            let line = format!("{}{lead} {}", File::token(index + 1), words.join(" "));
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

const LITERALS: [&str; 6] = ["a", "b", "ab", "k0", "k", "é"];

fn matches_program(paths: &[&str], find: &str, new: &str) -> String {
    let files = paths.iter().map(|path| arg((*path).to_string()));
    printed(vec![Verb::ReplaceMatches {
        files: files.collect(),
        find: arg(find.to_string()),
        new: arg(new.to_string()),
    }])
}

/// The bytes after replacing a literal in every line, and the number of
/// replacements.
fn replaced(file: &File, pattern: &str, with: &str) -> (String, usize) {
    let mut lines = file.lines.clone();
    let mut total = 0;
    for line in &mut lines {
        total += line.matches(pattern).count();
        *line = line.replace(pattern, with);
    }
    (join_lines(&lines, file.eol, file.final_eol), total)
}

/// The text of group k when the pattern matched "ab" as (a)(b); 0 is the match.
fn group_text(group: usize) -> &'static str {
    ["ab", "a", "b"][group.min(2)]
}

proptest! {
    #![proptest_config(scaled_config())]

    /// Each listed file must have a match, and the reply counts each file.
    #[test]
    fn every_file_of_a_pattern_needs_a_match(
        first in pattern_file(),
        second in pattern_file(),
        literal in 0usize..6,
    ) {
        let (mut workspace, _disk) = setup(&[(PATH, &first.bytes()), (OTHER, &second.bytes())]);
        let pattern = LITERALS[literal];
        let (first_text, first_count) = replaced(&first, pattern, "X");
        let (second_text, second_count) = replaced(&second, pattern, "X");
        let program = matches_program(&[PATH, OTHER], pattern, "X");
        let response = run(&mut workspace, &program);
        if first_count > 0 && second_count > 0 {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            let counts = format!("({PATH} {first_count}, {OTHER} {second_count})");
            prop_assert!(response.output.contains(&counts), "{}", response.output);
            prop_assert_eq!(text(&workspace, PATH), first_text);
            prop_assert_eq!(text(&workspace, OTHER), second_text);
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &first.bytes()), first.bytes());
            prop_assert_eq!(current(&workspace, OTHER, &second.bytes()), second.bytes());
        }
    }

    /// A group the pattern lacks is a bad program. ${k} and $k name group k;
    /// $1_x reads as group 1 and the text "_x", so it needs group 1.
    #[test]
    fn pattern_groups_must_exist_in_the_pattern(
        file in pattern_file(),
        shape in 0usize..3,
        form in 0usize..4,
        group in 0usize..4,
    ) {
        let (pattern, groups) = [("ab", 0), ("(a)b", 1), ("(a)(b)", 2)][shape];
        let known = (group <= groups).then(|| group_text(group).to_string());
        let (template, produced) = match form {
            0 => (format!("<${{{group}}}>"), known),
            1 => ("<$1_x>".to_string(), (groups >= 1).then(|| format!("{}_x", group_text(1)))),
            2 => ("<$$>".to_string(), Some("$".to_string())),
            _ => (format!("<${group}>"), known),
        };
        let wrapped = produced.map(|inner| format!("<{inner}>"));
        let (want, _) = replaced(&file, "ab", wrapped.as_deref().unwrap_or(""));
        let program = matches_program(&[PATH], pattern, &template);
        let (workspace, response) = exec_on(&file, &program);
        if wrapped.is_some() {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), want, "{}", program);
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes());
        }
    }
}

// ---- generator health -----------------------------------------------------------------

#[test]
fn generator_health_of_the_refusal_cases() {
    let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &[11; 32]);
    let config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, rng);
    let overlap = overlap_case();
    let mut free = 0;
    for _ in 0..1000 {
        let (file, ops) = overlap.new_tree(&mut runner).unwrap().current();
        let program = render_ops(&file, &ops);
        let (_workspace, response) = exec_on(&file, &program);
        let conflicting = conflict(&all_pieces(&ops));
        assert_eq!(
            response.exit_code == 0,
            !conflicting,
            "{program}\n{}",
            response.output
        );
        free += usize::from(!conflicting);
    }
    let quoted = (pool_file(), pool_lines(1..3));
    let mut unique = 0;
    for _ in 0..1000 {
        let (file, old) = quoted.new_tree(&mut runner).unwrap().current();
        unique += usize::from(places(&file.lines, &old).len() == 1);
    }
    eprintln!("overlap: {free} conflict-free of 1000; {unique} of 1000 quotes in one place");
    assert!((250..=750).contains(&free), "conflict-free {free}");
    assert!(
        (100..=750).contains(&unique),
        "quotes in one place {unique}"
    );
}
