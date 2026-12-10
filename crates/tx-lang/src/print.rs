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

fn statement_lines(statement: &Statement) -> Vec<String> {
    let (name, body) = match &statement.verb {
        Verb::Replace { file, target, with } => {
            let mut body = file_lines(std::slice::from_ref(file));
            body.extend(target_lines(target, ""));
            push_with(&mut body, with);
            ("replace", body)
        }
        Verb::Delete { file, target } => {
            let mut body = file_lines(std::slice::from_ref(file));
            body.extend(target_lines(target, ""));
            ("delete", body)
        }
        Verb::Insert { file, place, with } => {
            let mut body = file_lines(std::slice::from_ref(file));
            body.extend(place_lines(place, ""));
            push_with(&mut body, with);
            ("insert", body)
        }
        Verb::Move {
            file,
            target,
            to_file,
            to_place,
        } => {
            let mut body = file_lines(std::slice::from_ref(file));
            body.extend(target_lines(target, ""));
            body.push(format!("to file {}", file_text(to_file)));
            body.extend(place_lines(to_place, "to "));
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
                Scope::AllLines => body.push("all lines".to_string()),
                Scope::Target(target) => body.extend(target_lines(target, "")),
            }
            body.push(format!("find|{find}"));
            body.push(format!("with|{with}"));
            body.push(format!("expect {expect}"));
            ("sub", body)
        }
    };
    let mut lines = vec![format!("{name} {{")];
    for line in body {
        lines.push(format!("  {line}"));
    }
    lines.push("}".to_string());
    lines
}

fn push_with(body: &mut Vec<String>, with: &[String]) {
    for text in with {
        body.push(format!("with|{text}"));
    }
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
    vec![format!("file {}", texts.join(" "))]
}

fn target_head(target: &Target) -> String {
    match target {
        Target::Lines { start, end, .. } => format!("lines {start}..{end}"),
        Target::Line { .. } => "line".to_string(),
        Target::Block { kind, .. } => format!("block {}", kind.keyword()),
        Target::Region { .. } => "region".to_string(),
    }
}

/// `prefix` is `to ` for the destination of a `move`.
fn locator_lines(target: &Target, prefix: &str) -> Vec<String> {
    match target {
        Target::Lines { first, last, .. } => {
            vec![
                format!("{prefix}first|{first}"),
                format!("{prefix}last|{last}"),
            ]
        }
        Target::Line { where_text } | Target::Block { where_text, .. } => {
            vec![format!("{prefix}where|{where_text}")]
        }
        Target::Region { from, until } => {
            vec![
                format!("{prefix}from|{from}"),
                format!("{prefix}until|{until}"),
            ]
        }
    }
}

fn target_lines(target: &Target, prefix: &str) -> Vec<String> {
    let mut lines = vec![format!("{prefix}{}", target_head(target))];
    lines.extend(locator_lines(target, prefix));
    lines
}

fn place_lines(place: &Place, prefix: &str) -> Vec<String> {
    match place {
        Place::BeforeFirstLine => vec![format!("{prefix}before first line")],
        Place::AfterLastLine => vec![format!("{prefix}after last line")],
        Place::Before(target) => {
            let mut lines = vec![format!("{prefix}before {}", target_head(target))];
            lines.extend(locator_lines(target, prefix));
            lines
        }
        Place::After(target) => {
            let mut lines = vec![format!("{prefix}after {}", target_head(target))];
            lines.extend(locator_lines(target, prefix));
            lines
        }
    }
}
