//! Indent alignment and block targets against a model written from the
//! documented rules (docs/exec.md, ADR-0002, docs/limits.md).
//!
//! One edit per case on a file of indented, bracketed and blank lines. The model
//! picks the lines of each block kind, aligns the new lines the way the docs say
//! and splices with plain `Vec` operations. `tx exec` must stage the same bytes,
//! or refuse with exit code 2 and stage nothing, and print the alignment note
//! exactly when the model aligned a line.

use super::{File, PATH, exec_on, join_lines};
use crate::test_support::{assert_nothing_staged, run, setup, text};
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

// ---- text helpers ---------------------------------------------------------------

fn indent_of(line: &str) -> &str {
    let end = line
        .find(|ch: char| ch != ' ' && ch != '\t')
        .unwrap_or(line.len());
    &line[..end]
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn describe_indent(indent: &str) -> String {
    let count = indent.chars().count();
    let plural = if count == 1 { "" } else { "s" };
    if indent.is_empty() {
        "no indent".to_string()
    } else if indent.chars().all(|ch| ch == ' ') {
        format!("{count} space{plural}")
    } else if indent.chars().all(|ch| ch == '\t') {
        format!("{count} tab{plural}")
    } else {
        format!("{count} characters of mixed whitespace")
    }
}

// ---- the edits ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Indent,
    Brace,
    Bracket,
    Paren,
    Para,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Indent => "indent",
            Kind::Brace => "brace",
            Kind::Bracket => "bracket",
            Kind::Paren => "paren",
            Kind::Para => "para",
        }
    }
}

/// Lines are 1-based and inclusive, as in the notation.
#[derive(Clone, Copy, Debug)]
enum Target {
    Line(usize),
    Lines(usize, usize),
    Block(Kind, usize),
}

#[derive(Clone, Copy, Debug)]
enum Place {
    Before(Target),
    After(Target),
    Top,
    Bottom,
}

#[derive(Clone, Debug)]
enum Edit {
    Replace { target: Target, with: Vec<String> },
    Delete { target: Target },
    Insert { place: Place, with: Vec<String> },
    Move { target: Target, place: Place },
}

// ---- the model: which lines a target selects ------------------------------------

/// What the docs promise for `#` and strings: text after `//` is skipped, so is text
/// after a `#` that starts a line or has a space after it, and a quoted string
/// holds no delimiter. The generator closes every quote on its own line.
fn hash_starts_comment(chars: &[char], position: usize) -> bool {
    let starts_line = chars[..position]
        .iter()
        .all(|before| before.is_whitespace());
    let space_after = matches!(chars.get(position + 1), Some(' ' | '\t') | None);
    starts_line || space_after
}

fn code_chars(line: &str) -> Vec<char> {
    let chars: Vec<char> = line.chars().collect();
    let mut kept = Vec::new();
    let mut in_string = false;
    for (position, ch) in chars.iter().copied().enumerate() {
        if ch == '"' {
            in_string = !in_string;
        } else if !in_string {
            if ch == '/' && chars.get(position + 1) == Some(&'/') {
                break;
            }
            if ch == '#' && hash_starts_comment(&chars, position) {
                break;
            }
            kept.push(ch);
        }
    }
    kept
}

fn delimited_span(
    lines: &[String],
    start: usize,
    open: char,
    close: char,
) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut opened = false;
    for (offset, line) in lines.iter().enumerate().skip(start - 1) {
        for ch in code_chars(line) {
            if ch == open {
                depth += 1;
                opened = true;
            } else if ch == close && opened {
                depth -= 1;
                if depth == 0 {
                    return Some((start, offset + 1));
                }
            }
        }
        // The opener must be on the line that where locates.
        if offset + 1 == start && !opened {
            return None;
        }
    }
    None
}

/// Lines below the first that are deeper; blank lines between belong to the
/// block, blank lines at its end do not. The generator keeps one indent style
/// per file, so the number of leading characters orders the indents.
fn indent_span(lines: &[String], start: usize) -> (usize, usize) {
    let base = indent_of(&lines[start - 1]).chars().count();
    let mut end = start;
    for (offset, line) in lines.iter().enumerate().skip(start) {
        if is_blank(line) {
            continue;
        }
        if indent_of(line).chars().count() <= base {
            break;
        }
        end = offset + 1;
    }
    (start, end)
}

/// Docs: a block always starts at the where line, so a paragraph runs from there
/// to the line above the next blank line.
fn para_span(lines: &[String], start: usize) -> (usize, usize) {
    let mut end = start;
    while end < lines.len() && !is_blank(&lines[end]) {
        end += 1;
    }
    (start, end)
}

fn block_span(lines: &[String], kind: Kind, start: usize) -> Option<(usize, usize)> {
    match kind {
        Kind::Indent => Some(indent_span(lines, start)),
        Kind::Para => Some(para_span(lines, start)),
        Kind::Brace => delimited_span(lines, start, '{', '}'),
        Kind::Bracket => delimited_span(lines, start, '[', ']'),
        Kind::Paren => delimited_span(lines, start, '(', ')'),
    }
}

fn span_of(lines: &[String], target: Target) -> Option<(usize, usize)> {
    match target {
        Target::Line(line) => Some((line, line)),
        Target::Lines(start, end) => Some((start, end)),
        Target::Block(kind, start) => block_span(lines, kind, start),
    }
}

/// The gap between lines, counted from 0, and the line whose indent the new
/// lines follow (none at the file edges).
fn place_gap(lines: &[String], place: Place) -> Option<(usize, Option<usize>)> {
    match place {
        Place::Top => Some((0, None)),
        Place::Bottom => Some((lines.len(), None)),
        Place::Before(target) => span_of(lines, target).map(|(start, _)| (start - 1, Some(start))),
        Place::After(target) => span_of(lines, target).map(|(start, end)| (end, Some(start))),
    }
}

// ---- the model: alignment -------------------------------------------------------

struct Aligned {
    lines: Vec<String>,
    shifted: usize,
}

/// Replace: the first new line that has text gets the indent of the target line;
/// every line moves by the same characters. White space of another kind is refused.
fn align_replace(target_line: &str, with: &[String]) -> Option<Aligned> {
    let unchanged = Aligned {
        lines: with.to_vec(),
        shifted: 0,
    };
    let Some(first) = with.iter().find(|line| !line.is_empty()) else {
        return Some(unchanged);
    };
    if is_blank(target_line) {
        return Some(unchanged);
    }
    let want = indent_of(target_line);
    let have = indent_of(first);
    if want == have {
        return Some(unchanged);
    }
    // A margin slip: spaces before every new line, against a target with a tab.
    if have.strip_prefix(want).is_none() && want.strip_prefix(have).is_none() {
        let inner = strip_margin(want.contains('\t'), with)?;
        let done = align_replace(target_line, &inner)?;
        let shifted = if done.shifted == 0 {
            inner.iter().filter(|line| !line.is_empty()).count()
        } else {
            done.shifted
        };
        return Some(Aligned {
            lines: done.lines,
            shifted,
        });
    }
    let mut lines = Vec::new();
    let mut shifted = 0;
    for line in with {
        if line.is_empty() {
            lines.push(String::new());
        } else if let Some(extra) = have.strip_prefix(want) {
            // Too deep: take the extra off every line.
            lines.push(line.strip_prefix(extra)?.to_string());
            shifted += 1;
        } else {
            let extra = want.strip_prefix(have)?;
            lines.push(format!("{extra}{line}"));
            shifted += 1;
        }
    }
    Some(Aligned { lines, shifted })
}

/// The lines without the spaces that every one of them starts with, when the
/// file indents with tabs and no line starts with a space after them.
fn strip_margin(tabbed: bool, with: &[String]) -> Option<Vec<String>> {
    let spaces = with
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()?;
    if spaces == 0 || !tabbed {
        return None;
    }
    let inner: Vec<String> = with
        .iter()
        .map(|line| line.get(spaces..).unwrap_or_default().to_string())
        .collect();
    (!inner.iter().any(|line| line.starts_with(' '))).then_some(inner)
}

/// A block value written 4 spaces past its field leaves 2 spaces too many on
/// every new line. In a file whose space indents are all multiples of 4, a
/// first line 2 or 6 spaces deeper than the line above the gap moves 2
/// spaces left; 2 deeper after a line that ends with an opener or starts
/// with `- ` does not. Gives the moved lines and how much deeper the first
/// line was.
fn drop_slip(file: &File, gap: usize, with: &[String]) -> Option<(Vec<String>, usize)> {
    let spaces = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let first = with.iter().find(|line| !is_blank(line))?;
    let above = file.lines[..gap]
        .iter()
        .rev()
        .find(|line| !is_blank(line))?;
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
    let has_tab = |line: &str| line.trim_start_matches(' ').starts_with('\t');
    if tabs > blanks || has_tab(first) || has_tab(above) {
        return None;
    }
    let indents: Vec<usize> = file
        .lines
        .iter()
        .filter(|line| !is_blank(line) && !line.trim_start().starts_with('*'))
        .map(|line| spaces(line))
        .filter(|&count| count > 0)
        .collect();
    let unit = indents.iter().min().copied();
    let opens =
        above.trim_end().ends_with(['{', '(', '[', ':']) || above.trim_start().starts_with("- ");
    let deeper = spaces(first).checked_sub(spaces(above))?;
    let slip = deeper == 6 || (deeper == 2 && !opens);
    let short = with
        .iter()
        .any(|line| !is_blank(line) && !line.starts_with("  "));
    if unit != Some(4) || indents.iter().any(|count| count % 4 != 0) || !slip || short {
        return None;
    }
    let moved = with
        .iter()
        .map(|line| {
            if is_blank(line) {
                line.clone()
            } else {
                line[2..].to_string()
            }
        })
        .collect();
    Some((moved, deeper))
}

/// Insert: only a first line with no indent next to a reference with an indent
/// triggers it, and then every non-empty line gets the whole indent.
fn align_insert(reference: Option<&str>, with: &[String]) -> Aligned {
    let mut lines = with.to_vec();
    let mut shifted = 0;
    let first = with.iter().find(|line| !line.is_empty());
    if let (Some(reference), Some(first)) = (reference, first) {
        let indent = indent_of(reference);
        if indent_of(first).is_empty() && !is_blank(reference) && !indent.is_empty() {
            for line in &mut lines {
                if !line.is_empty() {
                    line.insert_str(0, indent);
                    shifted += 1;
                }
            }
        }
    }
    Aligned { lines, shifted }
}

// ---- the model: the whole edit --------------------------------------------------

struct Note {
    count: usize,
    line: usize,
    indent: String,
    /// The insert dropped a margin slip and aligned nothing.
    margin: bool,
    /// The insert moved its lines 2 spaces left: how much deeper the first was.
    deeper: usize,
}

enum Expected {
    Refused,
    Done { text: String, note: Option<Note> },
}

fn done(file: &File, lines: &[String], note: Option<Note>) -> Expected {
    Expected::Done {
        text: join_lines(lines, file.eol, file.final_eol),
        note,
    }
}

fn note_for(aligned: &Aligned, reference: &str, line: usize) -> Option<Note> {
    (aligned.shifted > 0).then(|| Note {
        count: aligned.shifted,
        line,
        indent: describe_indent(indent_of(reference)),
        deeper: 0,
        margin: false,
    })
}

fn expect_replace(file: &File, target: Target, with: &[String]) -> Expected {
    let Some((start, end)) = span_of(&file.lines, target) else {
        return Expected::Refused;
    };
    let reference = &file.lines[start - 1];
    let Some(aligned) = align_replace(reference, with) else {
        return Expected::Refused;
    };
    let note = note_for(&aligned, reference, start);
    let mut lines = file.lines.clone();
    lines.splice(start - 1..end, aligned.lines);
    done(file, &lines, note)
}

fn expect_insert(file: &File, place: Place, with: &[String]) -> Expected {
    let Some((gap, reference)) = place_gap(&file.lines, place) else {
        return Expected::Refused;
    };
    let starts = |letter: char| {
        file.lines
            .iter()
            .filter(|line| line.starts_with(letter))
            .count()
    };
    let margin = strip_margin(starts('\t') > starts(' '), with)
        .filter(|inner| inner.iter().any(|line| line.starts_with('\t')));
    let with = margin.as_deref().unwrap_or(with);
    let slip = drop_slip(file, gap, with);
    let with = slip.as_ref().map_or(with, |(moved, _)| moved.as_slice());
    let reference_line = reference.map(|line| file.lines[line - 1].as_str());
    let aligned = align_insert(reference_line, with);
    let note = reference
        .and_then(|line| note_for(&aligned, &file.lines[line - 1], line))
        .or_else(|| {
            slip.as_ref().map(|(moved, deeper)| Note {
                count: moved.iter().filter(|line| !is_blank(line)).count(),
                line: 0,
                indent: String::new(),
                margin: false,
                deeper: *deeper,
            })
        })
        .or_else(|| {
            margin.is_some().then(|| Note {
                count: 0,
                line: 0,
                indent: String::new(),
                margin: true,
                deeper: 0,
            })
        });
    let mut lines = file.lines.clone();
    lines.splice(gap..gap, aligned.lines);
    done(file, &lines, note)
}

/// Move cuts the lines and pastes them as they are; the place is never inside them.
fn expect_move(file: &File, target: Target, place: Place) -> Expected {
    let (Some((start, end)), Some((gap, _))) =
        (span_of(&file.lines, target), place_gap(&file.lines, place))
    else {
        return Expected::Refused;
    };
    let mut lines = file.lines.clone();
    let moved: Vec<String> = lines.drain(start - 1..end).collect();
    let at = if gap >= end { gap - moved.len() } else { gap };
    lines.splice(at..at, moved);
    done(file, &lines, None)
}

fn expected(file: &File, edit: &Edit) -> Expected {
    match edit {
        Edit::Replace { target, with } => expect_replace(file, *target, with),
        Edit::Insert { place, with } => expect_insert(file, *place, with),
        Edit::Move { target, place } => expect_move(file, *target, *place),
        Edit::Delete { target } => {
            let Some((start, end)) = span_of(&file.lines, *target) else {
                return Expected::Refused;
            };
            let mut lines = file.lines.clone();
            lines.drain(start - 1..end);
            done(file, &lines, None)
        }
    }
}

// ---- the notation ---------------------------------------------------------------

fn target_words(target: Target) -> String {
    match target {
        Target::Line(_) => "line".to_string(),
        Target::Lines(start, end) => format!("lines {start}..{end}"),
        Target::Block(kind, _) => format!("block {}", kind.word()),
    }
}

/// An empty anchor stands for a line with no text.
fn anchor(lines: &[String], line: usize) -> String {
    if is_blank(&lines[line - 1]) {
        "{ }".to_string()
    } else {
        format!("{{ {} }}", File::token(line))
    }
}

fn target_rest(target: Target, lines: &[String], pad: &str) -> String {
    match target {
        Target::Line(line) | Target::Block(_, line) => {
            format!("{pad}where {{ {} }}\n", File::token(line))
        }
        Target::Lines(start, end) => format!(
            "{pad}first {}\n{pad}last {}\n",
            anchor(lines, start),
            anchor(lines, end)
        ),
    }
}

fn target_fields(target: Target, lines: &[String], pad: &str) -> String {
    format!(
        "{pad}target {{ {} }}\n{}",
        target_words(target),
        target_rest(target, lines, pad)
    )
}

fn place_fields(place: Place, lines: &[String], pad: &str) -> String {
    let (side, target) = match place {
        Place::Top => return format!("{pad}place {{ before first line }}\n"),
        Place::Bottom => return format!("{pad}place {{ after last line }}\n"),
        Place::Before(target) => ("before", target),
        Place::After(target) => ("after", target),
    };
    format!(
        "{pad}place {{ {side} {} }}\n{}",
        target_words(target),
        target_rest(target, lines, pad)
    )
}

/// A plain one-line text takes the one-line form; every other shape takes a block,
/// which keeps the indent of each new line.
fn with_field(lines: &[String]) -> String {
    if let [only] = lines {
        if only.is_empty() {
            return "  with { }\n".to_string();
        }
        if only.chars().all(|ch| ch.is_ascii_lowercase() || ch == ' ') && !only.starts_with(' ') {
            return format!("  with {{ {only} }}\n");
        }
    }
    let mut field = "  with {\n".to_string();
    for line in lines {
        if !line.is_empty() {
            field.push_str("    ");
            field.push_str(line);
        }
        field.push('\n');
    }
    field.push_str("  }\n");
    field
}

fn render(edit: &Edit, lines: &[String]) -> String {
    let file = format!("  file {{ {PATH} }}\n");
    match edit {
        Edit::Replace { target, with } => format!(
            "replace {{\n{file}{}{}}}\n",
            target_fields(*target, lines, "  "),
            with_field(with)
        ),
        Edit::Delete { target } => {
            format!(
                "delete {{\n{file}{}}}\n",
                target_fields(*target, lines, "  ")
            )
        }
        Edit::Insert { place, with } => format!(
            "insert {{\n{file}{}{}}}\n",
            place_fields(*place, lines, "  "),
            with_field(with)
        ),
        Edit::Move { target, place } => format!(
            "move {{\n{file}{}  to {{\n    file {{ {PATH} }}\n{}  }}\n}}\n",
            target_fields(*target, lines, "  "),
            place_fields(*place, lines, "    ")
        ),
    }
}

// ---- the generator --------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Style {
    Spaces2,
    Spaces4,
    Tabs,
    Mixed,
}

/// Delimiters, comments and strings in odd places. Every quote is closed in its piece.
const WILD: [&str; 29] = [
    "{", "}", "[", "]", "(", ")", "{}", "[]", "()", "\"{\"", "\"}\"", "\"(\"", "\")\"", "\"[\"",
    "// {", "// }", "# {", "# }", "#fff", "} {", "{ }", "x(", ") y", "a [ b ]", "}}", "{{", "é {",
    "日本 (", "→ [",
];

#[derive(Clone, Debug)]
struct Row {
    op: u8,
    jitter: u8,
    words: Vec<String>,
    wild: Vec<usize>,
}

fn indent_for(style: Style, depth: usize, flavour: u8) -> String {
    match style {
        Style::Spaces2 => "  ".repeat(depth),
        Style::Spaces4 => "    ".repeat(depth),
        Style::Tabs => "\t".repeat(depth),
        // Another mix on each line: only the targets that ignore the indent run here.
        Style::Mixed => match flavour {
            0 => "\t".repeat(depth),
            1 => "  ".repeat(depth),
            _ => format!(
                "{}{}",
                "\t".repeat(depth.min(1)),
                "  ".repeat(depth.saturating_sub(1))
            ),
        },
    }
}

/// Rows become lines: openers push a closer, closers pop it, so a file is mostly
/// balanced; wild rows and an unfinished stack unbalance it.
fn build_lines(rows: &[Row], style: Style, close_all: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut stack: Vec<char> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let words = row.words.join(" ");
        let wild: Vec<&str> = row.wild.iter().map(|pick| WILD[*pick]).collect();
        let op = if index == 0 && row.op == 8 {
            10
        } else {
            row.op
        };
        let (depth, body) = match op {
            0 | 1 => (stack.len(), format!("{words} {{")),
            2 => (stack.len(), format!("{words} = [")),
            3 => (stack.len(), format!("{words}(")),
            4..=7 if !stack.is_empty() => {
                let closer = stack.pop().unwrap_or('}');
                (
                    stack.len(),
                    format!("{closer}{}", [",", "", ";"][usize::from(row.jitter)]),
                )
            }
            8 => {
                lines.push(["", "  ", "\t"][usize::from(row.jitter)].to_string());
                continue;
            }
            9 => (stack.len(), wild.join(" ")),
            _ => (stack.len() + usize::from(row.jitter == 1), words),
        };
        match op {
            0 | 1 => stack.push('}'),
            2 => stack.push(']'),
            3 => stack.push(')'),
            _ => {}
        }
        let indent = indent_for(style, depth, row.jitter);
        let line = format!("{indent}{} {body}", File::token(index + 1));
        lines.push(line.trim_end().to_string());
    }
    // Most files end balanced; the rest keep an unclosed opener.
    if close_all {
        while let Some(closer) = stack.pop() {
            let token = File::token(lines.len() + 1);
            lines.push(format!(
                "{}{token} {closer}",
                indent_for(style, stack.len(), 0)
            ));
        }
    }
    lines
}

fn row_strategy() -> impl Strategy<Value = Row> {
    (
        0u8..12,
        0u8..3,
        prop::collection::vec("[a-zé日ß]{1,5}", 1..=2),
        prop::collection::vec(0..WILD.len(), 1..=3),
    )
        .prop_map(|(op, jitter, words, wild)| Row {
            op,
            jitter,
            words,
            wild,
        })
}

fn style_strategy() -> impl Strategy<Value = Style> {
    prop_oneof![
        Just(Style::Spaces2),
        Just(Style::Spaces4),
        Just(Style::Tabs),
        Just(Style::Mixed)
    ]
}

fn new_line() -> impl Strategy<Value = String> {
    let indent = prop::sample::select(vec![
        "", "", "  ", "    ", "      ", "        ", "\t", "\t\t", "\t  ", "  \t",
    ]);
    let body = prop_oneof![
        1 => Just(String::new()),
        5 => "[a-zé日]{1,5}( [a-zé日]{1,5}){0,2}",
        3 => prop::sample::select(WILD.to_vec()).prop_map(str::to_string),
    ];
    (indent, body).prop_map(|(indent, body)| {
        if body.is_empty() {
            body
        } else {
            format!("{indent}{body}")
        }
    })
}

#[derive(Clone, Copy, Debug)]
struct Aim {
    form: u8,
    line: usize,
    extra: usize,
}

#[derive(Clone, Debug)]
struct Seed {
    verb: u8,
    aim: Aim,
    anchor: Aim,
    side: u8,
    with: Vec<String>,
}

fn aim_strategy() -> impl Strategy<Value = Aim> {
    (0u8..9, 0usize..64, 0usize..3).prop_map(|(form, line, extra)| Aim { form, line, extra })
}

fn seed_strategy() -> impl Strategy<Value = Seed> {
    (
        0u8..8,
        aim_strategy(),
        aim_strategy(),
        0u8..8,
        prop::collection::vec(new_line(), 1..=4),
    )
        .prop_map(|(verb, aim, anchor, side, with)| Seed {
            verb,
            aim,
            anchor,
            side,
            with,
        })
}

fn target_from(lines: &[String], style: Style, aim: Aim) -> Target {
    let mut texts = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !is_blank(line) {
            texts.push(index + 1);
        }
    }
    let mut number = texts[aim.line % texts.len()];
    let kind = match aim.form {
        0 => return Target::Line(number),
        1 => {
            let start = aim.line % lines.len() + 1;
            return Target::Lines(start, (start + aim.extra).min(lines.len()));
        }
        // Mixed indents have no documented order, so no indent block there.
        2 | 3 if matches!(style, Style::Mixed) => Kind::Brace,
        2 | 3 => Kind::Indent,
        4 | 5 => Kind::Brace,
        6 => Kind::Bracket,
        7 => Kind::Paren,
        _ => {
            // finding: a paragraph block that starts below its first line (docs:
            // a block starts at the where line) takes the lines above it too.
            while number > 1 && !is_blank(&lines[number - 2]) {
                number -= 1;
            }
            Kind::Para
        }
    };
    // Most delimiter blocks start on a line that has the opener; the rest probe the refusal.
    if let Some(open) = opener(kind)
        && aim.extra != 2
    {
        let mut openers = Vec::new();
        for line in &texts {
            if code_chars(&lines[line - 1]).contains(&open) {
                openers.push(*line);
            }
        }
        if !openers.is_empty() {
            number = openers[aim.line % openers.len()];
        }
    }
    Target::Block(kind, number)
}

fn opener(kind: Kind) -> Option<char> {
    match kind {
        Kind::Brace => Some('{'),
        Kind::Bracket => Some('['),
        Kind::Paren => Some('('),
        Kind::Indent | Kind::Para => None,
    }
}

fn overlaps(first: (usize, usize), second: (usize, usize)) -> bool {
    first.0 <= second.1 && second.0 <= first.1
}

fn place_from(lines: &[String], style: Style, seed: &Seed, moved: Option<(usize, usize)>) -> Place {
    let target = target_from(lines, style, seed.anchor);
    let place = match seed.side {
        0..=2 => Place::Before(target),
        3..=5 => Place::After(target),
        6 => Place::Top,
        _ => Place::Bottom,
    };
    // A move never goes into its own lines.
    if let (Some(moved), Some(anchor)) = (moved, span_of(lines, target))
        && matches!(place, Place::Before(_) | Place::After(_))
        && overlaps(moved, anchor)
    {
        return Place::Bottom;
    }
    place
}

fn edit_from(lines: &[String], style: Style, seed: &Seed) -> Edit {
    let target = target_from(lines, style, seed.aim);
    let with = seed.with.clone();
    match seed.verb {
        0..=2 => Edit::Replace { target, with },
        3 => Edit::Delete { target },
        4 | 5 => Edit::Insert {
            place: place_from(lines, style, seed, None),
            with,
        },
        _ => Edit::Move {
            target,
            place: place_from(lines, style, seed, span_of(lines, target)),
        },
    }
}

#[derive(Clone, Debug)]
struct Case {
    file: File,
    edit: Edit,
}

fn case_strategy() -> impl Strategy<Value = Case> {
    (
        style_strategy(),
        prop::collection::vec(row_strategy(), 1..=16),
        any::<bool>(),
        any::<bool>(),
        prop_oneof![3 => Just(true), 1 => Just(false)],
        seed_strategy(),
    )
        .prop_map(|(style, rows, crlf, final_eol, close_all, seed)| {
            let lines = build_lines(&rows, style, close_all);
            let edit = edit_from(&lines, style, &seed);
            // A file with no line end at all cannot be CRLF.
            // A last empty line needs its line end, or its bytes are those of one line fewer.
            let final_eol = final_eol || lines.last().is_some_and(String::is_empty);
            let crlf = crlf && (lines.len() > 1 || final_eol);
            let file = File {
                lines,
                eol: if crlf { "\r\n" } else { "\n" },
                final_eol,
            };
            Case { file, edit }
        })
}

// ---- properties -----------------------------------------------------------------

fn note_text(note: &Note) -> String {
    if note.margin {
        return "note: tx dropped the spaces before every new line: the file indents with tabs"
            .to_string();
    }
    if note.deeper > 0 {
        let plural = if note.count == 1 { "" } else { "s" };
        return format!(
            "note: tx moved {} new line{plural} 2 spaces left: the file indents by 4 spaces, and the first new line was {} deeper than the line above",
            note.count, note.deeper
        );
    }
    let plural = if note.count == 1 { "" } else { "s" };
    format!(
        "note: tx aligned {} new line{plural} to the indent of line {}: {}",
        note.count, note.line, note.indent
    )
}

fn check(case: &Case) -> Result<(), TestCaseError> {
    let program = render(&case.edit, &case.file.lines);
    let (workspace, response) = exec_on(&case.file, &program);
    match expected(&case.file, &case.edit) {
        Expected::Refused => {
            prop_assert_eq!(response.exit_code, 2, "{}\n{}", program, response.output);
            assert_nothing_staged(&workspace);
            prop_assert_eq!(text(&workspace, PATH), case.file.bytes(), "{}", program);
        }
        Expected::Done { text: want, note } => {
            prop_assert_eq!(response.exit_code, 0, "{}\n{}", program, response.output);
            prop_assert_eq!(
                text(&workspace, PATH),
                want,
                "{}\n{}",
                program,
                response.output
            );
            match note {
                Some(note) => prop_assert!(
                    response.output.contains(&note_text(&note)),
                    "{}\nwant {}\n{}",
                    program,
                    note_text(&note),
                    response.output
                ),
                None => prop_assert!(
                    !response.output.contains("note:"),
                    "{}\n{}",
                    program,
                    response.output
                ),
            }
        }
    }
    Ok(())
}

proptest! {
    #[test]
    fn indent_and_blocks_match_the_model(case in case_strategy()) {
        check(&case)?;
    }
}

// ---- checks on the model and the generator --------------------------------------

#[test]
fn para_block_starts_at_the_where_line() {
    let (mut workspace, _disk) = setup(&[(PATH, "alpha\nbravo\ncharlie\n\ndelta\n")]);
    let program = "delete {\n  file { f.txt }\n  target { block para }\n  where { bravo }\n}\n";
    let response = run(&mut workspace, program);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    // docs/exec.md: "A block always starts at the line that where locates."
    assert_eq!(text(&workspace, PATH), "alpha\n\ndelta\n");
}

#[test]
fn model_agrees_with_the_hand_written_alignment_tests() {
    let lines = |text: &[&str]| -> Vec<String> { text.iter().map(ToString::to_string).collect() };
    // align_tests.rs: block_too_deep_is_shifted_left, later_lines_less_indented,
    // shift_left_impossible, tabs_against_spaces_is_refused, nothing_changes.
    let shifted = align_replace("  foo", &lines(&["      a", "        b"])).map(|done| done.lines);
    assert_eq!(shifted, Some(lines(&["  a", "    b"])));
    let right = align_replace("    foo", &lines(&["  a", "b"])).map(|done| done.lines);
    assert_eq!(right, Some(lines(&["    a", "  b"])));
    assert!(align_replace("  foo", &lines(&["      a", "  b"])).is_none());
    assert!(align_replace("\tfoo", &lines(&["  bar", "baz"])).is_none());
    let margin = align_replace("\tfoo", &lines(&["  bar", "  \tbaz"])).map(|done| done.lines);
    assert_eq!(margin, Some(lines(&["\tbar", "\t\tbaz"])));
    assert_eq!(
        align_replace("", &lines(&["  bar"])).map(|done| done.shifted),
        Some(0)
    );
    // exec_tests.rs: every_block_kind_deletes_its_block (indent: the blank line stays).
    let blocks =
        File::from_text("def run():\n    a = 1\n\nfn b() {\n    x;\n}\nitems = [\n  1,\n]\n");
    assert_eq!(block_span(&blocks.lines, Kind::Indent, 1), Some((1, 2)));
    assert_eq!(block_span(&blocks.lines, Kind::Brace, 4), Some((4, 6)));
    assert_eq!(block_span(&blocks.lines, Kind::Bracket, 7), Some((7, 9)));
    assert_eq!(block_span(&blocks.lines, Kind::Brace, 2), None);
}

#[test]
fn generator_health() {
    const CASES: usize = 600;
    let config = Config {
        cases: 600,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner =
        TestRunner::new_with_rng(config, TestRng::from_seed(RngAlgorithm::ChaCha, &[11; 32]));
    let strategy = case_strategy();
    let (mut accepted, mut aligned, mut blocks_found, mut blocks) = (0, 0, 0, 0);
    for _ in 0..CASES {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        let program = render(&case.edit, &case.file.lines);
        let (_workspace, response) = exec_on(&case.file, &program);
        accepted += usize::from(response.exit_code == 0);
        aligned += usize::from(response.output.contains("note: tx aligned"));
        if let Edit::Replace {
            target: Target::Block(kind, line),
            ..
        }
        | Edit::Delete {
            target: Target::Block(kind, line),
        } = case.edit
        {
            blocks += 1;
            blocks_found += usize::from(block_span(&case.file.lines, kind, line).is_some());
        }
    }
    eprintln!(
        "indent: tx accepts {accepted} of {CASES}; aligned {aligned}; block targets {blocks}, found {blocks_found}"
    );
    assert!(
        (CASES * 4 / 10..=CASES * 95 / 100).contains(&accepted),
        "accepted {accepted}"
    );
    assert!(aligned >= CASES / 20, "aligned {aligned}");
    assert!(
        blocks >= CASES / 10 && blocks_found * 2 >= blocks,
        "blocks {blocks} found {blocks_found}"
    );
}
