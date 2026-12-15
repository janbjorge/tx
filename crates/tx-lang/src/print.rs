use std::fmt;

use crate::ast::{FileRef, Place, Program, Scope, Target, Verb};

impl fmt::Display for Program {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&print_pipe(self))
    }
}

/// The lines of a field in the pipe notation, not indented: the name, then
/// each value line after `| ` with two spaces before it. An empty value
/// line is `|`.
pub(crate) fn field_lines<T: AsRef<str>>(name: &str, values: &[T]) -> Vec<String> {
    let mut lines = vec![name.to_string()];
    for value in values {
        let text = value.as_ref();
        if text.is_empty() {
            lines.push("  |".to_string());
        } else {
            lines.push(format!("  | {text}"));
        }
    }
    lines
}

/// Indent lines by two spaces.
pub(crate) fn pad_lines(lines: Vec<String>) -> Vec<String> {
    let mut padded = Vec::new();
    for line in lines {
        padded.push(format!("  {line}"));
    }
    padded
}

fn file_text(file: &FileRef) -> String {
    match file.version {
        Some(version) => format!("{}@v{version}", file.path),
        None => file.path.clone(),
    }
}

fn target_head(target: &Target) -> String {
    match target {
        Target::Lines { start, end, .. } => format!("lines {start}..{end}"),
        Target::Line { .. } => "line".to_string(),
        Target::Block { kind, .. } => format!("block {}", kind.keyword()),
        Target::Region { .. } => "region".to_string(),
    }
}

/// The pipe notation of a program, in the one canonical layout: verb at
/// column 0, field names at column 2, text lines at column 4 as "| TEXT"
/// ("|" for an empty line), a blank line between statements, then "end".
#[must_use]
pub fn print_pipe(program: &Program) -> String {
    let mut out = String::new();
    for (index, statement) in program.statements.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let (verb, fields) = pipe_fields(&statement.verb);
        out.push_str(verb);
        out.push('\n');
        for (name, values) in fields {
            out.push_str("  ");
            out.push_str(name);
            out.push('\n');
            for value in values {
                if value.is_empty() {
                    out.push_str("    |\n");
                } else {
                    out.push_str("    | ");
                    out.push_str(&value);
                    out.push('\n');
                }
            }
        }
    }
    out.push_str("end\n");
    out
}

type PipeFields = Vec<(&'static str, Vec<String>)>;

fn pipe_files(files: &[FileRef]) -> PipeFields {
    vec![("file", files.iter().map(file_text).collect())]
}

fn pipe_text(name: &'static str, text: &str) -> PipeFields {
    vec![(name, vec![text.to_string()])]
}

fn pipe_target(target: &Target) -> PipeFields {
    let mut fields = pipe_text("target", &target_head(target));
    fields.extend(pipe_locator(target));
    fields
}

fn pipe_locator(target: &Target) -> PipeFields {
    match target {
        Target::Lines { first, last, .. } => {
            let mut fields = PipeFields::new();
            for (name, text) in [("first", first), ("last", last)] {
                if let Some(text) = text {
                    fields.extend(pipe_text(name, text));
                }
            }
            fields
        }
        Target::Line { where_text } | Target::Block { where_text, .. } => {
            pipe_text("where", where_text)
        }
        Target::Region { from, until } => {
            let mut fields = pipe_text("from", from);
            fields.extend(pipe_text("until", until));
            fields
        }
    }
}

fn pipe_place(place: &Place) -> PipeFields {
    match place {
        Place::BeforeFirstLine => pipe_text("place", "before first line"),
        Place::AfterLastLine => pipe_text("place", "after last line"),
        Place::Before(target) | Place::After(target) => {
            let word = if matches!(place, Place::Before(_)) {
                "before"
            } else {
                "after"
            };
            let mut fields = pipe_text("place", &format!("{word} {}", target_head(target)));
            fields.extend(pipe_locator(target));
            fields
        }
    }
}

fn pipe_fields(verb: &Verb) -> (&'static str, PipeFields) {
    let with = |lines: &[String]| vec![("with", lines.to_vec())];
    match verb {
        Verb::Replace {
            files,
            target,
            with: lines,
        } => {
            let mut fields = pipe_files(files);
            fields.extend(pipe_target(target));
            fields.extend(with(lines));
            ("replace", fields)
        }
        Verb::Delete { files, target } => {
            let mut fields = pipe_files(files);
            fields.extend(pipe_target(target));
            ("delete", fields)
        }
        Verb::Insert {
            files,
            place,
            with: lines,
            ..
        } => {
            let mut fields = pipe_files(files);
            fields.extend(pipe_place(place));
            fields.extend(with(lines));
            ("insert", fields)
        }
        Verb::Move {
            files,
            target,
            to_file,
            to_place,
        } => {
            let mut fields = pipe_files(files);
            fields.extend(pipe_target(target));
            fields.extend([("to", vec![file_text(to_file)])]);
            fields.extend(pipe_place(to_place));
            ("move", fields)
        }
        Verb::Sub {
            files,
            scope,
            find,
            with: replacement,
            expect,
        } => {
            let mut fields = pipe_files(files);
            match scope {
                Scope::AllLines => fields.extend(pipe_text("target", "all lines")),
                Scope::MatchingLine => fields.extend(pipe_text("target", "line")),
                Scope::Target(target) => fields.extend(pipe_target(target)),
            }
            fields.extend(pipe_text("find", find));
            fields.extend(pipe_text("with", replacement));
            fields.extend(pipe_text("expect", &expect.to_string()));
            ("sub", fields)
        }
        Verb::Create { files, with: lines } => {
            let mut fields = pipe_files(files);
            fields.extend(with(lines));
            ("create", fields)
        }
    }
}
