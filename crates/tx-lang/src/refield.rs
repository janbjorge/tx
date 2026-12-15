//! Fields of the wrong shape that have one reading. `refield` rewrites the
//! text of a program that the parser refused. The caller reads the new
//! text again and keeps it only when that read succeeds, so a rewrite
//! never makes tx accept more than the notation allows.

use crate::parse::is_header;

const LOCATORS: [&str; 5] = ["where", "first", "last", "from", "until"];
const TEXT_FIELDS: [&str; 8] = [
    "target", "where", "first", "last", "from", "until", "find", "with",
];

/// One field of a statement, as written.
struct Raw {
    name: String,
    /// The value of a field in one line, with no braces around it.
    one: Option<String>,
    /// The lines of the field, with its closing line.
    lines: Vec<String>,
    /// The program line of the head of the field.
    number: usize,
    /// The program line of each line of the field.
    origin: Vec<usize>,
}

impl Raw {
    fn one_line(name: &str, value: &str, number: usize) -> Self {
        Self {
            name: name.to_string(),
            one: Some(value.to_string()),
            lines: vec![format!("  {name} {{ {value} }}")],
            number,
            origin: vec![number],
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.name == other.name && self.lines == other.lines
    }
}

/// The program with the fields of each statement in their one reading, a
/// note for each rewrite, and for each line of the new text the line of
/// the old text it came from. `None` when no statement needs a rewrite.
pub(crate) fn refield(source: &str) -> Option<(String, Vec<String>, Vec<usize>)> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut origin = Vec::new();
    let mut notes = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let header = lines[at];
        let verb = header
            .trim_end()
            .strip_suffix(" {")
            .filter(|_| is_header(header));
        let close = lines[at + 1..].iter().position(|line| *line == "}");
        let (Some(verb), Some(close)) = (verb, close) else {
            out.push(header.to_string());
            origin.push(at + 1);
            at += 1;
            continue;
        };
        let body = &lines[at + 1..at + 1 + close];
        let mut found = Vec::new();
        let fields = read_fields(body, at + 2).and_then(|fields| fix(verb, fields, &mut found));
        out.push(header.to_string());
        origin.push(at + 1);
        if let Some(fields) = fields {
            notes.append(&mut found);
            for field in fields {
                out.extend(field.lines);
                origin.extend(field.origin);
            }
        } else {
            for (offset, line) in body.iter().enumerate() {
                out.push((*line).to_string());
                origin.push(at + 2 + offset);
            }
        }
        out.push("}".to_string());
        origin.push(at + close + 2);
        at += close + 2;
    }
    (!notes.is_empty()).then(|| (out.join("\n"), notes, origin))
}

/// The fields of a statement body, when each one starts with two spaces
/// and is either one line or a block that ends with `  }`.
fn read_fields(body: &[&str], first_number: usize) -> Option<Vec<Raw>> {
    let mut fields = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let (name, tail) = body[at].strip_prefix("  ")?.split_once(" {")?;
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return None;
        }
        let number = first_number + at;
        if tail.is_empty() {
            let end = at + 1 + body[at + 1..].iter().position(|line| *line == "  }")?;
            let lines = body[at..=end]
                .iter()
                .map(|line| (*line).to_string())
                .collect();
            fields.push(Raw {
                name: name.to_string(),
                one: None,
                lines,
                number,
                origin: (number..=number + end - at).collect(),
            });
            at = end + 1;
        } else {
            let value = tail.strip_prefix(' ')?.strip_suffix(" }")?;
            fields.push(Raw::one_line(name, value, number));
            at += 1;
        }
    }
    Some(fields)
}

/// The fields after the rules of one statement, or `None` when no rule
/// applies. Each rule that applies adds a note.
fn fix(verb: &str, mut fields: Vec<Raw>, notes: &mut Vec<String>) -> Option<Vec<Raw>> {
    let before = notes.len();
    join_files(&mut fields, notes);
    split_target_where(&mut fields, notes);
    if matches!(verb, "replace" | "delete" | "move" | "sub") {
        imply_line(&mut fields, notes);
    }
    if verb == "insert" {
        drop_target(&mut fields, notes);
    }
    (notes.len() > before).then_some(fields)
}

/// Several `file` fields at the start read as one `file` with all the paths.
fn join_files(fields: &mut Vec<Raw>, notes: &mut Vec<String>) {
    let mut count = 0;
    while count < fields.len() && fields[count].name == "file" && fields[count].one.is_some() {
        count += 1;
    }
    if count < 2 {
        return;
    }
    let number = fields[1].number;
    let mut lines = vec!["  file {".to_string()];
    let mut origin = vec![fields[0].number];
    for field in &fields[..count] {
        lines.push(format!("    {}", field.one.as_deref().unwrap_or_default()));
        origin.push(field.number);
    }
    lines.push("  }".to_string());
    origin.push(fields[count - 1].number);
    let joined = Raw {
        name: "file".to_string(),
        one: None,
        lines,
        number: fields[0].number,
        origin,
    };
    fields.splice(..count, [joined]);
    notes.push(format!(
        "line {number}: tx read the `file` fields as one `file` field with all the paths"
    ));
}

/// `target { where { TEXT } }` reads as `target { line }` and `where { TEXT }`.
fn split_target_where(fields: &mut Vec<Raw>, notes: &mut Vec<String>) {
    let mut at = 0;
    while at < fields.len() {
        let field = &fields[at];
        let text = field
            .one
            .as_deref()
            .and_then(|value| value.strip_prefix("where { ")?.strip_suffix(" }"));
        let (true, Some(text)) = (field.name == "target", text) else {
            at += 1;
            continue;
        };
        // A text that holds the start of another field is not one value.
        if text.trim().is_empty() || holds_field(text) {
            at += 1;
            continue;
        }
        let number = field.number;
        let split = [
            Raw::one_line("target", "line", number),
            Raw::one_line("where", text, number),
        ];
        fields.splice(at..=at, split);
        notes.push(format!(
            "line {number}: the value of `target` held a `where`, so tx read `target {{ line }}` and a `where` below it"
        ));
        at += 2;
    }
}

fn holds_field(text: &str) -> bool {
    for name in TEXT_FIELDS {
        if text.contains(&format!("}} {name} {{")) {
            return true;
        }
    }
    false
}

/// A `where` right after the `file` fields, with no `target`, names a line.
fn imply_line(fields: &mut Vec<Raw>, notes: &mut Vec<String>) {
    let mut at = 0;
    while at < fields.len() && fields[at].name == "file" {
        at += 1;
    }
    let has_target = fields.iter().any(|field| field.name == "target");
    if has_target || at == 0 || at >= fields.len() || fields[at].name != "where" {
        return;
    }
    let number = fields[at].number;
    fields.insert(at, Raw::one_line("target", "line", number));
    notes.push(format!(
        "line {number}: the statement has `where` and no `target`, so tx read `target {{ line }}`"
    ));
}

/// An insert that names a `target` and a `place` for the same position
/// reads as the `place` alone, with the locators below it.
fn drop_target(fields: &mut Vec<Raw>, notes: &mut Vec<String>) {
    let target = fields.iter().position(|field| field.name == "target");
    let place = fields.iter().position(|field| field.name == "place");
    let (Some(target), Some(place)) = (target, place) else {
        return;
    };
    let (Some(wanted), Some(given)) = (&fields[target].one, &fields[place].one) else {
        return;
    };
    let wanted = wanted.to_ascii_lowercase();
    let given = given.to_ascii_lowercase();
    let Some((_, position)) = given.split_once(' ') else {
        return;
    };
    let same = wanted.split_whitespace().eq(position.split_whitespace());
    if !same || !given.starts_with("before ") && !given.starts_with("after ") {
        return;
    }
    let (low, high) = (target.min(place), target.max(place));
    for field in &fields[low + 1..high] {
        if !LOCATORS.contains(&field.name.as_str()) {
            return;
        }
    }
    let number = fields[target].number;
    fields.remove(target);
    let place = fields.remove(place - usize::from(place > target));
    let mut files = 0;
    while files < fields.len() && fields[files].name == "file" {
        files += 1;
    }
    fields.insert(files, place);
    dedupe(fields);
    notes.push(format!(
        "line {number}: an insert has no `target`, and `place` names the same position, so tx dropped it"
    ));
}

/// A field that two lines give in the same words is one field.
fn dedupe(fields: &mut Vec<Raw>) {
    let mut at = 1;
    while at < fields.len() {
        let twice = fields[..at].iter().any(|earlier| earlier.same(&fields[at]));
        if twice && LOCATORS.contains(&fields[at].name.as_str()) {
            fields.remove(at);
        } else {
            at += 1;
        }
    }
}
