//! Exec on realistic files: indentation, tabs, braces, repeated lines,
//! CRLF, Unicode. Anchors come from the file text, so uniqueness matters.
//!
//! A case is one or two source-like files and one to three statements: replace,
//! delete, insert or move, aimed by line, lines N..N or region. Every anchor is a
//! piece of a real line, so it may be unique, repeated or absent. The oracle in
//! [`expect`] resolves anchors with the documented rules and computes the result
//! with plain Vec splices:
//! - one anchor fails (no line, several lines, no match in a span end, no until
//!   below from): exit 2 and nothing staged;
//! - two statements overlap, or two inserts share a place: exit 2, nothing staged;
//! - otherwise the files equal the model.
//!
//! Cases that the docs leave open (an insert inside a replaced span, a move into
//! itself) are run for panics but not compared.
//!
//! New lines carry an indent that makes the alignment of replace and insert the
//! identity: replace gets the exact indent of its first target line; an insert
//! before or after a target never gives an unindented first line below an
//! indented reference line. An insert that tx strips of a margin in a file
//! indented with tabs is left to `indent.rs`, which models it.

use super::{File, join_lines};
use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::Workspace;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::cmp::Reverse;
use std::ops::Range;
use std::path::{Path, PathBuf};

const PATHS: [&str; 2] = ["a.txt", "b c.txt"];
const ABSENT: &str = "~absent~";
/// A one-line value that starts with one of these and " {" needs the block form.
const FIELD_NAMES: [&str; 12] = [
    "file", "where", "with", "first", "last", "from", "until", "find", "expect", "target", "place",
    "to",
];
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

// ---- the statements -------------------------------------------------------------

/// A line span of the file, spelled in one of three ways.
#[derive(Clone, Debug)]
enum Tgt {
    /// Spelled `target { line }` and `where`.
    Line(String),
    /// 1-based inclusive; the anchors are in the first and last line.
    Lines {
        start: usize,
        end: usize,
        first: String,
        last: String,
    },
    Region {
        from: String,
        until: String,
    },
}

#[derive(Clone, Debug)]
struct Spot {
    file: usize,
    versioned: bool,
    tgt: Tgt,
}

/// A target with a side, or a file boundary when `tgt` is empty.
#[derive(Clone, Debug)]
struct Place {
    file: usize,
    versioned: bool,
    after: bool,
    tgt: Option<Tgt>,
}

#[derive(Clone, Debug)]
enum Stmt {
    Replace { spot: Spot, with: Vec<String> },
    Delete { spot: Spot },
    Insert { place: Place, with: Vec<String> },
    Move { spot: Spot, place: Place },
}

// ---- the oracle -----------------------------------------------------------------

/// The one line that the anchor locates: the only line that contains it, or else the
/// only line that has exactly the anchor as its text.
fn only_line_containing(lines: &[String], anchor: &str) -> Option<usize> {
    let mut hits = Vec::new();
    let mut whole = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !line.contains(anchor) {
            continue;
        }
        hits.push(index);
        if line.trim() == anchor.trim() {
            whole.push(index);
        }
    }
    match (&hits[..], &whole[..]) {
        ([only], _) => Some(*only),
        (_, [only]) if !anchor.trim().is_empty() => Some(*only),
        _ => None,
    }
}

/// Span anchors never start or end with white space, so the trimmed line and the
/// whole line agree. An empty anchor stands for a line with no text.
fn anchor_fits(line: &str, anchor: &str) -> bool {
    if anchor.is_empty() {
        line.trim().is_empty()
    } else {
        line.contains(anchor)
    }
}

/// The 0-based half-open lines that the target selects, or None when an anchor fails.
fn locate(file: &File, tgt: &Tgt) -> Option<Range<usize>> {
    let lines = &file.lines;
    match tgt {
        Tgt::Line(anchor) => {
            let hit = only_line_containing(lines, anchor)?;
            Some(hit..hit + 1)
        }
        Tgt::Lines {
            start,
            end,
            first,
            last,
        } => {
            if *start < 1 || start > end || *end > lines.len() {
                return None;
            }
            if !anchor_fits(&lines[start - 1], first) || !anchor_fits(&lines[end - 1], last) {
                return None;
            }
            Some(start - 1..*end)
        }
        Tgt::Region { from, until } => {
            let top = only_line_containing(lines, from)?;
            for index in top + 1..lines.len() {
                if lines[index].contains(until.as_str()) {
                    return Some(top..index);
                }
            }
            None
        }
    }
}

/// The gap between lines for an insert, counted from 0.
fn gap_of(file: &File, place: &Place) -> Option<usize> {
    let Some(tgt) = &place.tgt else {
        return Some(if place.after { file.lines.len() } else { 0 });
    };
    let range = locate(file, tgt)?;
    Some(if place.after { range.end } else { range.start })
}

struct Splice {
    file: usize,
    range: Range<usize>,
    /// On an empty file `after last line` orders after `before first line`.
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
    let slot = u8::from(place.tgt.is_none() && place.after && file.lines.is_empty());
    Some(Splice {
        file: place.file,
        range: gap..gap,
        slot,
        lines,
    })
}

/// True when tx drops the spaces before every new line of an insert into a file
/// indented with tabs, and then aligns what is left: not the identity.
fn margin_slip(file: &File, lines: &[String]) -> bool {
    let starts = |letter: char| {
        file.lines
            .iter()
            .filter(|line| line.starts_with(letter))
            .count()
    };
    starts('\t') > starts(' ')
        && crate::align::strip_margin(true, lines)
            .is_some_and(|inner| inner.iter().any(|line| line.starts_with('\t')))
}

/// True when tx would move the new lines of an insert 2 spaces left: the
/// space-slip rule, which `indent.rs` models. The realistic model leaves those
/// cases to it, exactly as it leaves the tab-margin case.
fn space_slip(file: &File, gap: usize, lines: &[String]) -> bool {
    let spaces = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let has_tab = |line: &str| line.trim_start_matches(' ').starts_with('\t');
    let blank = |line: &String| line.trim().is_empty();
    let Some(first) = lines.iter().find(|line| !blank(line)) else {
        return false;
    };
    let Some(above) = file.lines[..gap].iter().rev().find(|line| !blank(line)) else {
        return false;
    };
    if has_tab(first) || has_tab(above) {
        return false;
    }
    let tabs = file
        .lines
        .iter()
        .filter(|line| line.starts_with('\t'))
        .count();
    let blanks = file
        .lines
        .iter()
        .filter(|line| line.starts_with(' '))
        .count();
    if tabs > blanks {
        return false;
    }
    let indents: Vec<usize> = file
        .lines
        .iter()
        .filter(|line| !blank(line) && !line.trim_start().starts_with('*'))
        .map(|line| spaces(line))
        .filter(|&count| count > 0)
        .collect();
    let unit = indents.iter().min().copied();
    let opens =
        above.trim_end().ends_with(['{', '(', '[', ':']) || above.trim_start().starts_with("- ");
    let Some(deeper) = spaces(first).checked_sub(spaces(above)) else {
        return false;
    };
    let slip = deeper == 6 || (deeper == 2 && !opens);
    let short = lines
        .iter()
        .any(|line| !blank(line) && !line.starts_with("  "));
    unit == Some(4) && indents.iter().all(|count| count % 4 == 0) && slip && !short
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
            let file = &files[place.file];
            if margin_slip(file, with) {
                return Err(Expect::Unspecified);
            }
            if gap_of(file, place).is_some_and(|gap| space_slip(file, gap, with)) {
                return Err(Expect::Unspecified);
            }
            let splice = insert_splice(files, place, with.clone()).ok_or(Expect::Rejected)?;
            Ok(vec![splice])
        }
        Stmt::Move { spot, place } => move_splices(files, spot, place),
    }
}

enum Clash {
    None,
    Rejected,
    Unspecified,
}

fn clash(first: &Splice, second: &Splice) -> Clash {
    if first.file != second.file {
        return Clash::None;
    }
    let (one, two) = (&first.range, &second.range);
    match (one.is_empty(), two.is_empty()) {
        (false, false) if one.start < two.end && two.start < one.end => Clash::Rejected,
        (true, true) if one.start == two.start && first.slot == second.slot => Clash::Rejected,
        (true, false) if two.start < one.start && one.start < two.end => Clash::Unspecified,
        (false, true) if one.start < two.start && two.start < one.end => Clash::Unspecified,
        _ => Clash::None,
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
            match clash(first, second) {
                Clash::Rejected => return Expect::Rejected,
                Clash::Unspecified => unspecified = true,
                Clash::None => {}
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

fn needs_block(value: &str) -> bool {
    if value.ends_with([' ', '\t']) {
        return true;
    }
    // tx also reads a value with white space before the field name as a second field.
    let start = value.trim_start();
    for name in FIELD_NAMES {
        if start.starts_with(&format!("{name} {{")) {
            return true;
        }
    }
    false
}

/// One line of raw text: the one-line form, or the block form when it needs one.
fn field(pad: usize, name: &str, value: &str) -> String {
    let pad = " ".repeat(pad);
    if value.is_empty() {
        format!("{pad}{name} {{ }}\n")
    } else if needs_block(value) {
        format!("{pad}{name} {{\n{pad}  {value}\n{pad}}}\n")
    } else {
        format!("{pad}{name} {{ {value} }}\n")
    }
}

fn file_field(pad: usize, file: usize, versioned: bool) -> String {
    let version = if versioned { "@v1" } else { "" };
    field(pad, "file", &format!("{}{version}", PATHS[file]))
}

fn tgt_words(tgt: &Tgt) -> String {
    match tgt {
        Tgt::Line(_) => "line".to_string(),
        Tgt::Lines { start, end, .. } => format!("lines {start}..{end}"),
        Tgt::Region { .. } => "region".to_string(),
    }
}

fn tgt_fields(tgt: &Tgt, pad: usize) -> String {
    match tgt {
        Tgt::Line(anchor) => field(pad, "where", anchor),
        Tgt::Lines { first, last, .. } => field(pad, "first", first) + &field(pad, "last", last),
        Tgt::Region { from, until } => field(pad, "from", from) + &field(pad, "until", until),
    }
}

fn target_fields(tgt: &Tgt, pad: usize) -> String {
    let margin = " ".repeat(pad);
    format!(
        "{margin}target {{ {} }}\n{}",
        tgt_words(tgt),
        tgt_fields(tgt, pad)
    )
}

fn place_fields(place: &Place, pad: usize) -> String {
    let margin = " ".repeat(pad);
    let side = if place.after { "after" } else { "before" };
    match &place.tgt {
        None if place.after => format!("{margin}place {{ after last line }}\n"),
        None => format!("{margin}place {{ before first line }}\n"),
        Some(tgt) => format!(
            "{margin}place {{ {side} {} }}\n{}",
            tgt_words(tgt),
            tgt_fields(tgt, pad)
        ),
    }
}

fn with_field(lines: &[String]) -> String {
    if let [only] = lines {
        if only.is_empty() {
            return "  with { }\n".to_string();
        }
        if !needs_block(only) {
            return format!("  with {{ {only} }}\n");
        }
    }
    let mut block = "  with {\n".to_string();
    for line in lines {
        if !line.is_empty() {
            block.push_str("    ");
            block.push_str(line);
        }
        block.push('\n');
    }
    block.push_str("  }\n");
    block
}

fn render_stmt(stmt: &Stmt) -> String {
    match stmt {
        Stmt::Replace { spot, with } => format!(
            "replace {{\n{}{}{}}}\n",
            file_field(2, spot.file, spot.versioned),
            target_fields(&spot.tgt, 2),
            with_field(with)
        ),
        Stmt::Delete { spot } => format!(
            "delete {{\n{}{}}}\n",
            file_field(2, spot.file, spot.versioned),
            target_fields(&spot.tgt, 2)
        ),
        Stmt::Insert { place, with } => format!(
            "insert {{\n{}{}{}}}\n",
            file_field(2, place.file, place.versioned),
            place_fields(place, 2),
            with_field(with)
        ),
        Stmt::Move { spot, place } => format!(
            "move {{\n{}{}  to {{\n{}{}  }}\n}}\n",
            file_field(2, spot.file, spot.versioned),
            target_fields(&spot.tgt, 2),
            file_field(4, place.file, place.versioned),
            place_fields(place, 4)
        ),
    }
}

fn render_program(stmts: &[Stmt]) -> String {
    let rendered: Vec<String> = stmts.iter().map(render_stmt).collect();
    rendered.join("\n")
}

// ---- the generator --------------------------------------------------------------

/// quality 0: absent text; 1: a piece of another line; else a piece of the line.
#[derive(Clone, Debug)]
struct AnchorSeed {
    quality: u8,
    start: usize,
    len: usize,
}

#[derive(Clone, Debug)]
struct SpotSeed {
    sel: u8,
    line: usize,
    extra: usize,
    other: usize,
    first: AnchorSeed,
    last: AnchorSeed,
    versioned: bool,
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

fn anchor_seed() -> impl Strategy<Value = AnchorSeed> {
    (0u8..32, 0usize..64, 0usize..64).prop_map(|(quality, start, len)| AnchorSeed {
        quality,
        start,
        len,
    })
}

fn spot_seed() -> impl Strategy<Value = SpotSeed> {
    (
        0u8..10,
        0usize..16,
        0usize..4,
        0usize..16,
        anchor_seed(),
        anchor_seed(),
        any::<bool>(),
    )
        .prop_map(
            |(sel, line, extra, other, first, last, versioned)| SpotSeed {
                sel,
                line,
                extra,
                other,
                first,
                last,
                versioned,
            },
        )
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

/// A piece of `line`, or of `other`, or text that no line holds. Span anchors
/// are trimmed so that the whole line and the trimmed line agree; the others keep
/// their white space, as in `" }"`.
fn anchor_text(seed: &AnchorSeed, line: &str, other: &str, span_end: bool) -> String {
    let empty = if span_end { "" } else { ABSENT };
    if seed.quality == 0 {
        return if span_end && seed.start.is_multiple_of(2) {
            String::new()
        } else {
            ABSENT.to_string()
        };
    }
    let source = if seed.quality == 1 { other } else { line };
    let base = if span_end { source.trim() } else { source };
    let chars: Vec<char> = base.chars().collect();
    if chars.is_empty() {
        return empty.to_string();
    }
    let start = seed.start % chars.len();
    // Half of the pieces run to the end of the line, so they are rarely a lone brace.
    let len = if seed.len.is_multiple_of(2) {
        chars.len() - start
    } else {
        1 + seed.len % (chars.len() - start)
    };
    let piece: String = chars[start..start + len].iter().collect();
    let piece = if span_end {
        piece.trim().to_string()
    } else {
        piece
    };
    if !piece.trim().is_empty() {
        return piece;
    }
    // White space alone cannot anchor; fall back to the text of the line.
    if base.trim().is_empty() {
        empty.to_string()
    } else {
        base.trim().to_string()
    }
}

/// The target of the seed in this file.
fn make_tgt(seed: &SpotSeed, file: &File) -> Tgt {
    let count = file.lines.len();
    if count == 0 {
        return Tgt::Line(ABSENT.to_string());
    }
    let top = seed.line % count;
    let other = &file.lines[seed.other % count];
    let top_line = &file.lines[top];
    match seed.sel % 3 {
        0 => Tgt::Line(anchor_text(&seed.first, top_line, other, false)),
        1 => {
            let bottom = (top + seed.extra).min(count - 1);
            let first = anchor_text(&seed.first, top_line, other, true);
            let last = anchor_text(&seed.last, &file.lines[bottom], other, true);
            Tgt::Lines {
                start: top + 1,
                end: bottom + 1,
                first,
                last,
            }
        }
        _ => {
            let from = anchor_text(&seed.first, top_line, other, false);
            let until_line = &file.lines[seed.extra * 5 % count];
            let until = anchor_text(&seed.last, until_line, other, false);
            Tgt::Region { from, until }
        }
    }
}

fn make_place(seed: &SpotSeed, after: bool, index: usize, file: &File) -> Place {
    Place {
        file: index,
        versioned: seed.versioned,
        after,
        tgt: (seed.sel < 7).then(|| make_tgt(seed, file)),
    }
}

/// The text of the first line of the target, which sets the indent of new lines.
/// An anchor that fails rejects the program, so the text does not matter then.
fn reference_line(file: &File, tgt: Option<&Tgt>) -> String {
    let start = tgt
        .and_then(|tgt| locate(file, tgt))
        .map_or(0, |range| range.start);
    file.lines.get(start).cloned().unwrap_or_default()
}

#[derive(Clone, Copy)]
enum Align {
    /// Replace: the first line takes exactly the indent of the target line.
    Exact,
    /// Insert before or after a target.
    Beside,
    /// Insert at a file boundary: lines go in as written.
    Boundary,
}

fn leading_white(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn build_with(seeds: &[WithSeed], reference: &str, align: Align) -> Vec<String> {
    let reference = leading_white(reference);
    let mut lines = Vec::new();
    let mut base = String::new();
    for (index, seed) in seeds.iter().enumerate() {
        let picked = INDENTS[seed.indent];
        if index == 0 {
            base = match align {
                Align::Exact => reference.to_string(),
                // An unindented first line under an indented reference gets the indent.
                Align::Beside if picked.is_empty() => reference.to_string(),
                Align::Beside | Align::Boundary => picked.to_string(),
            };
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
    let spot = Spot {
        file: index,
        versioned: seed.target.versioned,
        tgt,
    };
    let place = make_place(&seed.place, seed.after, dest_index, &files[dest_index]);
    match seed.kind % 4 {
        0 => {
            let reference = reference_line(&files[index], Some(&spot.tgt));
            let with = build_with(&seed.with, &reference, Align::Exact);
            Stmt::Replace { spot, with }
        }
        1 => Stmt::Delete { spot },
        2 => {
            let align = if place.tgt.is_some() {
                Align::Beside
            } else {
                Align::Boundary
            };
            let reference = reference_line(&files[dest_index], place.tgt.as_ref());
            let with = build_with(&seed.with, &reference, align);
            Stmt::Insert { place, with }
        }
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
            if response.exit_code != 2 {
                return Err(format!(
                    "want exit 2, got {}\n{context}",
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

fn spot(file: usize, tgt: Tgt) -> Spot {
    Spot {
        file,
        versioned: false,
        tgt,
    }
}

fn boundary(after: bool) -> Place {
    Place {
        file: 0,
        versioned: false,
        after,
        tgt: None,
    }
}

/// The oracle is held to the documented rules before it judges tx.
#[test]
fn oracle_follows_the_documented_rules() {
    let files = [File::from_text("a {\n  b }\n}\n}\n")];
    let ambiguous = Stmt::Delete {
        spot: spot(0, Tgt::Line("}".to_string())),
    };
    assert_eq!(expect(&files, &[ambiguous]), Expect::Rejected);
    let prefixed = [File::from_text("x\nxy\n")];
    let whole = Stmt::Delete {
        spot: spot(0, Tgt::Line("x".to_string())),
    };
    assert_eq!(
        expect(&prefixed, &[whole]),
        Expect::Files(vec!["xy\n".to_string()])
    );
    let unique = Stmt::Delete {
        spot: spot(0, Tgt::Line(" }".to_string())),
    };
    assert_eq!(
        expect(&files, &[unique]),
        Expect::Files(vec!["a {\n}\n}\n".to_string()])
    );
    let region = Stmt::Delete {
        spot: spot(
            0,
            Tgt::Region {
                from: "a {".to_string(),
                until: "}".to_string(),
            },
        ),
    };
    assert_eq!(
        expect(&files, &[region]),
        Expect::Files(vec!["  b }\n}\n}\n".to_string()])
    );
    let empty = [File::from_text("")];
    let both = [
        Stmt::Insert {
            place: boundary(true),
            with: vec!["z".to_string()],
        },
        Stmt::Insert {
            place: boundary(false),
            with: vec!["y".to_string()],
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
