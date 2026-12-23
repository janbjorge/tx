//! Exec on realistic files: indentation, tabs, braces, repeated lines,
//! CRLF, Unicode. Anchors come from the file text, so uniqueness matters.
//!
//! A case is one or two source-like files and one to three calls: replace,
//! delete, insert or move, aimed by `old` or by `start` and `end`. The quoted
//! lines are lines of the file, so they may be in one place, in several, or in
//! none when a part or another indent was quoted. The oracle in [`expect`]
//! finds them with the documented rules and computes the result with plain Vec
//! splices:
//! - quoted lines in no place or in several, no `end` below `start`, or an
//!   `end` of only blank lines: exit 3 and nothing staged;
//! - two calls overlap, or two inserts share a place: exit 3, nothing staged;
//! - otherwise the files equal the model.
//!
//! Cases that the docs leave open (an insert inside a replaced span, a move into
//! itself) are run for panics but not compared.
//!
//! New lines are written exactly, with any indent: tx does not align them.

use super::{File, arg, join_lines, printed};
use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::Workspace;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::cmp::Reverse;
use std::ops::Range;
use std::path::{Path, PathBuf};
use tx_lang::{Lines, Verb};

const PATHS: [&str; 2] = ["a.txt", "b c.txt"];
const ABSENT: &str = "~absent~";
const INDENTS: [&str; 10] = [
    "", "", "  ", "    ", "        ", "\t", "\t\t", "\t  ", "  \t", " ",
];
const TRAILS: [&str; 6] = ["", "", "", " ", "\t", "  "];
const SNIPPETS: [&str; 24] = [
    "fn main() {",
    "}",
    "{",
    "} else {",
    "if (a[i] > (b + c)) {",
    "return foo(bar[1], {x: 1});",
    "// TODO: close } later",
    "let s = \"héllo 日本語 🚀\";",
    "#include <stdio.h>",
    ");",
    "];",
    "match x {",
    "}}",
    "{}",
    "} }",
    "x }",
    "{ x",
    "let a = b;",
    "let a = b;",
    "first { x }",
    "where {",
    "last { } }",
    "ünïcödé ñ e\u{301}",
    "end",
];
const WITH_TEXT: [&str; 8] = [
    "x",
    "}",
    "{",
    "} else {",
    "foo(a[1], {b})",
    "é日本 🚀",
    "tail }",
    "{ x",
];

// ---- the files ------------------------------------------------------------------

fn snippet() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => prop::sample::select(SNIPPETS.to_vec()).prop_map(str::to_string),
        1 => "[a-z]{1,5}( [a-z]{1,5}){0,2}",
    ]
}

/// Kind, pool pick, indent pick, trailing white space pick of one line.
type LineSpec = (u8, usize, usize, usize);

fn line_spec() -> impl Strategy<Value = LineSpec> {
    (0u8..10, 0usize..8, 0..INDENTS.len(), 0..TRAILS.len())
}

fn build_line(index: usize, spec: LineSpec, pool: &[String]) -> String {
    let (kind, pick, indent_pick, trail_pick) = spec;
    let indent = INDENTS[indent_pick];
    let trailing = TRAILS[trail_pick];
    match kind {
        // Blank lines make the paragraphs; white-space-only lines trip trim bugs.
        0 => String::new(),
        1 => format!("{indent}{trailing}"),
        // Fresh lines give anchors that are unique.
        7.. => format!("{indent}call_{index}({pick}){trailing}"),
        _ => format!("{indent}{}{trailing}", pool[pick % pool.len()]),
    }
}

fn file_strategy() -> impl Strategy<Value = File> {
    let pool = prop::collection::vec(snippet(), 3..=12);
    // One file in seven is empty: it has the only boundary orders in the docs.
    let specs = prop_oneof![
        1 => Just(Vec::new()),
        6 => prop::collection::vec(line_spec(), 1..=14),
    ];
    (pool, specs, any::<bool>(), any::<bool>()).prop_map(|(pool, specs, crlf, final_eol)| {
        let mut lines = Vec::new();
        for (index, spec) in specs.into_iter().enumerate() {
            lines.push(build_line(index, spec, &pool));
        }
        // Without a final line end, a last blank line is the line end of the one above.
        if !final_eol && lines.last().is_some_and(String::is_empty) {
            lines.pop();
            return canonical(lines, crlf, true);
        }
        canonical(lines, crlf, final_eol)
    })
}

fn canonical(lines: Vec<String>, crlf: bool, final_eol: bool) -> File {
    {
        if lines.is_empty() {
            // An empty file takes new lines with a line end after the last.
            return File {
                lines,
                eol: "\n",
                final_eol: true,
            };
        }
        // A file with no line end at all cannot be CRLF.
        let crlf = crlf && (lines.len() > 1 || final_eol);
        File {
            lines,
            eol: if crlf { "\r\n" } else { "\n" },
            final_eol,
        }
    }
}

// ---- the calls ------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Tgt {
    Old(Lines),
    Span { start: Lines, end: Lines },
}

#[derive(Clone, Debug)]
struct Spot {
    file: usize,
    tgt: Tgt,
}

/// Quoted lines with a side, or a file boundary when `anchor` is empty.
#[derive(Clone, Debug)]
struct Place {
    file: usize,
    after: bool,
    anchor: Option<Lines>,
}

#[derive(Clone, Debug)]
enum Stmt {
    Replace { spot: Spot, with: Lines },
    Delete { spot: Spot },
    Insert { place: Place, with: Lines },
    Move { spot: Spot, place: Place },
}

// ---- the oracle -----------------------------------------------------------------

/// The index of each place where the file holds all of `want`.
fn places(lines: &[String], want: &[String]) -> Vec<usize> {
    (0..lines.len())
        .filter(|at| lines[*at..].starts_with(want))
        .collect()
}

fn only_place(lines: &[String], want: &[String]) -> Option<usize> {
    match places(lines, want)[..] {
        [only] => Some(only),
        _ => None,
    }
}

/// The 0-based half-open lines that the target selects, or None when it fails.
fn locate(file: &File, tgt: &Tgt) -> Option<Range<usize>> {
    let lines = &file.lines;
    match tgt {
        Tgt::Old(old) => {
            let at = only_place(lines, old)?;
            Some(at..at + old.len())
        }
        Tgt::Span { start, end } => {
            if end.iter().all(|line| line.trim().is_empty()) {
                return None;
            }
            let at = only_place(lines, start)?;
            let found = places(lines, end)
                .into_iter()
                .find(|below| *below >= at + start.len())?;
            Some(at..found + end.len())
        }
    }
}

/// The gap between lines for an insert, counted from 0.
fn gap_of(file: &File, place: &Place) -> Option<usize> {
    let Some(anchor) = &place.anchor else {
        return Some(if place.after { file.lines.len() } else { 0 });
    };
    let at = only_place(&file.lines, anchor)?;
    Some(if place.after { at + anchor.len() } else { at })
}

struct Splice {
    file: usize,
    range: Range<usize>,
    /// On an empty file `at="bottom"` orders after `at="top"`.
    slot: u8,
    lines: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Expect {
    Files(Vec<String>),
    Rejected,
    Unspecified,
}

fn insert_splice(files: &[File], place: &Place, lines: Vec<String>) -> Option<Splice> {
    let file = &files[place.file];
    let gap = gap_of(file, place)?;
    let slot = u8::from(place.anchor.is_none() && place.after && file.lines.is_empty());
    Some(Splice {
        file: place.file,
        range: gap..gap,
        slot,
        lines,
    })
}

fn cut_splice(files: &[File], spot: &Spot, lines: Vec<String>) -> Result<Splice, Expect> {
    let range = locate(&files[spot.file], &spot.tgt).ok_or(Expect::Rejected)?;
    Ok(Splice {
        file: spot.file,
        range,
        slot: 0,
        lines,
    })
}

fn move_splices(files: &[File], spot: &Spot, place: &Place) -> Result<Vec<Splice>, Expect> {
    let source = cut_splice(files, spot, Vec::new());
    let moved = match &source {
        Ok(splice) => files[splice.file].lines[splice.range.clone()].to_vec(),
        Err(_) => Vec::new(),
    };
    let dest = insert_splice(files, place, moved).ok_or(Expect::Rejected);
    let (source, dest) = (source?, dest?);
    // A move into the span that it takes out, or onto its edge, is not documented.
    let inside = dest.range.start >= source.range.start && dest.range.start <= source.range.end;
    if source.file == dest.file && inside {
        return Err(Expect::Unspecified);
    }
    Ok(vec![source, dest])
}

/// Err(Rejected) when an anchor fails; Err(Unspecified) when the docs say nothing.
fn splices_of(files: &[File], stmt: &Stmt) -> Result<Vec<Splice>, Expect> {
    match stmt {
        Stmt::Replace { spot, with } => Ok(vec![cut_splice(files, spot, with.clone())?]),
        Stmt::Delete { spot } => Ok(vec![cut_splice(files, spot, Vec::new())?]),
        Stmt::Insert { place, with } => {
            let splice = insert_splice(files, place, with.clone()).ok_or(Expect::Rejected)?;
            Ok(vec![splice])
        }
        Stmt::Move { spot, place } => move_splices(files, spot, place),
    }
}

enum Conflict {
    None,
    Rejected,
    Unspecified,
}

fn conflict(first: &Splice, second: &Splice) -> Conflict {
    if first.file != second.file {
        return Conflict::None;
    }
    let (one, two) = (&first.range, &second.range);
    match (one.is_empty(), two.is_empty()) {
        (false, false) if one.start < two.end && two.start < one.end => Conflict::Rejected,
        (true, true) if one.start == two.start && first.slot == second.slot => Conflict::Rejected,
        (true, false) if two.start < one.start && one.start < two.end => Conflict::Unspecified,
        (false, true) if one.start < two.start && two.start < one.end => Conflict::Unspecified,
        _ => Conflict::None,
    }
}

fn expect(files: &[File], stmts: &[Stmt]) -> Expect {
    let mut splices = Vec::new();
    let mut rejected = false;
    for stmt in stmts {
        match splices_of(files, stmt) {
            Ok(mut found) => splices.append(&mut found),
            Err(Expect::Unspecified) => return Expect::Unspecified,
            Err(_) => rejected = true,
        }
    }
    if rejected {
        return Expect::Rejected;
    }
    let mut unspecified = false;
    for (index, first) in splices.iter().enumerate() {
        for second in &splices[index + 1..] {
            match conflict(first, second) {
                Conflict::Rejected => return Expect::Rejected,
                Conflict::Unspecified => unspecified = true,
                Conflict::None => {}
            }
        }
    }
    if unspecified {
        return Expect::Unspecified;
    }
    Expect::Files(apply(files, splices))
}

/// Every splice names ORIGINAL line numbers, so go bottom-up. At one position
/// the cut goes first, so an insert lands above it; a later slot lands below.
fn apply(files: &[File], mut splices: Vec<Splice>) -> Vec<String> {
    splices.sort_by_key(|splice| {
        (
            Reverse(splice.range.start),
            splice.range.is_empty(),
            Reverse(splice.slot),
        )
    });
    let mut contents: Vec<Vec<String>> = files.iter().map(|file| file.lines.clone()).collect();
    for splice in splices {
        contents[splice.file].splice(splice.range, splice.lines);
    }
    let mut texts = Vec::new();
    for (file, lines) in files.iter().zip(&contents) {
        texts.push(join_lines(lines, file.eol, file.final_eol));
    }
    texts
}

// ---- the notation ---------------------------------------------------------------

fn path(file: usize) -> tx_lang::Arg<String> {
    arg(PATHS[file].to_string())
}

fn render_target(tgt: &Tgt) -> tx_lang::Target {
    match tgt {
        Tgt::Old(old) => tx_lang::Target::Old(arg(old.clone())),
        Tgt::Span { start, end } => tx_lang::Target::Span {
            start: arg(start.clone()),
            end: arg(end.clone()),
        },
    }
}

fn render_place(place: &Place) -> tx_lang::Place {
    match &place.anchor {
        None if place.after => tx_lang::Place::Bottom,
        None => tx_lang::Place::Top,
        Some(anchor) if place.after => tx_lang::Place::After(arg(anchor.clone())),
        Some(anchor) => tx_lang::Place::Before(arg(anchor.clone())),
    }
}

fn render_stmt(stmt: &Stmt) -> Verb {
    match stmt {
        Stmt::Replace { spot, with } => Verb::Replace {
            file: path(spot.file),
            target: render_target(&spot.tgt),
            new: arg(with.clone()),
        },
        Stmt::Delete { spot } => Verb::Delete {
            file: path(spot.file),
            target: render_target(&spot.tgt),
        },
        Stmt::Insert { place, with } => Verb::Insert {
            file: path(place.file),
            place: render_place(place),
            new: arg(with.clone()),
        },
        Stmt::Move { spot, place } => Verb::Move {
            file: path(spot.file),
            target: render_target(&spot.tgt),
            to: (place.file != spot.file).then(|| path(place.file)),
            place: render_place(place),
        },
    }
}

fn render_program(stmts: &[Stmt]) -> String {
    printed(stmts.iter().map(render_stmt).collect())
}

// ---- the generator --------------------------------------------------------------

/// quality 0: absent text; 1: a part of a line or another indent; else the lines.
#[derive(Clone, Debug)]
struct QuoteSeed {
    quality: u8,
    cut: usize,
}

#[derive(Clone, Debug)]
struct SpotSeed {
    sel: u8,
    line: usize,
    extra: usize,
    other: usize,
    first: QuoteSeed,
    last: QuoteSeed,
}

#[derive(Clone, Debug)]
struct WithSeed {
    blank: bool,
    indent: usize,
    content: usize,
    trail: usize,
}

#[derive(Clone, Debug)]
struct Seed {
    kind: u8,
    file: usize,
    dest_file: usize,
    after: bool,
    target: SpotSeed,
    place: SpotSeed,
    with: Vec<WithSeed>,
}

fn quote_seed() -> impl Strategy<Value = QuoteSeed> {
    (0u8..16, 0usize..64).prop_map(|(quality, cut)| QuoteSeed { quality, cut })
}

fn spot_seed() -> impl Strategy<Value = SpotSeed> {
    (
        0u8..10,
        0usize..16,
        0usize..4,
        0usize..16,
        quote_seed(),
        quote_seed(),
    )
        .prop_map(|(sel, line, extra, other, first, last)| SpotSeed {
            sel,
            line,
            extra,
            other,
            first,
            last,
        })
}

fn with_seed() -> impl Strategy<Value = WithSeed> {
    (
        any::<bool>(),
        0..INDENTS.len(),
        0..WITH_TEXT.len(),
        0..TRAILS.len(),
    )
        .prop_map(|(blank, indent, content, trail)| WithSeed {
            blank,
            indent,
            content,
            trail,
        })
}

fn seed_strategy() -> impl Strategy<Value = Seed> {
    (
        0u8..8,
        0usize..2,
        0usize..2,
        any::<bool>(),
        spot_seed(),
        spot_seed(),
        prop::collection::vec(with_seed(), 1..=3),
    )
        .prop_map(|(kind, file, dest_file, after, target, place, with)| Seed {
            kind,
            file,
            dest_file,
            after,
            target,
            place,
            with,
        })
}

fn seeds_strategy() -> impl Strategy<Value = Vec<Seed>> {
    let count = prop_oneof![4 => Just(1usize), 3 => Just(2usize), 1 => Just(3usize)];
    count.prop_flat_map(|count| prop::collection::vec(seed_strategy(), count))
}

/// The `count` lines of the file at `top`, as the seed quotes them: exact, or
/// text that no line holds, or with the first line cut or indented.
fn quote(seed: &QuoteSeed, file: &File, top: usize, count: usize) -> Lines {
    let end = (top + count).min(file.lines.len());
    let mut lines = file.lines[top..end].to_vec();
    match seed.quality {
        0 => lines = vec![ABSENT.to_string()],
        1 if seed.cut.is_multiple_of(2) => lines[0] = format!("  {}", lines[0]),
        1 => {
            let kept = seed.cut % (lines[0].chars().count() + 1);
            lines[0] = lines[0].chars().take(kept).collect();
        }
        _ => {}
    }
    lines
}

/// The target of the seed in this file.
fn make_tgt(seed: &SpotSeed, file: &File) -> Tgt {
    let count = file.lines.len();
    if count == 0 {
        return Tgt::Old(vec![ABSENT.to_string()]);
    }
    let top = seed.line % count;
    if seed.sel.is_multiple_of(2) {
        return Tgt::Old(quote(&seed.first, file, top, seed.extra + 1));
    }
    // One end in four is any line, so that it can be above `start`.
    let bottom = if seed.other.is_multiple_of(4) {
        seed.other % count
    } else {
        (top + 1 + seed.extra).min(count - 1)
    };
    Tgt::Span {
        start: quote(&seed.first, file, top, 1 + seed.extra / 3),
        end: quote(&seed.last, file, bottom, 1),
    }
}

fn make_place(seed: &SpotSeed, after: bool, index: usize, file: &File) -> Place {
    let count = file.lines.len();
    let anchor = (seed.sel < 7).then(|| match count {
        0 => vec![ABSENT.to_string()],
        _ => quote(&seed.first, file, seed.line % count, 1 + seed.extra / 3),
    });
    Place {
        file: index,
        after,
        anchor,
    }
}

fn build_with(seeds: &[WithSeed]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut base = "";
    for (index, seed) in seeds.iter().enumerate() {
        let picked = INDENTS[seed.indent];
        if index == 0 {
            base = picked;
        } else if seed.blank {
            lines.push(String::new());
            continue;
        }
        let extra = if index == 0 { "" } else { picked };
        let trailing = TRAILS[seed.trail];
        lines.push(format!(
            "{base}{extra}{}{trailing}",
            WITH_TEXT[seed.content]
        ));
    }
    lines
}

fn build_stmt(seed: &Seed, files: &[File]) -> Stmt {
    let index = seed.file % files.len();
    let dest_index = seed.dest_file % files.len();
    let tgt = make_tgt(&seed.target, &files[index]);
    let spot = Spot { file: index, tgt };
    let place = make_place(&seed.place, seed.after, dest_index, &files[dest_index]);
    match seed.kind % 4 {
        0 => Stmt::Replace {
            spot,
            with: build_with(&seed.with),
        },
        1 => Stmt::Delete { spot },
        2 => Stmt::Insert {
            place,
            with: build_with(&seed.with),
        },
        _ => Stmt::Move { spot, place },
    }
}

fn build_stmts(files: &[File], seeds: &[Seed]) -> Vec<Stmt> {
    seeds.iter().map(|seed| build_stmt(seed, files)).collect()
}

fn case_strategy() -> impl Strategy<Value = (Vec<File>, Vec<Seed>)> {
    (
        prop::collection::vec(file_strategy(), 1..=2),
        seeds_strategy(),
    )
}

// ---- the properties -------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Accepted,
    Rejected,
    Skipped,
}

fn current(workspace: &Workspace<MemStore>, path: &str, original: &str) -> String {
    if workspace.buffers.contains_key(Path::new(path)) {
        text(workspace, path)
    } else {
        original.to_string()
    }
}

fn files_differ(
    workspace: &Workspace<MemStore>,
    bytes: &[String],
    wanted: &[String],
) -> Option<String> {
    for (index, content) in bytes.iter().enumerate() {
        let got = current(workspace, PATHS[index], content);
        if got != wanted[index] {
            return Some(format!(
                "{}: want {:?}, got {got:?}",
                PATHS[index], wanted[index]
            ));
        }
    }
    None
}

/// Runs the program on the files and compares with the oracle. Err describes a disagreement.
fn check_case(files: &[File], stmts: &[Stmt]) -> Result<Verdict, String> {
    let program = render_program(stmts);
    let bytes: Vec<String> = files.iter().map(File::bytes).collect();
    let mut entries = Vec::new();
    for (path, content) in PATHS.iter().zip(&bytes) {
        entries.push((*path, content.as_str()));
    }
    let (mut workspace, _disk) = setup(&entries);
    let response = run(&mut workspace, &program);
    let context = format!("{program}\nfiles: {bytes:?}\n{}", response.output);
    let wanted = match expect(files, stmts) {
        Expect::Unspecified => return Ok(Verdict::Skipped),
        Expect::Rejected => {
            if response.exit_code != 3 {
                return Err(format!(
                    "want exit 3, got {}\n{context}",
                    response.exit_code
                ));
            }
            assert_nothing_staged(&workspace);
            return Ok(Verdict::Rejected);
        }
        Expect::Files(wanted) => wanted,
    };
    if response.exit_code != 0 {
        return Err(format!(
            "want exit 0, got {}\n{context}",
            response.exit_code
        ));
    }
    if let Some(message) = files_differ(&workspace, &bytes, &wanted) {
        return Err(format!("{message}\n{context}"));
    }
    let (undone, _) = workspace.undo(None, "agent");
    if undone.exit_code != 0 {
        return Err(format!("undo exit {}\n{context}", undone.exit_code));
    }
    if let Some(message) = files_differ(&workspace, &bytes, &bytes) {
        return Err(format!("after undo {message}\n{context}"));
    }
    Ok(Verdict::Accepted)
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn realistic_exec_matches_model((files, seeds) in case_strategy()) {
        let stmts = build_stmts(&files, &seeds);
        if let Err(message) = check_case(&files, &stmts) {
            prop_assert!(false, "{}", message);
        }
    }
}

// ---- checks on the oracle and the generator -------------------------------------

fn lines(text: &[&str]) -> Lines {
    text.iter().map(|line| (*line).to_string()).collect()
}

fn delete(tgt: Tgt) -> Stmt {
    Stmt::Delete {
        spot: Spot { file: 0, tgt },
    }
}

fn boundary(after: bool) -> Place {
    Place {
        file: 0,
        after,
        anchor: None,
    }
}

/// The oracle is held to the documented rules before it judges tx.
#[test]
fn oracle_follows_the_documented_rules() {
    let files = [File::from_text("a {\n  b }\n}\n}\n")];
    let ambiguous = delete(Tgt::Old(lines(&["}"])));
    assert_eq!(expect(&files, &[ambiguous]), Expect::Rejected);
    let part = delete(Tgt::Old(lines(&["b }"])));
    assert_eq!(expect(&files, &[part]), Expect::Rejected);
    let whole = delete(Tgt::Old(lines(&["  b }"])));
    assert_eq!(
        expect(&files, &[whole]),
        Expect::Files(vec!["a {\n}\n}\n".to_string()])
    );
    let span = delete(Tgt::Span {
        start: lines(&["a {"]),
        end: lines(&["}"]),
    });
    assert_eq!(
        expect(&files, &[span]),
        Expect::Files(vec!["}\n".to_string()])
    );
    let empty = [File::from_text("")];
    let both = [
        Stmt::Insert {
            place: boundary(true),
            with: lines(&["z"]),
        },
        Stmt::Insert {
            place: boundary(false),
            with: lines(&["y"]),
        },
    ];
    assert_eq!(
        expect(&empty, &both),
        Expect::Files(vec!["y\nz\n".to_string()])
    );
}

#[test]
fn realistic_generator_health() {
    let config = Config {
        cases: 600,
        failure_persistence: None,
        ..Config::default()
    };
    let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &[11; 32]);
    let mut runner = TestRunner::new_with_rng(config, rng);
    let strategy = case_strategy();
    let mut tally = [0usize; 3];
    let mut move_count = 0;
    for _ in 0..600 {
        let (files, seeds) = strategy.new_tree(&mut runner).unwrap().current();
        let stmts = build_stmts(&files, &seeds);
        let verdict = check_case(&files, &stmts).unwrap_or_else(|message| panic!("{message}"));
        tally[verdict as usize] += 1;
        let has_move = stmts.iter().any(|stmt| matches!(stmt, Stmt::Move { .. }));
        move_count += usize::from(has_move && verdict == Verdict::Accepted);
    }
    eprintln!(
        "realistic: accepted {} rejected {} skipped {} of 600; accepted with a move {move_count}",
        tally[0], tally[1], tally[2]
    );
    assert!(tally[0] >= 150, "too few accepted: {}", tally[0]);
    assert!(tally[1] >= 100, "too few rejected: {}", tally[1]);
    assert!(tally[2] <= 90, "too many unspecified: {}", tally[2]);
    assert!(move_count >= 20, "too few accepted moves: {move_count}");
}

// ---- real files -----------------------------------------------------------------

fn corpus_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        if path.is_dir() {
            corpus_files(&path, found);
        } else {
            found.push(path);
        }
    }
}

/// None for files that the model does not cover: binary, mixed line ends, huge.
fn file_from_disk(path: &Path) -> Option<File> {
    let content = std::fs::read_to_string(path).ok()?;
    if content.len() > 60_000 {
        return None;
    }
    let crlf = content.contains("\r\n");
    let pairs = content.matches("\r\n").count();
    let wanted_returns = if crlf { pairs } else { 0 };
    if content.matches('\r').count() != wanted_returns {
        return None;
    }
    if crlf && content.matches('\n').count() != pairs {
        return None;
    }
    let eol = if crlf { "\r\n" } else { "\n" };
    let lines = content.split_terminator(eol).map(str::to_string).collect();
    Some(File {
        lines,
        eol,
        final_eol: content.is_empty() || content.ends_with('\n'),
    })
}

/// The same property on the files of the bench corpus. The corpus is not in the
/// repository, so without it the test passes at once.
#[test]
#[ignore = "needs bench/corpus/tasks, which CI does not have"]
fn real_corpus_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/corpus/tasks");
    let Ok(tasks) = std::fs::read_dir(&root) else {
        return;
    };
    let mut found = Vec::new();
    for task in tasks.flatten() {
        let Ok(commits) = std::fs::read_dir(task.path()) else {
            continue;
        };
        for commit in commits.flatten() {
            corpus_files(&commit.path().join("before"), &mut found);
        }
    }
    found.sort();
    let stride = (found.len() / 300).max(1);
    let config = Config {
        failure_persistence: None,
        ..Config::default()
    };
    let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &[5; 32]);
    let mut runner = TestRunner::new_with_rng(config, rng);
    let strategy = seeds_strategy();
    let mut tally = [0usize; 3];
    let mut checked = 0;
    for pair in found.chunks(2).step_by(stride) {
        let mut files = Vec::new();
        for path in pair {
            files.extend(file_from_disk(path));
        }
        if files.is_empty() {
            continue;
        }
        checked += files.len();
        for _ in 0..40 {
            let seeds = strategy.new_tree(&mut runner).unwrap().current();
            let stmts = build_stmts(&files, &seeds);
            let verdict = check_case(&files, &stmts)
                .unwrap_or_else(|message| panic!("{}: {message}", pair[0].display()));
            tally[verdict as usize] += 1;
        }
    }
    eprintln!(
        "corpus: {checked} files; accepted {} rejected {} skipped {}",
        tally[0], tally[1], tally[2]
    );
}
