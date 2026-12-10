use std::fmt;

use crate::ast::{FileRef, Place, Program, Scope, Statement, Target, Verb};

impl fmt::Display for Program {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, statement) in self.statements.iter().enumerate() {
            if index > 0 {
                formatter.write_str("\n")?;
            }
            for line in statement_lines(statement) {
                writeln!(formatter, "{line}")?;
            }
        }
        Ok(())
    }
}

/// True when a value of one line has the one-line form: it is not empty
/// and holds no brace. Every other value has the block form.
pub(crate) fn is_inline(value: &str) -> bool {
    !value.is_empty() && !has_brace(value)
}

pub(crate) fn has_brace(value: &str) -> bool {
    value.contains(['{', '}'])
}

/// The lines of a field, not indented. An empty value line stays empty.
pub(crate) fn field_lines<T: AsRef<str>>(name: &str, values: &[T]) -> Vec<String> {
    if let [only] = values
        && is_inline(only.as_ref())
    {
        return vec![format!("{name} {{ {} }}", only.as_ref())];
    }
    let mut lines = vec![format!("{name} {{")];
    for value in values {
        lines.push(value.as_ref().to_string());
    }
    lines.push("}".to_string());
    for line in &mut lines[1..=values.len()] {
        if !line.is_empty() {
            line.insert_str(0, "  ");
        }
    }
    lines
}

/// Indent lines by two spaces. An empty line stays empty.
pub(crate) fn pad_lines(lines: Vec<String>) -> Vec<String> {
    let mut padded = Vec::new();
    for line in lines {
        if line.is_empty() {
            padded.push(line);
        } else {
            padded.push(format!("  {line}"));
        }
    }
    padded
}

fn statement_lines(statement: &Statement) -> Vec<String> {
    let (name, body) = match &statement.verb {
        Verb::Replace {
            files,
            target,
            with,
        } => {
            let mut body = file_lines(files);
            body.extend(target_lines(target));
            body.extend(field_lines("with", with));
            ("replace", body)
        }
        Verb::Delete { files, target } => {
            let mut body = file_lines(files);
            body.extend(target_lines(target));
            ("delete", body)
        }
        Verb::Insert { files, place, with } => {
            let mut body = file_lines(files);
            body.extend(place_lines(place));
            body.extend(field_lines("with", with));
            ("insert", body)
        }
        Verb::Move {
            files,
            target,
            to_file,
            to_place,
        } => {
            let mut body = file_lines(files);
            body.extend(target_lines(target));
            let mut inner = file_lines(std::slice::from_ref(to_file));
            inner.extend(place_lines(to_place));
            body.push("to {".to_string());
            body.extend(pad_lines(inner));
            body.push("}".to_string());
            ("move", body)
        }
        Verb::Sub {
            files,
            scope,
            find,
            with,
            expect,
        } => {
            let mut body = file_lines(files);
            match scope {
                Scope::AllLines => body.extend(field_lines("target", &["all lines"])),
                Scope::Target(target) => body.extend(target_lines(target)),
            }
            body.extend(field_lines("find", &[find]));
            body.extend(field_lines("with", &[with]));
            body.extend(field_lines("expect", &[expect.to_string()]));
            ("sub", body)
        }
    };
    let mut lines = vec![format!("{name} {{")];
    lines.extend(pad_lines(body));
    lines.push("}".to_string());
    lines
}

fn file_text(file: &FileRef) -> String {
    match file.version {
        Some(version) => format!("{}@v{version}", file.path),
        None => file.path.clone(),
    }
}

fn file_lines(files: &[FileRef]) -> Vec<String> {
    let mut texts = Vec::new();
    for file in files {
        texts.push(file_text(file));
    }
    field_lines("file", &texts)
}

fn target_head(target: &Target) -> String {
    match target {
        Target::Lines { start, end, .. } => format!("lines {start}..{end}"),
        Target::Line { .. } => "line".to_string(),
        Target::Block { kind, .. } => format!("block {}", kind.keyword()),
        Target::Region { .. } => "region".to_string(),
    }
}

fn locator_lines(target: &Target) -> Vec<String> {
    let mut lines = Vec::new();
    match target {
        Target::Lines { first, last, .. } => {
            lines.extend(field_lines("first", &[first]));
            lines.extend(field_lines("last", &[last]));
        }
        Target::Line { where_text } | Target::Block { where_text, .. } => {
            lines.extend(field_lines("where", &[where_text]));
        }
        Target::Region { from, until } => {
            lines.extend(field_lines("from", &[from]));
            lines.extend(field_lines("until", &[until]));
        }
    }
    lines
}

fn target_lines(target: &Target) -> Vec<String> {
    let mut lines = field_lines("target", &[target_head(target)]);
    lines.extend(locator_lines(target));
    lines
}

fn place_lines(place: &Place) -> Vec<String> {
    match place {
        Place::BeforeFirstLine => field_lines("place", &["before first line"]),
        Place::AfterLastLine => field_lines("place", &["after last line"]),
        Place::Before(target) | Place::After(target) => {
            let word = if matches!(place, Place::Before(_)) {
                "before"
            } else {
                "after"
            };
            let mut lines = field_lines("place", &[format!("{word} {}", target_head(target))]);
            lines.extend(locator_lines(target));
            lines
        }
    }
}
