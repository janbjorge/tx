//! The one printed form of a program.

use super::ast::{Arg, Lines, Place, Program, Target, Verb};
use super::parse::{QUOTES, SINGLE_QUOTES, has_escaped_quotes, line_end, lost_line};

/// The printed form: one call after another.
pub fn print_calls(program: &Program) -> String {
    let mut out = Vec::new();
    for call in &program.calls {
        print_verb(&mut out, &call.verb);
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// A block argument as the help shows it: the opening line with four spaces,
/// the text lines, and the closing line. It uses `r'''` only when `r"""`
/// reads another text. Text that needs both kinds cannot be written.
pub fn block_lines(name: &str, lines: &[&str]) -> Vec<String> {
    let quote = if block_fits(lines, QUOTES) {
        QUOTES
    } else {
        SINGLE_QUOTES
    };
    let mut out = vec![format!("    {name}=r{quote}")];
    for line in lines {
        out.push((*line).to_string());
    }
    out.push(format!("{quote},"));
    out
}

/// A one-line argument of the pattern form of `replace`, with four spaces.
pub fn line_argument(name: &str, text: &str) -> String {
    let quote = if line_fits(text, QUOTES) {
        QUOTES
    } else {
        SINGLE_QUOTES
    };
    format!("    {name}=r{quote}{text}{quote},")
}

/// True when a block with these quotes reads back as `lines`.
pub(super) fn block_fits(lines: &[&str], quote: &str) -> bool {
    let closing = format!("{quote},");
    let closes = lines.iter().any(|line| line.starts_with(&closing));
    let escaped = quote == QUOTES && lines.iter().any(|line| has_escaped_quotes(line));
    !closes && !escaped && lost_line(lines, quote).is_none()
}

/// True when a one-line string with these quotes reads back as `text`.
pub(super) fn line_fits(text: &str, quote: &str) -> bool {
    line_end(&format!("{text}{quote},"), quote) == Some(text.len())
}

fn print_verb(out: &mut Vec<String>, verb: &Verb) {
    let name = match verb {
        Verb::Replace { .. } | Verb::ReplaceMatches { .. } => "replace",
        Verb::Delete { .. } => "delete",
        Verb::Insert { .. } => "insert",
        Verb::Move { .. } => "move",
        Verb::Create { .. } => "create",
        Verb::DeleteFile { .. } => "delete_file",
        Verb::RenameFile { .. } => "rename_file",
    };
    out.push(format!("{name}("));
    match verb {
        Verb::Replace { file, target, new } => {
            out.push(string("file", file));
            print_target(out, target);
            block(out, "new", new);
        }
        Verb::Delete { file, target } => {
            out.push(string("file", file));
            print_target(out, target);
        }
        Verb::Insert { file, place, new } => {
            out.push(string("file", file));
            print_place(out, place);
            block(out, "new", new);
        }
        Verb::Move {
            file,
            target,
            to,
            place,
        } => {
            out.push(string("file", file));
            print_target(out, target);
            if let Some(to) = to {
                out.push(string("to", to));
            }
            print_place(out, place);
        }
        Verb::ReplaceMatches { files, find, new } => {
            if let [file] = files.as_slice() {
                out.push(string("file", file));
            } else {
                let mut paths = Vec::new();
                for file in files {
                    paths.push(format!("\"{}\"", file.value));
                }
                out.push(format!("    files=[{}],", paths.join(", ")));
            }
            out.push(line_argument("find", &find.value));
            out.push(line_argument("new", &new.value));
        }
        Verb::Create { file, new } => {
            out.push(string("file", file));
            block(out, "new", new);
        }
        Verb::DeleteFile { file } => out.push(string("file", file)),
        Verb::RenameFile { file, to } => {
            out.push(string("file", file));
            out.push(string("to", to));
        }
    }
    out.push(")".to_string());
}

fn string(name: &str, argument: &Arg<String>) -> String {
    format!("    {name}=\"{}\",", argument.value)
}

fn block(out: &mut Vec<String>, name: &str, argument: &Arg<Lines>) {
    let lines: Vec<&str> = argument.value.iter().map(String::as_str).collect();
    out.extend(block_lines(name, &lines));
}

fn print_target(out: &mut Vec<String>, target: &Target) {
    match target {
        Target::Old(old) => block(out, "old", old),
        Target::Span { start, end } => {
            block(out, "start", start);
            block(out, "end", end);
        }
    }
}

fn print_place(out: &mut Vec<String>, place: &Place) {
    match place {
        Place::Before(lines) => block(out, "before", lines),
        Place::After(lines) => block(out, "after", lines),
        Place::Top => out.push("    at=\"top\",".to_string()),
        Place::Bottom => out.push("    at=\"bottom\",".to_string()),
    }
}
