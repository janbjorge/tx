//! Agent-like mistakes in programs: the parser refuses them, and the fix
//! that it offers must parse.
//!
//! The generator prints a valid program, then makes the mistakes that agents
//! make in the bench reports: layout slips, a value in the wrong form, a lone
//! brace in an anchor, fields in the wrong order, a bad name or version. The
//! parser may accept a mistake only if it reads the original program. When
//! it refuses, every diagnostic names a line that exists, and the program
//! or the line that it offers as a fix must parse.

use proptest::prelude::*;
use proptest::sample::{Index, select};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use super::{BYTE_ORDER_MARK, program, verbs};
use crate::lines::FIELD_NAMES;
use crate::{
    BlockKind, Diagnostic, FileRef, Place, Program, Statement, Target, Verb, parse,
    render_rejection,
};

const SEND_IT: &str = "tx read your program as the program below; send it";
const UNKNOWN_VERBS: [&str; 6] = ["change", "remove", "edit", "append", "copy", "Replace2"];
const UNKNOWN_FIELDS: [&str; 6] = ["contains", "text", "pattern", "path", "content", "at"];
const TRAILING: [&str; 3] = [" ", "  ", "\t"];
const PLACE_LOCATORS: [&str; 5] = ["where", "first", "last", "from", "until"];
const STRUCTURE: [Role; 3] = [Role::Verb, Role::Field, Role::Close];

/// "Same": the mistake keeps the meaning, so a reading of it is the original
/// program. "Changed": the mistake alters the program, so tx may only refuse it.
/// "Read": the mistake is only layout that tx drops, so tx reads the original.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Same,
    Changed,
    Read,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Blank,
    Verb,
    Close,
    Field,
    Value,
}

/// The lines of a printed program and the role of each line. The walk is
/// written from the notation: a value line sits between a "NAME {" line and
/// the "}" at the indent of NAME.
struct Doc {
    lines: Vec<String>,
    roles: Vec<Role>,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

impl Doc {
    fn new(text: &str) -> Self {
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        let mut roles = Vec::new();
        let mut block: Option<usize> = None;
        let mut in_to = false;
        for line in &lines {
            let indent = indent_of(line);
            if let Some(open) = block {
                if indent == open && line.len() == open + 1 && line.ends_with('}') {
                    block = None;
                    roles.push(Role::Close);
                } else {
                    roles.push(Role::Value);
                }
                continue;
            }
            let role = if line.is_empty() {
                Role::Blank
            } else if indent == 0 {
                in_to = false;
                if line == "}" { Role::Close } else { Role::Verb }
            } else if in_to && line == "  }" {
                in_to = false;
                Role::Close
            } else {
                if line.ends_with(" {") {
                    if line.trim_start() == "to {" {
                        in_to = true;
                    } else {
                        block = Some(indent);
                    }
                }
                Role::Field
            };
            roles.push(role);
        }
        Self { lines, roles }
    }

    fn text(&self) -> String {
        format!("{}\n", self.lines.join("\n"))
    }

    fn rows(&self, wanted: &[Role]) -> Vec<usize> {
        let mut rows = Vec::new();
        for (at, role) in self.roles.iter().enumerate() {
            if wanted.contains(role) {
                rows.push(at);
            }
        }
        rows
    }

    fn indent(&self, at: usize) -> usize {
        indent_of(&self.lines[at])
    }

    /// The word that opens a field or verb row.
    fn word(&self, at: usize) -> &str {
        self.lines[at][self.indent(at)..]
            .split(' ')
            .next()
            .unwrap_or("")
    }

    /// The indent of the lines of the value block that holds row "at".
    fn value_indent(&self, at: usize) -> usize {
        let mut head = at;
        while self.roles[head] != Role::Field || !self.lines[head].ends_with(" {") {
            head -= 1;
        }
        self.indent(head) + 2
    }

    /// The last row of the field that starts at row "at".
    fn unit_end(&self, at: usize) -> usize {
        if !self.lines[at].ends_with(" {") {
            return at;
        }
        let indent = self.indent(at);
        for next in at + 1..self.lines.len() {
            if self.roles[next] == Role::Close && self.indent(next) == indent {
                return next;
            }
        }
        at
    }

    /// True for the "}" of a value block: with the wrong indent, it is text.
    fn closes_value_block(&self, at: usize) -> bool {
        let indent = self.indent(at);
        if self.roles[at] != Role::Close || indent == 0 {
            return false;
        }
        for above in (0..at).rev() {
            if self.roles[above] == Role::Field && self.indent(above) == indent {
                return self.lines[above].trim() != "to {";
            }
        }
        false
    }

    /// The name, indent and value of a field written on one line.
    fn inline(&self, at: usize) -> Option<(usize, &str, &str)> {
        if self.roles[at] != Role::Field {
            return None;
        }
        let text = self.lines[at].trim_start();
        let name = text.split(' ').next()?;
        if !FIELD_NAMES.contains(&name) {
            return None;
        }
        let rest = &text[name.len()..];
        if rest == " { }" {
            return Some((self.indent(at), name, ""));
        }
        let value = rest.strip_prefix(" { ")?.strip_suffix(" }")?;
        Some((self.indent(at), name, value))
    }

    fn inline_rows(&self, keep: fn(&str, &str) -> bool) -> Vec<usize> {
        let mut rows = Vec::new();
        for at in 0..self.lines.len() {
            if let Some((_, name, value)) = self.inline(at)
                && keep(name, value)
            {
                rows.push(at);
            }
        }
        rows
    }
}

fn choose(rows: &[usize], index: Index) -> Option<usize> {
    if rows.is_empty() {
        None
    } else {
        Some(rows[index.index(rows.len())])
    }
}

#[derive(Clone, Debug)]
enum Mutation {
    Crlf,
    CrlfLine(Index),
    Bom,
    NoFinalNewline,
    IndentAll(usize),
    BlankStart,
    BlankEnd,
    BlankRemove(Index),
    BlankDouble(Index),
    BlankInsert(Index),
    SpaceBlank(Index, usize),
    PadBlankValue(Index, usize),
    TrailSpace(Index, usize),
    TabIndent(Index),
    Reindent(Index, i8),
    ReindentValue(Index),
    TabValue(Index),
    UpperName(Index),
    WideEmpty(Index),
    TightBraces(Index, usize),
    UnclosedValue(Index),
    OneLineAsBlock(Index),
    BlockAsInline(Index),
    BraceBlock(Index, bool),
    SwapFields(Index, Index),
    TargetInPlace(Index),
    VersionOnCreate(Index, bool),
    DropFirstLast(Index),
    UnknownVerb(Index, usize),
    UnknownField(Index, usize),
}

fn layout_mutation() -> BoxedStrategy<Mutation> {
    let pick = any::<Index>;
    prop_oneof![
        1 => Just(Mutation::Crlf),
        1 => pick().prop_map(Mutation::CrlfLine),
        1 => Just(Mutation::Bom),
        1 => Just(Mutation::NoFinalNewline),
        1 => (1usize..5).prop_map(Mutation::IndentAll),
        1 => Just(Mutation::BlankStart),
        1 => Just(Mutation::BlankEnd),
        2 => pick().prop_map(Mutation::BlankRemove),
        1 => pick().prop_map(Mutation::BlankDouble),
        2 => pick().prop_map(Mutation::BlankInsert),
        1 => (pick(), 1usize..4).prop_map(|(at, count)| Mutation::SpaceBlank(at, count)),
        2 => (pick(), 0usize..7).prop_map(|(at, count)| Mutation::PadBlankValue(at, count)),
        2 => (pick(), 0..TRAILING.len()).prop_map(|(at, kind)| Mutation::TrailSpace(at, kind)),
        2 => pick().prop_map(Mutation::TabIndent),
        3 => (pick(), select(vec![-2i8, -1, 1, 2])).prop_map(|(at, by)| Mutation::Reindent(at, by)),
        2 => pick().prop_map(Mutation::ReindentValue),
        1 => pick().prop_map(Mutation::TabValue),
    ]
    .boxed()
}

fn shape_mutation() -> BoxedStrategy<Mutation> {
    let pick = any::<Index>;
    prop_oneof![
        1 => pick().prop_map(Mutation::UpperName),
        1 => pick().prop_map(Mutation::WideEmpty),
        2 => (pick(), 0usize..3).prop_map(|(at, shape)| Mutation::TightBraces(at, shape)),
        2 => pick().prop_map(Mutation::UnclosedValue),
        3 => pick().prop_map(Mutation::OneLineAsBlock),
        2 => pick().prop_map(Mutation::BlockAsInline),
        2 => (pick(), any::<bool>()).prop_map(|(at, nested)| Mutation::BraceBlock(at, nested)),
        2 => (pick(), pick()).prop_map(|(at, field)| Mutation::SwapFields(at, field)),
        2 => pick().prop_map(Mutation::TargetInPlace),
        1 => (pick(), any::<bool>()).prop_map(|(at, zero)| Mutation::VersionOnCreate(at, zero)),
        2 => pick().prop_map(Mutation::DropFirstLast),
        1 => (pick(), 0..UNKNOWN_VERBS.len()).prop_map(|(at, name)| Mutation::UnknownVerb(at, name)),
        1 => (pick(), 0..UNKNOWN_FIELDS.len())
            .prop_map(|(at, name)| Mutation::UnknownField(at, name)),
    ]
    .boxed()
}

fn mutation() -> BoxedStrategy<Mutation> {
    prop_oneof![layout_mutation(), shape_mutation()].boxed()
}

/// Whitespace slips in the lines between and around statements.
fn spacing(doc: &mut Doc, mutation: &Mutation) -> Kind {
    match mutation {
        Mutation::BlankRemove(index) => {
            if let Some(at) = choose(&doc.rows(&[Role::Blank]), *index) {
                doc.lines.remove(at);
            }
        }
        Mutation::BlankDouble(index) => {
            if let Some(at) = choose(&doc.rows(&[Role::Blank]), *index) {
                doc.lines.insert(at, String::new());
            }
        }
        Mutation::BlankInsert(index) => {
            if let Some(at) = choose(&doc.rows(&STRUCTURE), *index) {
                // Before the "}" of a value block, the new line would be a value line.
                if !doc.closes_value_block(at) {
                    doc.lines.insert(at, String::new());
                }
            }
        }
        Mutation::SpaceBlank(index, count) => {
            if let Some(at) = choose(&doc.rows(&[Role::Blank]), *index) {
                doc.lines[at] = " ".repeat(*count);
            }
        }
        Mutation::PadBlankValue(index, count) => pad_blank_value(doc, *index, *count),
        Mutation::TrailSpace(index, kind) => {
            if let Some(at) = choose(&doc.rows(&STRUCTURE), *index) {
                let step = close_kind(doc, at);
                doc.lines[at].push_str(TRAILING[*kind]);
                return step;
            }
        }
        _ => return indentation(doc, mutation),
    }
    Kind::Same
}

/// ADR-0011: a block line of no more spaces than the value indent is an empty line.
fn pad_blank_value(doc: &mut Doc, index: Index, count: usize) {
    let mut empty = Vec::new();
    for at in doc.rows(&[Role::Value]) {
        if doc.lines[at].is_empty() {
            empty.push(at);
        }
    }
    let Some(at) = choose(&empty, index) else {
        return;
    };
    let mut head = at;
    while doc.roles[head] != Role::Field || !doc.lines[head].ends_with(" {") {
        head -= 1;
    }
    doc.lines[at] = " ".repeat(count.min(doc.indent(head) + 2));
}

/// True when the value line is in the `with` of a replace, insert or create.
fn is_new_lines(doc: &Doc, at: usize) -> bool {
    let mut head = at;
    while head > 0 && (doc.roles[head] != Role::Field || !doc.lines[head].ends_with(" {")) {
        head -= 1;
    }
    let mut verb = head;
    while verb > 0 && doc.roles[verb] != Role::Verb {
        verb -= 1;
    }
    doc.word(head) == "with" && doc.word(verb) != "sub"
}

fn indentation(doc: &mut Doc, mutation: &Mutation) -> Kind {
    match mutation {
        Mutation::TabIndent(index) => {
            if let Some(at) = choose(&doc.rows(&STRUCTURE), *index) {
                let indent = doc.indent(at);
                let kind = indent_kind(doc, at);
                let tabs = "\t".repeat(indent.div_ceil(2).max(1));
                doc.lines[at] = format!("{tabs}{}", &doc.lines[at][indent..]);
                return kind;
            }
        }
        Mutation::Reindent(index, by) => {
            if let Some(at) = choose(&doc.rows(&STRUCTURE), *index) {
                let indent = doc.indent(at);
                let kind = indent_kind(doc, at);
                let wanted = indent.saturating_add_signed(isize::from(*by));
                // finding: a "}" of a value block at the margin of its value is read as the
                // end of the block, with value lines two deeper (see "margin_closer").
                if wanted == 4 && indent == 2 && doc.closes_value_block(at) {
                    return Kind::Same;
                }
                doc.lines[at] = format!("{}{}", " ".repeat(wanted), &doc.lines[at][indent..]);
                // finding: a field on one line holds no text, so its indent is only layout.
                let one_line = doc.roles[at] == Role::Field && !doc.lines[at].ends_with(" {");
                if one_line {
                    return Kind::Read;
                }
                return kind;
            }
        }
        Mutation::ReindentValue(index) => {
            let mut filled = Vec::new();
            for at in doc.rows(&[Role::Value]) {
                if !doc.lines[at].is_empty() && doc.indent(at) == doc.value_indent(at) {
                    filled.push(at);
                }
            }
            if let Some(at) = choose(&filled, *index) {
                // One space more would be part of the value, so only take one away.
                doc.lines[at].remove(0);
                return Kind::Changed;
            }
        }
        Mutation::TabValue(index) => {
            if let Some(at) = choose(&doc.rows(&[Role::Value]), *index) {
                // A tab-led line of new lines is text as written, not a slip.
                if is_new_lines(doc, at) {
                    return Kind::Same;
                }
                if doc.lines[at].starts_with("    ") {
                    doc.lines[at].replace_range(..4, "\t\t");
                }
                return Kind::Changed;
            }
        }
        _ => return rewrite(doc, mutation),
    }
    Kind::Same
}

// finding: a wrong indent or a space after the head or the "}" of a value block
// ends in "has no closing }" or in two opposite errors, with no corrected program.
// A wrong indent on the head moves the line that closes the block.
fn indent_kind(doc: &Doc, at: usize) -> Kind {
    let block_head = doc.roles[at] == Role::Field && doc.lines[at].ends_with(" {");
    if block_head {
        Kind::Changed
    } else {
        close_kind(doc, at)
    }
}

/// A wrong indent on the "}" of a value block makes that line text.
fn close_kind(doc: &Doc, at: usize) -> Kind {
    if doc.closes_value_block(at) {
        Kind::Changed
    } else {
        Kind::Same
    }
}

fn any_value(_name: &str, _value: &str) -> bool {
    true
}

fn filled_value(_name: &str, value: &str) -> bool {
    !value.is_empty()
}

fn empty_value(_name: &str, value: &str) -> bool {
    value.is_empty()
}

// A value with white space at an end is a guess in a tight spelling: tx trims it.
fn plain_value(_name: &str, value: &str) -> bool {
    !value.is_empty() && value.trim() == value
}

fn lone_brace(_name: &str, value: &str) -> bool {
    value == "}"
}

/// A field in another spelling.
fn rewrite(doc: &mut Doc, mutation: &Mutation) -> Kind {
    match mutation {
        Mutation::UpperName(index) => {
            if let Some(at) = choose(&doc.rows(&[Role::Verb, Role::Field]), *index) {
                let indent = doc.indent(at);
                let Some(first) = doc.lines[at][indent..].chars().next() else {
                    return Kind::Same;
                };
                let upper = first.to_uppercase().to_string();
                doc.lines[at].replace_range(indent..indent + first.len_utf8(), &upper);
            }
        }
        Mutation::WideEmpty(index) => {
            if let Some(at) = choose(&doc.inline_rows(empty_value), *index) {
                doc.lines[at] = doc.lines[at].replace("{ }", "{  }");
            }
        }
        // No closing brace. A value that ends with "}" reads as a tight close, so it stays out.
        Mutation::UnclosedValue(index) => {
            let rows = doc.inline_rows(|_, value| plain_value("", value) && !value.ends_with('}'));
            if let Some(at) = choose(&rows, *index) {
                let (indent, name, value) = doc.inline(at).unwrap_or_default();
                doc.lines[at] = format!("{}{name} {{ {value}", " ".repeat(indent));
                return Kind::Changed;
            }
        }
        Mutation::TightBraces(index, shape) => {
            if let Some(at) = choose(&doc.inline_rows(plain_value), *index) {
                let (indent, name, value) = doc.inline(at).unwrap_or_default();
                let pad = " ".repeat(indent);
                doc.lines[at] = match shape {
                    0 => format!("{pad}{name} {{{value} }}"),
                    1 => format!("{pad}{name} {{ {value}}}"),
                    _ => format!("{pad}{name}{{ {value} }}"),
                };
            }
        }
        Mutation::OneLineAsBlock(index) => {
            if let Some(at) = choose(&doc.inline_rows(filled_value), *index) {
                let (indent, name, value) = doc.inline(at).unwrap_or_default();
                let pad = " ".repeat(indent);
                let block = vec![
                    format!("{pad}{name} {{"),
                    format!("{pad}  {value}"),
                    format!("{pad}}}"),
                ];
                doc.lines.splice(at..=at, block);
            }
        }
        Mutation::BlockAsInline(index) => return block_as_inline(doc, *index),
        Mutation::BraceBlock(index, nested) => {
            if let Some(at) = choose(&doc.inline_rows(lone_brace), *index) {
                let (indent, name, _) = doc.inline(at).unwrap_or_default();
                let pad = " ".repeat(indent);
                let mut block = vec![format!("{pad}{name} {{")];
                if *nested {
                    // A lone "}" at the indent of the value is the value itself.
                    block.extend([format!("{pad}  }}"), format!("{pad}}}")]);
                    doc.lines.splice(at..=at, block);
                    return Kind::Same;
                }
                // A lone "}" at the indent of NAME closes the block with no value.
                block.extend([format!("{pad}}}"), format!("{pad}}}")]);
                doc.lines.splice(at..=at, block);
                return Kind::Changed;
            }
        }
        _ => return restructure(doc, mutation),
    }
    Kind::Same
}

fn block_as_inline(doc: &mut Doc, index: Index) -> Kind {
    let mut rows = Vec::new();
    for at in doc.rows(&[Role::Field]) {
        let shaped = doc.lines[at].ends_with(" {")
            && doc.word(at) != "to"
            && at + 2 < doc.lines.len()
            && doc.roles[at + 1] == Role::Value
            && doc.lines[at + 1].starts_with(&" ".repeat(doc.indent(at) + 2))
            && !doc.lines[at + 1].trim().is_empty()
            // A value that ends with "{ " is a guess in the one-line form: tx drops the space.
            && !doc.lines[at + 1].ends_with("{ ")
            && doc.roles[at + 2] == Role::Close;
        if shaped {
            rows.push(at);
        }
    }
    let Some(at) = choose(&rows, index) else {
        return Kind::Same;
    };
    let indent = doc.indent(at);
    let name = doc.word(at).to_string();
    let value = doc.lines[at + 1][indent + 2..].to_string();
    let line = format!("{}{name} {{ {value} }}", " ".repeat(indent));
    doc.lines.splice(at..=at + 2, [line]);
    // The reading of a value that ends with a space may drop the space.
    Kind::Changed
}

/// Fields in another place, with another name, or missing.
fn restructure(doc: &mut Doc, mutation: &Mutation) -> Kind {
    match mutation {
        Mutation::SwapFields(index, field) => swap_fields(doc, *index, *field),
        Mutation::TargetInPlace(index) => target_in_place(doc, *index),
        Mutation::VersionOnCreate(index, zero) => {
            let mut rows = Vec::new();
            let mut creating = false;
            for at in 0..doc.lines.len() {
                if doc.roles[at] == Role::Verb {
                    creating = doc.lines[at] == "create {";
                }
                if creating && doc.inline(at).is_some_and(|(_, name, _)| name == "file") {
                    rows.push(at);
                }
            }
            if let Some(at) = choose(&rows, *index) {
                let (indent, _, path) = doc.inline(at).unwrap_or_default();
                let version = if *zero { "@v0" } else { "@v3" };
                doc.lines[at] = format!("{}file {{ {path}{version} }}", " ".repeat(indent));
            }
            Kind::Changed
        }
        Mutation::DropFirstLast(index) => {
            let mut rows = Vec::new();
            for at in doc.rows(&[Role::Field]) {
                if matches!(doc.word(at), "first" | "last") {
                    rows.push(at);
                }
            }
            if let Some(at) = choose(&rows, *index) {
                let end = doc.unit_end(at);
                doc.lines.drain(at..=end);
            }
            Kind::Changed
        }
        Mutation::UnknownVerb(index, name) => {
            if let Some(at) = choose(&doc.rows(&[Role::Verb]), *index) {
                doc.lines[at] = format!("{} {{", UNKNOWN_VERBS[*name]);
            }
            Kind::Changed
        }
        Mutation::UnknownField(index, name) => {
            let mut rows = Vec::new();
            for at in doc.rows(&[Role::Field]) {
                if doc.word(at) != "to" {
                    rows.push(at);
                }
            }
            if let Some(at) = choose(&rows, *index) {
                let indent = doc.indent(at);
                let old = doc.word(at).len();
                doc.lines[at].replace_range(indent..indent + old, UNKNOWN_FIELDS[*name]);
            }
            Kind::Changed
        }
        _ => Kind::Same,
    }
}

/// Two neighbour fields of one statement change places.
fn swap_fields(doc: &mut Doc, index: Index, field: Index) -> Kind {
    let Some(verb) = choose(&doc.rows(&[Role::Verb]), index) else {
        return Kind::Same;
    };
    let mut units = Vec::new();
    let mut at = verb + 1;
    while at < doc.lines.len() && !(doc.roles[at] == Role::Close && doc.indent(at) == 0) {
        let end = doc.unit_end(at);
        units.push((at, end));
        at = end + 1;
    }
    if units.len() < 2 {
        return Kind::Same;
    }
    let first = units[field.index(units.len() - 1)];
    let second = units[units.iter().position(|unit| *unit == first).unwrap_or(0) + 1];
    let mut swapped = doc.lines[second.0..=second.1].to_vec();
    swapped.extend_from_slice(&doc.lines[first.0..=first.1]);
    doc.lines.splice(first.0..=second.1, swapped);
    Kind::Same
}

/// The target of a place, written as a field inside "place { }".
fn target_in_place(doc: &mut Doc, index: Index) -> Kind {
    let mut rows = Vec::new();
    for at in doc.inline_rows(any_value) {
        if doc.word(at) == "place" {
            rows.push(at);
        }
    }
    let Some(at) = choose(&rows, index) else {
        return Kind::Same;
    };
    let (indent, _, words) = doc.inline(at).unwrap_or_default();
    let pad = " ".repeat(indent);
    let mut block = vec![
        format!("{pad}place {{"),
        format!("{pad}  target {{ {words} }}"),
    ];
    let mut end = at;
    while end + 1 < doc.lines.len()
        && doc.roles[end + 1] == Role::Field
        && PLACE_LOCATORS.contains(&doc.word(end + 1))
    {
        let last = doc.unit_end(end + 1);
        for row in end + 1..=last {
            block.push(format!("  {}", doc.lines[row]));
        }
        end = last;
    }
    block.push(format!("{pad}}}"));
    doc.lines.splice(at..=end, block);
    Kind::Changed
}

/// The mutated text, and whether the mistake keeps the meaning of the program.
fn apply(mutation: &Mutation, printed: &str) -> (String, Kind) {
    match mutation {
        Mutation::Crlf => return (printed.replace('\n', "\r\n"), Kind::Same),
        Mutation::Bom => return (format!("{BYTE_ORDER_MARK}{printed}"), Kind::Same),
        Mutation::NoFinalNewline => {
            return (printed.trim_end_matches('\n').to_string(), Kind::Same);
        }
        Mutation::BlankStart => return (format!("\n{printed}"), Kind::Same),
        // An agent that indents its heredoc indents every line alike.
        Mutation::IndentAll(count) => {
            let pad = " ".repeat(*count);
            let mut lines = Vec::new();
            for line in printed.split('\n') {
                lines.push(if line.is_empty() {
                    String::new()
                } else {
                    format!("{pad}{line}")
                });
            }
            return (lines.join("\n"), Kind::Same);
        }
        Mutation::BlankEnd => return (format!("{printed}\n"), Kind::Same),
        _ => {}
    }
    let mut doc = Doc::new(printed);
    if let Mutation::CrlfLine(index) = mutation {
        let at = index.index(doc.lines.len());
        doc.lines[at].push('\r');
        return (doc.text(), Kind::Same);
    }
    let kind = spacing(&mut doc, mutation);
    (doc.text(), kind)
}

/// One mistake, or two stacked ones. A stack reads a damaged text, so it may
/// only be refused or read as the original.
/// What tx must do with a single mistake, from the documented rules: a layout
/// slip is refused with the corrected program, a byte order mark is dropped,
/// and a bad name, version, order or line end is refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Must {
    Anything,
    Accept,
    Refuse,
    Correct,
}

fn expectation(mutation: &Mutation, kind: Kind) -> Must {
    match mutation {
        Mutation::Reindent(..) if kind == Kind::Read => Must::Accept,
        Mutation::Bom | Mutation::PadBlankValue(..) | Mutation::IndentAll(_) => Must::Accept,
        Mutation::SpaceBlank(..)
        | Mutation::OneLineAsBlock(_)
        | Mutation::BlockAsInline(_)
        // A text field with a slip that has one reading is read; the others are refused.
        | Mutation::UnclosedValue(_)
        | Mutation::TightBraces(_, 1)
        | Mutation::BraceBlock(_, true) => Must::Anything,
        Mutation::NoFinalNewline
        | Mutation::BlankStart
        | Mutation::BlankEnd
        | Mutation::BlankRemove(_)
        | Mutation::BlankDouble(_)
        | Mutation::TrailSpace(..)
        | Mutation::TabIndent(_)
        | Mutation::Reindent(..)
        | Mutation::UpperName(_)
            if kind == Kind::Same =>
        {
            Must::Correct
        }
        _ => Must::Refuse,
    }
}

/// One mistake, or two stacked ones. A stack reads a damaged text, so it may
/// only be refused or read as the original.
fn mistaken(program: &Program, mutations: &[Mutation]) -> (String, Kind, Must) {
    let printed = program.to_string();
    let mut text = printed.clone();
    let mut kind = Kind::Same;
    let mut must = Must::Anything;
    for mutation in mutations {
        let (next, step) = apply(mutation, &text);
        text = next;
        if step == Kind::Changed || mutations.len() > 1 {
            kind = Kind::Changed;
        }
        if mutations.len() == 1 && text != printed {
            must = expectation(mutation, step);
        }
    }
    (text, kind, must)
}

// A statement whose anchor is a lone brace, the collision of the brace-collision report.
fn anchor_program() -> impl Strategy<Value = Program> {
    let anchors = select(vec!["}", "}", "}", " }", "};", "} }"]);
    (anchors, 0usize..3).prop_map(|(anchor, shape)| {
        let files = vec![FileRef {
            path: "a.rs".to_string(),
            version: None,
        }];
        let verb = match shape {
            0 => Verb::Delete {
                files,
                target: Target::Line {
                    where_text: anchor.to_string(),
                },
            },
            1 => Verb::Replace {
                files,
                target: Target::Lines {
                    start: 3,
                    end: 9,
                    first: Some("fn x(".to_string()),
                    last: Some(anchor.to_string()),
                },
                with: vec!["}".to_string()],
            },
            _ => Verb::Insert {
                files,
                place: Place::After(Target::Block {
                    kind: BlockKind::Brace,
                    where_text: anchor.to_string(),
                }),
                with: vec!["x".to_string(), "}".to_string()],
                as_written: false,
            },
        };
        Program {
            statements: vec![Statement { line: 1, verb }],
        }
    })
}

#[derive(Debug)]
struct Case {
    original: Program,
    text: String,
    kind: Kind,
    must: Must,
}

fn mistaken_program(stack: usize) -> impl Strategy<Value = Case> {
    let mutations = prop::collection::vec(mutation(), 1..=stack);
    (
        prop_oneof![4 => program(), 1 => anchor_program()],
        mutations,
    )
        .prop_map(|(original, mutations)| {
            let (text, kind, must) = mistaken(&original, &mutations);
            Case {
                original,
                text,
                kind,
                must,
            }
        })
}

const PLACEHOLDERS: [&str; 10] = [
    "PATH", "TEXT", "PATTERN", "PLACE", "TARGET", "VALUE", "VERB", "N", "FROM", "UNTIL",
];

/// The text that a "help: write" fix puts in the place of the lines of its
/// error, or None for a template that has words such as TEXT to fill.
fn apply_write_fix(mutant: &str, error: &Diagnostic) -> Option<String> {
    let help = error.help.as_ref()?;
    if help.text != "write" || help.lines.is_empty() {
        return None;
    }
    for line in &help.lines {
        for word in line.split(|ch: char| !ch.is_ascii_alphanumeric()) {
            if PLACEHOLDERS.contains(&word) {
                return None;
            }
        }
    }
    let body = mutant.strip_prefix(BYTE_ORDER_MARK).unwrap_or(mutant);
    let mut lines: Vec<&str> = body.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let start = error.line.checked_sub(1).filter(|at| *at < lines.len())?;
    let mut end = start;
    if lines[start].ends_with(" {") {
        // The fix of a block is one line: the old value lines go.
        let close = format!("{}}}", " ".repeat(indent_of(lines[start])));
        end = lines[start..].iter().position(|line| *line == close)? + start;
    }
    let mut fixed: Vec<&str> = lines[..start].to_vec();
    fixed.extend(help.lines.iter().map(String::as_str));
    fixed.extend_from_slice(&lines[end + 1..]);
    Some(format!("{}\n", fixed.join("\n")))
}

fn inside_to(mutant: &str, number: usize) -> bool {
    let body = mutant.strip_prefix(BYTE_ORDER_MARK).unwrap_or(mutant);
    let line = body.split('\n').nth(number.saturating_sub(1)).unwrap_or("");
    indent_of(line) >= 4
}

#[derive(Default)]
struct Verdict {
    accepted: bool,
    corrected: bool,
    fixed: bool,
}

fn line_count(mutant: &str) -> usize {
    let body = mutant.strip_prefix(BYTE_ORDER_MARK).unwrap_or(mutant);
    let count = body.split('\n').count();
    if body.ends_with('\n') {
        count - 1
    } else {
        count
    }
}

/// The properties of one mistaken program.
fn judge(case: &Case) -> Result<Verdict, TestCaseError> {
    let mutant = case.text.as_str();
    let mut verdict = Verdict::default();
    let failure = match parse(mutant) {
        Ok(parsed) => {
            prop_assert_eq!(
                verbs(&parsed),
                verbs(&case.original),
                "a mistake parsed as another program:\n{}",
                mutant
            );
            prop_assert!(
                matches!(case.must, Must::Anything | Must::Accept),
                "a mistake that tx must refuse was accepted:\n{}",
                mutant
            );
            verdict.accepted = true;
            return Ok(verdict);
        }
        Err(failure) => failure,
    };
    let shown = render_rejection(&failure.errors);
    prop_assert!(shown.contains("nothing staged"));
    prop_assert!(
        case.must != Must::Accept,
        "tx refused a program that it must accept:\n{}\n{}",
        mutant,
        shown
    );
    for error in &failure.errors {
        prop_assert!(
            (1..=line_count(mutant).max(1)).contains(&error.line),
            "line {} is outside the program:\n{}",
            error.line,
            mutant
        );
        verdict.corrected |= check_offered_program(case, error)?;
    }
    if let ([error], Kind::Same) = (failure.errors.as_slice(), case.kind) {
        verdict.fixed = check_line_fix(case, error)?;
    }
    prop_assert!(
        case.must != Must::Correct || verdict.corrected,
        "no corrected program for:\n{}\n{}",
        mutant,
        shown
    );
    Ok(verdict)
}

/// The program that a layout error offers must parse, and a layout slip
/// keeps the meaning, so it must read as the original.
fn check_offered_program(case: &Case, error: &Diagnostic) -> Result<bool, TestCaseError> {
    let Some(help) = &error.help else {
        return Ok(false);
    };
    if help.text != SEND_IT {
        return Ok(false);
    }
    let offered = format!("{}\n", help.lines.join("\n"));
    let Ok(fixed) = parse(&offered) else {
        return Err(TestCaseError::fail(format!(
            "the offered program does not parse:\n{offered}\nfor:\n{}",
            case.text
        )));
    };
    if case.kind == Kind::Same {
        prop_assert_eq!(
            verbs(&fixed),
            verbs(&case.original),
            "offered:\n{}\nfor:\n{}",
            offered,
            case.text
        );
    }
    Ok(true)
}

/// A "help: write" fix, or the advice to remove an empty line, applied to a
/// mistake that keeps the meaning: the result must read as the original.
fn check_line_fix(case: &Case, error: &Diagnostic) -> Result<bool, TestCaseError> {
    let mutant = case.text.as_str();
    // finding: the write fix inside a "to" field has the indent of a statement field.
    let offered = if inside_to(mutant, error.line) {
        None
    } else {
        apply_write_fix(mutant, error)
    };
    let advice = error.help.as_ref().map(|help| help.text.as_str());
    let offered = offered.or_else(|| {
        if advice.is_some_and(|text| text.starts_with("remove this empty line")) {
            remove_line(mutant, error.line)
        } else {
            None
        }
    });
    let Some(offered) = offered else {
        return Ok(false);
    };
    let Ok(fixed) = parse(&offered) else {
        return Err(TestCaseError::fail(format!(
            "the fix does not parse:\n{offered}\nfor:\n{mutant}\nerror: {error}"
        )));
    };
    prop_assert_eq!(
        verbs(&fixed),
        verbs(&case.original),
        "fix:\n{}\nfor:\n{}",
        offered,
        mutant
    );
    Ok(true)
}

fn remove_line(mutant: &str, number: usize) -> Option<String> {
    let body = mutant.strip_prefix(BYTE_ORDER_MARK).unwrap_or(mutant);
    let mut lines: Vec<&str> = body.split('\n').collect();
    let at = number.checked_sub(1).filter(|at| *at < lines.len())?;
    lines.remove(at);
    Some(lines.join("\n"))
}

proptest! {
    #[test]
    fn a_mistake_reads_as_the_original_or_is_refused_with_a_fix(case in mistaken_program(2)) {
        judge(&case)?;
    }

    #[test]
    fn stacked_mistakes_never_panic_and_name_real_lines(case in mistaken_program(4)) {
        if let Err(failure) = parse(&case.text) {
            prop_assert!(!failure.errors.is_empty());
            for error in &failure.errors {
                prop_assert!((1..=line_count(&case.text).max(1)).contains(&error.line));
                prop_assert!(error.snippet.is_some());
            }
        }
    }
}

#[test]
fn generator_health() {
    let strategy = mistaken_program(2);
    let mut runner = TestRunner::deterministic();
    let total: u32 = 2000;
    let (mut changed, mut accepted, mut corrected, mut fixed) = (0u32, 0u32, 0u32, 0u32);
    for _ in 0..total {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        if case.text != case.original.to_string() {
            changed += 1;
        }
        let verdict = judge(&case).unwrap_or_else(|failure| panic!("{failure}"));
        accepted += u32::from(verdict.accepted);
        corrected += u32::from(verdict.corrected);
        fixed += u32::from(verdict.fixed);
    }
    let share = |count: u32| f64::from(count) / f64::from(total);
    eprintln!(
        "repair generator_health: of {total}, changed {changed} ({:.3}), accepted {accepted} ({:.3}), \
         corrected program offered {corrected} ({:.3}), write fix applied {fixed} ({:.3})",
        share(changed),
        share(accepted),
        share(corrected),
        share(fixed),
    );
    assert!(share(changed) > 0.8, "too many no-op mistakes");
    assert!(
        (0.02..=0.4).contains(&share(accepted)),
        "accept share out of range"
    );
    assert!(share(corrected) > 0.1, "layout fixes are rare");
    assert!(share(fixed) > 0.005, "write fixes are rare");
}

#[test]
fn write_fix_inside_to_keeps_the_indent() {
    let mutant = "move {\n  file { _ }\n  target { lines 1..1 }\n  first { }\n  last { }\n  to {\n    file {é }\n    place { before first line }\n  }\n}\n";
    let failure = parse(mutant).unwrap_err();
    let offered = apply_write_fix(mutant, &failure.errors[0]).unwrap();
    assert!(
        parse(&offered).is_ok(),
        "the fix does not parse:\n{offered}"
    );
}

fn offers_corrected_program(mutant: &str) -> bool {
    let failure = parse(mutant).unwrap_err();
    let mut offered = false;
    for error in &failure.errors {
        offered |= error.help.as_ref().is_some_and(|help| help.text == SEND_IT);
    }
    offered
}

#[test]
fn block_head_without_indent_offers_the_corrected_program() {
    let mutant =
        "replace {\n  file { a }\n  target { line }\n  where { x }\nwith {\n    y\n    z\n  }\n}\n";
    assert!(
        offers_corrected_program(mutant),
        "{}",
        parse(mutant).unwrap_err()
    );
}

#[test]
fn block_head_with_a_wrong_indent_offers_the_corrected_program() {
    let mutant = "replace {\n  file { a }\n  target { line }\n  where { x }\n with {\n    y\n    z\n  }\n}\n";
    assert!(
        offers_corrected_program(mutant),
        "{}",
        parse(mutant).unwrap_err()
    );
}

#[test]
fn block_close_with_a_trailing_space_offers_the_corrected_program() {
    let mutant = "replace {\n  file { a }\n  target { line }\n  where { x }\n  with {\n    y\n    z\n  } \n}\n";
    assert!(
        offers_corrected_program(mutant),
        "{}",
        parse(mutant).unwrap_err()
    );
}
