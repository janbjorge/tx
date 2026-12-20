//! Programs that tx must refuse, and programs at the edge that it must accept.
//!
//! The oracle is the documented rule set (docs/exec.md), written here from the
//! rules and not from the implementation:
//!
//! - Two statements cannot take out a common line, add lines at the same place,
//!   or put a place strictly inside lines that another statement takes out (a
//!   move included, against its own source). A place at the edge of a span is fine.
//! - A refusal stages nothing, in any file, and has the documented exit code: 3
//!   for a selection, a check or a bad program, 4 for a conflict.
//! - An accepted program gives the bytes of a plain splice model.

use super::{ABSENT, File, PATH, Target, exec_on, file_strategy, join_lines, target_fields};
use super::{with_field, with_lines};
use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::Workspace;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::ops::Range;
use tx_domain::protocol::Response;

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

// ---- overlap: statements against each other --------------------------------------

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
    if span.0 == span.1 && spell.is_multiple_of(2) {
        Target::Line(span.0)
    } else {
        Target::Lines(span.0, span.1)
    }
}

/// A place at a gap, spelled in one of the ways the notation has for it.
fn place_text(gap: usize, count: usize, spell: usize) -> String {
    let mut spellings: Vec<String> = Vec::new();
    if gap == 0 {
        spellings.push(field("place", "before first line"));
    }
    if gap == count {
        spellings.push(field("place", "after last line"));
    }
    if gap < count {
        let token = File::token(gap + 1);
        spellings.push(field("place", "before line") + &field("where", &token));
        spellings.push(
            field("place", &format!("before lines {0}..{0}", gap + 1))
                + &field("first", &token)
                + &field("last", &token),
        );
    }
    if gap > 0 {
        let token = File::token(gap);
        spellings.push(field("place", "after line") + &field("where", &token));
        spellings.push(
            field("place", &format!("after lines {gap}..{gap}"))
                + &field("first", &token)
                + &field("last", &token),
        );
    }
    let pick = spell % spellings.len();
    spellings.swap_remove(pick)
}

fn render_op(op: &Op, count: usize) -> String {
    let head = field("file", PATH);
    match op {
        Op::Replace { span, with, spell } => format!(
            "replace\n{head}{}{}",
            target_fields(span_target(*span, *spell)),
            with_field(with)
        ),
        Op::Delete { span, spell } => {
            format!(
                "delete\n{head}{}",
                target_fields(span_target(*span, *spell))
            )
        }
        Op::Insert { gap, with, spell } => format!(
            "insert\n{head}{}{}",
            place_text(*gap, count, *spell),
            with_field(with)
        ),
        Op::Move { span, gap, spell } => format!(
            "move\n{head}{}{}{}",
            target_fields(span_target(*span, *spell)),
            field("to", PATH),
            place_text(*gap, count, *spell / 2)
        ),
    }
}

fn render_ops(ops: &[Op], count: usize) -> String {
    let statements: Vec<String> = ops.iter().map(|op| render_op(op, count)).collect();
    format!("{}end\n", statements.join("\n"))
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

/// A short file, so that generated statements often meet.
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
    fn overlapping_statements_are_refused_and_the_rest_accepted(
        (file, ops) in overlap_case()
    ) {
        let program = render_ops(&ops, file.lines.len());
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
        let program = render_ops(&ops, 4);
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
        let program = render_ops(&[span.clone(), insert], 4);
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
        let program = render_ops(&ops, 4);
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

// ---- selectors: where, first, last, line numbers -----------------------------------

fn field(name: &str, value: &str) -> String {
    format!("  {name}\n    | {value}\n")
}

/// Texts that hit one line, many lines, or none, depending on the file.
fn where_text(choice: usize) -> String {
    match choice % 18 {
        index @ 0..=11 => File::token(index + 1),
        12 => "k".to_string(),
        13 => "k0".to_string(),
        14 => "k1".to_string(),
        15 => ABSENT.to_string(),
        16 => "a".to_string(),
        _ => "e".to_string(),
    }
}

fn anchor_text(choice: usize, line: usize) -> String {
    match choice % 5 {
        0 => File::token(line),
        1 => File::token(line + 1),
        2 => "k".to_string(),
        3 => String::new(),
        _ => ABSENT.to_string(),
    }
}

/// An empty anchor holds in a line that is empty or only white space; any other
/// anchor holds in a line that contains it.
fn anchor_holds(line: &str, anchor: &str) -> bool {
    if anchor.is_empty() {
        line.trim().is_empty()
    } else {
        line.contains(anchor)
    }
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
/// `CONFLICT` and has no program line, would mean the statement check missed it.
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
    fn where_must_locate_exactly_one_line(file in file_strategy(), choice in 0usize..18) {
        let needle = where_text(choice);
        let program = format!(
            "delete\n{}{}{}end\n",
            field("file", PATH),
            field("target", "line"),
            field("where", &needle)
        );
        let (workspace, response) = exec_on(&file, &program);
        let hits: Vec<usize> = (0..file.lines.len())
            .filter(|index| file.lines[*index].contains(&needle))
            .collect();
        // Several hits resolve only when exactly one of them is the whole text.
        let whole: Vec<usize> = hits
            .iter()
            .copied()
            .filter(|index| file.lines[*index].trim() == needle.trim())
            .collect();
        let picked = match (&hits[..], &whole[..]) {
            ([only], _) => Some(*only),
            (_, [only]) if !needle.trim().is_empty() => Some(*only),
            _ => None,
        };
        if let Some(only) = picked {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), without(&file, only..only + 1));
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes());
        }
    }

    #[test]
    fn a_span_needs_a_forward_range_and_matching_ends(
        file in blanked_file(),
        start in 0usize..14,
        reach in 0usize..6,
        first in prop::sample::select(vec![0usize, 0, 0, 0, 0, 1, 2, 3, 4]),
        last in prop::sample::select(vec![0usize, 0, 0, 0, 0, 1, 2, 3, 4]),
    ) {
        // reach 0 makes the span run backwards by one line.
        let end = (start + reach).saturating_sub(1);
        let (first_text, last_text) = (anchor_text(first, start), anchor_text(last, end));
        let program = format!(
            "delete\n{}{}{}{}end\n",
            field("file", PATH),
            field("target", &format!("lines {start}..{end}")),
            field("first", &first_text),
            field("last", &last_text)
        );
        let (workspace, response) = exec_on(&file, &program);
        let count = file.lines.len();
        if start == 0 || start > end {
            assert_refused(&workspace, &response, &[3], &program)?;
        } else if end > count
            || !anchor_holds(&file.lines[start - 1], &first_text)
            || !anchor_holds(&file.lines[end - 1], &last_text)
        {
            assert_refused(&workspace, &response, if end > count { &[4] } else { &[3] }, &program)?;
        } else {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), without(&file, start - 1..end));
            return Ok(());
        }
        prop_assert_eq!(current(&workspace, PATH, &file.bytes()), file.bytes());
    }
}

/// Some lines are empty or white space only, so that an empty anchor can hold.
fn blanked_file() -> impl Strategy<Value = File> {
    (file_strategy(), prop::collection::vec(0usize..4, 12)).prop_map(|(mut file, marks)| {
        for (line, mark) in file.lines.iter_mut().zip(marks) {
            match mark {
                1 => line.clear(),
                2 => *line = " \t".to_string(),
                _ => {}
            }
        }
        // An empty last line with no line end would not be a line at all.
        if file.lines.last().is_some_and(String::is_empty) {
            file.final_eol = true;
        }
        file
    })
}

// ---- versions: a span written from an older read -----------------------------------

fn stale_case() -> impl Strategy<Value = (File, Op, (usize, usize), bool)> {
    (
        small_file(),
        op_seed(),
        0usize..6,
        1usize..=3,
        any::<bool>(),
    )
        .prop_map(|(file, mut seed, start, length, versioned)| {
            let count = file.lines.len();
            seed.kind %= 3;
            let first_edit = op_from(&seed, count);
            let start = start % count + 1;
            (
                file,
                first_edit,
                (start, (start + length - 1).min(count)),
                versioned,
            )
        })
}

fn lines_of(bytes: &str) -> Vec<String> {
    bytes
        .split_terminator('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

proptest! {
    #![proptest_config(scaled_config())]

    /// With @v1 the span rebases past an edit that leaves its lines alone and is
    /// refused when the edit touches them. Without a version it is refused unless
    /// the lines at those numbers are the same as before the edit.
    #[test]
    fn a_span_from_an_older_read_rebases_or_is_refused(
        (file, first_edit, span, versioned) in stale_case()
    ) {
        let (mut workspace, _disk) = setup(&[(PATH, &file.bytes())]);
        let setup_program = render_ops(std::slice::from_ref(&first_edit), file.lines.len());
        let staged = run(&mut workspace, &setup_program);
        prop_assert_eq!(staged.exit_code, 0, "{}", staged.output);
        let after_first = text(&workspace, PATH);
        let version = if versioned { "@v1" } else { "" };
        let program = format!(
            "delete\n{}{}end\n",
            field("file", &format!("{PATH}{version}")),
            target_fields(Target::Lines(span.0, span.1))
        );
        let response = run(&mut workspace, &program);
        let delete = Op::Delete { span, spell: 1 };
        let mut pieces = first_edit.pieces();
        pieces.extend(delete.pieces());
        let now = File {
            lines: lines_of(&after_first),
            final_eol: after_first.ends_with('\n'),
            ..file.clone()
        };
        let accept = if versioned {
            !conflict(&pieces)
        } else {
            now.lines.get(span.0 - 1..span.1) == Some(&file.lines[span.0 - 1..span.1])
        };
        if accept {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            let want = if versioned {
                expected(&file, &[first_edit, delete])
            } else {
                without(&now, span.0 - 1..span.1)
            };
            prop_assert_eq!(text(&workspace, PATH), want, "{}", program);
        } else {
            prop_assert!(matches!(response.exit_code, 3 | 4), "{}\n{}", program, response.output);
            prop_assert_eq!(workspace.tx_log.len(), 1);
            prop_assert_eq!(text(&workspace, PATH), after_first);
        }
    }
}

#[test]
fn a_version_from_the_future_is_refused() {
    let file = File::from_text("k01 a\nk02 b\n");
    let program = "delete\n  file\n    | f.txt@v9\n  target\n    | lines 1..1\n  first\n    | k01\n  last\n    | k01\nend\n";
    let (workspace, response) = exec_on(&file, program);
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_nothing_staged(&workspace);
}

#[test]
fn a_file_changed_on_disk_after_staging_is_refused_with_4() {
    let file = File::from_text("k01 a\nk02 b\nk03 c\n");
    let (mut workspace, disk) = setup(&[(PATH, &file.bytes())]);
    let delete = "delete\n  file\n    | f.txt\n  target\n    | line\n  where\n    | k01\nend\n";
    assert_eq!(run(&mut workspace, delete).exit_code, 0);
    disk.lock()
        .unwrap()
        .insert(PATH.into(), b"k01 a\nk02 b\nk03 c\nk04 d\n".to_vec());
    let again = "delete\n  file\n    | f.txt\n  target\n    | line\n  where\n    | k03\nend\n";
    let response = run(&mut workspace, again);
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_eq!(workspace.tx_log.len(), 1);
    assert_eq!(text(&workspace, PATH), "k02 b\nk03 c\n");
}

// ---- create ------------------------------------------------------------------------

fn create_statement(path: &str, lines: &[String]) -> String {
    format!("create\n{}{}", field("file", path), with_field(lines))
}

fn delete_first(path: &str) -> String {
    format!(
        "delete\n{}{}{}",
        field("file", path),
        field("target", "line"),
        field("where", "k01")
    )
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
        let new = create_statement("new.txt", &content);
        let new_again = format!("{new}end\n");
        let program = match scenario {
            0 => create_statement(PATH, &content),
            1 | 3 => new,
            2 => format!("{new}\n{new}"),
            4 => format!("{new}\n{}", delete_first("new.txt")),
            _ => format!("{}\n{}", delete_first(PATH), create_statement(OTHER, &content)),
        };
        let program = format!("{program}end\n");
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

// ---- several files in one statement -------------------------------------------------

fn without_hit(file: &File, needle: &str) -> String {
    let mut lines = file.lines.clone();
    lines.retain(|line| !line.contains(needle));
    join_lines(&lines, file.eol, file.final_eol)
}

proptest! {
    #![proptest_config(scaled_config())]

    /// Each listed file must locate the line once; if one does not, no file changes.
    #[test]
    fn one_failing_path_stages_nothing_in_any_file(
        first in small_file(),
        second in small_file(),
        choice in 0usize..18,
        missing in any::<bool>(),
    ) {
        let (mut workspace, _disk) = setup(&[(PATH, &first.bytes()), (OTHER, &second.bytes())]);
        // The first token exists once in the first file, so a missing path is the only fault.
        let needle = if missing { File::token(1) } else { where_text(choice) };
        let second_path = if missing { "zz.txt" } else { OTHER };
        let program = format!(
            "delete\n  file\n    | {PATH}\n    | {second_path}\n{}{}end\n",
            field("target", "line"),
            field("where", &needle)
        );
        let response = run(&mut workspace, &program);
        let once = |file: &File| file.lines.iter().filter(|line| line.contains(&needle)).count() == 1;
        if missing {
            assert_refused(&workspace, &response, &[3], &program)?;
        } else if once(&first) && once(&second) {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(workspace.tx_log.len(), 1);
            prop_assert_eq!(text(&workspace, PATH), without_hit(&first, &needle));
            prop_assert_eq!(text(&workspace, OTHER), without_hit(&second, &needle));
            return Ok(());
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
        }
        prop_assert_eq!(current(&workspace, PATH, &first.bytes()), first.bytes());
        prop_assert_eq!(current(&workspace, OTHER, &second.bytes()), second.bytes());
    }
}

#[test]
fn a_file_named_twice_in_one_statement_is_a_bad_program() {
    let file = File::from_text("k01 a\nk02 b\n");
    for second in ["f.txt", "f.txt@v1"] {
        let program = format!(
            "delete\n  file\n    | f.txt\n    | {second}\n  target\n    | line\n  where\n    | k02\nend\n"
        );
        let (workspace, response) = exec_on(&file, &program);
        assert_eq!(response.exit_code, 3, "{second}\n{}", response.output);
        assert_nothing_staged(&workspace);
    }
}

// ---- sub: the count and the groups ---------------------------------------------------

/// Lines of the letters a and b (and one multi-byte letter), in either line end, so that short patterns match often. The first
/// line always holds "ab", so every group case has a match.
fn sub_file() -> impl Strategy<Value = File> {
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

fn sub_statement(paths: &[&str], scope: &str, find: &str, with: &str, count: usize) -> String {
    let files: String = paths
        .iter()
        .map(|path| ["    | ", *path, "\n"].concat())
        .collect();
    format!(
        "sub\n  file\n{files}{scope}{}{}{}end\n",
        field("find", find),
        field("with", with),
        field("expect", &count.to_string())
    )
}

/// The bytes after replacing a literal in every line (or the first only), and the
/// number of replacements.
fn replaced(file: &File, pattern: &str, with: &str, only_first: bool) -> (String, usize) {
    let mut lines = file.lines.clone();
    let mut total = 0;
    for (index, line) in lines.iter_mut().enumerate() {
        if only_first && index > 0 {
            break;
        }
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

    /// expect is the exact total over all listed files; any other number stages nothing.
    #[test]
    fn sub_expect_must_equal_the_real_count(
        first in sub_file(),
        second in sub_file(),
        both in any::<bool>(),
        literal in 0usize..6,
        slack in prop::sample::select(vec![0i64, 0, 0, -2, -1, 1, 2]),
        scoped in any::<bool>(),
    ) {
        let (mut workspace, _disk) = setup(&[(PATH, &first.bytes()), (OTHER, &second.bytes())]);
        let pattern = LITERALS[literal];
        let scoped = scoped && !both;
        let paths: Vec<&str> = if both { vec![PATH, OTHER] } else { vec![PATH] };
        let (first_text, first_count) = replaced(&first, pattern, "X", scoped);
        let (second_text, second_count) = replaced(&second, pattern, "X", false);
        let total = first_count + if both { second_count } else { 0 };
        let expect = usize::try_from((i64::try_from(total).unwrap() + slack).max(1)).unwrap();
        let scope = if scoped {
            field("target", "line") + &field("where", "k01")
        } else {
            field("target", "all lines")
        };
        let program = sub_statement(&paths, &scope, pattern, "X", expect);
        let response = run(&mut workspace, &program);
        // Each listed path must hold a match, or the statement names that path and fails.
        let every_path_matches = first_count > 0 && (!both || second_count > 0);
        if expect == total && every_path_matches {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(text(&workspace, PATH), first_text);
            let want_other = if both { second_text } else { second.bytes() };
            prop_assert_eq!(current(&workspace, OTHER, &second.bytes()), want_other);
        } else {
            assert_refused(&workspace, &response, &[3], &program)?;
            prop_assert_eq!(current(&workspace, PATH, &first.bytes()), first.bytes());
            prop_assert_eq!(current(&workspace, OTHER, &second.bytes()), second.bytes());
        }
    }

    /// A group the pattern lacks is a bad program. ${k} and $k name group k;
    /// $1_x reads as group 1 and the text "_x", so it needs group 1.
    #[test]
    fn sub_groups_must_exist_in_the_pattern(
        file in sub_file(),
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
        let (want, total) = replaced(&file, "ab", wrapped.as_deref().unwrap_or(""), false);
        let program = sub_statement(&[PATH], &field("target", "all lines"), pattern, &template, total);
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
    let (mut free, mut accepted) = (0, 0);
    for _ in 0..1000 {
        let (file, ops) = overlap.new_tree(&mut runner).unwrap().current();
        let program = render_ops(&ops, file.lines.len());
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
    let spans = (
        file_strategy(),
        0usize..14,
        0usize..6,
        prop::sample::select(vec![0usize, 0, 0, 0, 0, 1, 2, 3, 4]),
        prop::sample::select(vec![0usize, 0, 0, 0, 0, 1, 2, 3, 4]),
    );
    for _ in 0..1000 {
        let (file, start, reach, first, last) = spans.new_tree(&mut runner).unwrap().current();
        let end = (start + reach).saturating_sub(1);
        let program = format!(
            "delete\n{}{}{}{}end\n",
            field("file", PATH),
            field("target", &format!("lines {start}..{end}")),
            field("first", &anchor_text(first, start)),
            field("last", &anchor_text(last, end))
        );
        accepted += usize::from(exec_on(&file, &program).1.exit_code == 0);
    }
    eprintln!("overlap: {free} conflict-free of 1000; spans: {accepted} of 1000 accepted");
    assert!((250..=750).contains(&free), "conflict-free {free}");
    assert!((20..=500).contains(&accepted), "accepted spans {accepted}");
}
