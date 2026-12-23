//! The reader of a program. It stops at the first syntax error.

use std::cell::Cell;
use std::collections::HashSet;

use super::ast::{Arg, Call, Lines, Place, Program, Target, Verb};
use super::print::block_lines;
use crate::diagnostic::Diagnostic;

pub(super) const QUOTES: &str = "\"\"\"";
pub(super) const SINGLE_QUOTES: &str = "'''";

const VERBS: [&str; 7] = [
    "replace",
    "delete",
    "insert",
    "move",
    "create",
    "delete_file",
    "rename_file",
];
/// The help for a `replace` that does not fit one of its two forms.
const REPLACE_FORMS: &str =
    "write replace(file, old, new) for whole lines, or replace(file, find, new) for a pattern";
/// The arguments that open a block, or a one-line raw string.
const RAW_NAMES: [&str; 7] = ["old", "start", "end", "after", "before", "new", "find"];

/// Read a program in the call notation. The input is not repaired: a
/// program in a wrong form is an error. One leading byte order mark is
/// dropped, because editors add it.
pub fn parse(source: &str) -> Result<Program, Diagnostic> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut reader = Reader {
        text: source,
        at: 0,
        counted: Cell::new((0, 1)),
    };
    let result = match source.find('\r') {
        Some(at) => Err(Diagnostic::new(reader.line_of(at), "carriage return found")
            .help("end each line with LF, not CRLF")),
        None => reader.program(),
    };
    // An error at the end of the program names the last line.
    let last = source
        .strip_suffix('\n')
        .unwrap_or(source)
        .split('\n')
        .count();
    result.map_err(|mut error| {
        error.line = error.line.min(last);
        error.with_source(source)
    })
}

/// The index of the first line of a block that reads as the start of
/// another block. It shows that the closing line of this block is lost.
/// Without this check a `create` can take in the next call as file text.
pub(super) fn lost_line(lines: &[&str], quote: &str) -> Option<usize> {
    let mut in_call = false;
    for (index, line) in lines.iter().enumerate() {
        let text = line.trim_start();
        for verb in VERBS {
            let rest = text.strip_prefix(verb);
            in_call |= rest.is_some_and(|rest| rest.trim_start().starts_with('('));
        }
        if opens_alone(text.trim_end(), quote) || in_call && opens_inside(text, quote) {
            return Some(index);
        }
    }
    None
}

/// The line is `name=r"""` and nothing else.
fn opens_alone(text: &str, quote: &str) -> bool {
    for name in RAW_NAMES {
        let rest = text
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix("=r"));
        if rest == Some(quote) {
            return true;
        }
    }
    false
}

/// The line opens a raw string of an argument and does not close it. Only
/// a line below a call name counts, because source code holds such lines.
fn opens_inside(text: &str, quote: &str) -> bool {
    let Some((head, tail)) = text.split_once(&format!("r{quote}")) else {
        return false;
    };
    let Some(head) = head.trim_end().strip_suffix('=') else {
        return false;
    };
    let head = head.trim_end();
    let word = head.rsplit(|ch: char| !is_word(ch)).next().unwrap_or(head);
    RAW_NAMES.contains(&word) && !tail.contains(quote)
}

/// The length of the text of a one-line raw string. `rest` starts after the
/// opening quotes. The string ends at the first quotes with `,`, `)` or the
/// line end after them, so the text can end in a quote.
pub(super) fn line_end(rest: &str, quote: &str) -> Option<usize> {
    // No split at the line end first: that reads a long line once for each call.
    for (at, ch) in rest.char_indices() {
        if ch == '\n' {
            break;
        }
        let Some(after) = rest[at..].strip_prefix(quote) else {
            continue;
        };
        let after = after.trim_start_matches([' ', '\t']);
        if after.is_empty() || after.starts_with(['\n', ',', ')']) {
            return Some(at);
        }
    }
    None
}

/// `\"""` or `\"\"\"`: an escape that a raw block keeps as text.
pub(super) fn has_escaped_quotes(line: &str) -> bool {
    for (at, _) in line.match_indices("\\\"") {
        let mut rest = &line[at + 2..];
        let mut quotes = 1;
        while quotes < 3 {
            let next = rest.strip_prefix('\\').unwrap_or(rest);
            let Some(next) = next.strip_prefix('"') else {
                break;
            };
            rest = next;
            quotes += 1;
        }
        if quotes == 3 {
            return true;
        }
    }
    false
}

/// The first `\1` or `\g<name>` of a replacement, and the text to write.
pub(super) fn backslash_group(text: &str) -> Option<(String, String)> {
    for (at, _) in text.match_indices('\\') {
        let rest = &text[at + 1..];
        if let Some(digit) = rest.chars().next().filter(char::is_ascii_digit) {
            return Some((format!("\\{digit}"), format!("${digit}")));
        }
        let named = rest
            .strip_prefix("g<")
            .and_then(|rest| rest.split_once('>'));
        if let Some((name, _)) = named
            && !name.is_empty()
            && name.chars().all(is_word)
        {
            return Some((format!("\\g<{name}>"), format!("${{{name}}}")));
        }
    }
    None
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// The arguments of one call, as far as they are read.
#[derive(Default)]
struct Args {
    file: Option<Arg<String>>,
    to: Option<Arg<String>>,
    files: Option<Vec<Arg<String>>>,
    old: Option<Arg<Lines>>,
    start: Option<Arg<Lines>>,
    end: Option<Arg<Lines>>,
    place: Option<Place>,
    new: Option<Arg<Lines>>,
    find: Option<Arg<String>>,
    replacement: Option<Arg<String>>,
}

/// The arguments of a verb in their one order. `|` separates the choices.
fn order(verb: &str) -> (&'static [&'static str], &'static str) {
    match verb {
        "replace" => (&["file", "old|start", "new"], "file, old, new"),
        "delete" => (&["file", "old|start"], "file, old"),
        "insert" => (
            &["file", "after|before|at", "new"],
            "file, after or before or at, new",
        ),
        "move" => (
            &["file", "old|start", "to", "after|before|at"],
            "file, old, to, after or before or at",
        ),
        "delete_file" => (&["file"], "file"),
        "rename_file" => (&["file", "to"], "file, to"),
        _ => (&["file", "new"], "file, new"),
    }
}

/// The help for wrong arguments. `pattern` is true when the call names
/// `files` or `find`, so that `old` has no place in it.
fn form(verb: &str, pattern: bool) -> String {
    if verb == "replace" && pattern {
        return REPLACE_FORMS.to_string();
    }
    if verb == "replace" {
        return format!("{REPLACE_FORMS}; write old, or start and end");
    }
    let span = if order(verb).0.contains(&"old|start") {
        "; write old, or start and end"
    } else {
        ""
    };
    let only = if verb == "move" {
        ", with to only for another file"
    } else {
        ""
    };
    let whole = if verb == "delete" {
        "; to delete the whole file, write delete_file(file)"
    } else {
        ""
    };
    format!(
        "the arguments are {verb}({}), named and in this order{only}{span}{whole}",
        order(verb).1
    )
}

/// A span with a `start` and no `end`.
fn no_end(verb: &str, line: usize) -> Diagnostic {
    Diagnostic::new(line, format!("{verb} has no argument end"))
        .note(form(verb, false))
        .help("write end after start")
        .help_lines(block_lines("end", &["CODE"]))
}

struct Reader<'text> {
    text: &'text str,
    at: usize,
    /// The last offset whose line is known, and that line. Counting each
    /// line from the start takes quadratic time on a long program.
    counted: Cell<(usize, usize)>,
}

impl<'text> Reader<'text> {
    fn rest(&self) -> &'text str {
        &self.text[self.at..]
    }

    fn line_of(&self, at: usize) -> usize {
        let (known, mut line) = self.counted.get();
        let between = &self.text[known.min(at)..known.max(at)];
        let ends = between.matches('\n').count();
        if at < known {
            line -= ends;
        } else {
            line += ends;
        }
        self.counted.set((at, line));
        line
    }

    fn line(&self) -> usize {
        self.line_of(self.at)
    }

    fn space(&mut self) -> Result<(), Diagnostic> {
        self.at = self.text.len() - self.rest().trim_start_matches([' ', '\t', '\n']).len();
        if self.rest().starts_with('#') {
            return Err(Diagnostic::new(self.line(), "a program has no comments")
                .help("remove the text from # to the end of the line"));
        }
        Ok(())
    }

    /// The text of the current line from here, for an error.
    fn near(&self) -> String {
        let line = self.rest().split('\n').next().unwrap_or_default();
        let shown: String = line.trim().chars().take(50).collect();
        if shown.is_empty() {
            "the end of the program".to_string()
        } else {
            format!("`{shown}`")
        }
    }

    /// An error with carets from here to the end of the line.
    fn here(&self, headline: String) -> Diagnostic {
        let start = self.text[..self.at].rfind('\n').map_or(0, |end| end + 1);
        let column = self.text[start..self.at].chars().count();
        let line = self.rest().split('\n').next().unwrap_or_default();
        let error = Diagnostic::new(self.line(), headline);
        error.span(column, line.trim_end().chars().count())
    }

    fn peek(&mut self, mark: char) -> Result<bool, Diagnostic> {
        self.space()?;
        Ok(self.rest().starts_with(mark))
    }

    fn eat(&mut self, mark: char) -> Result<bool, Diagnostic> {
        let found = self.peek(mark)?;
        if found {
            self.at += mark.len_utf8();
        }
        Ok(found)
    }

    fn take(&mut self, mark: char, what: &str) -> Result<(), Diagnostic> {
        if self.eat(mark)? {
            return Ok(());
        }
        Err(self.here(format!("expected {what}, found {}", self.near())))
    }

    fn word(&mut self) -> Result<Option<&'text str>, Diagnostic> {
        self.space()?;
        let rest = self.rest();
        if !rest.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_') {
            return Ok(None);
        }
        let end = rest.find(|ch: char| !is_word(ch)).unwrap_or(rest.len());
        self.at += end;
        Ok(Some(&rest[..end]))
    }

    fn program(&mut self) -> Result<Program, Diagnostic> {
        let mut calls = Vec::new();
        loop {
            self.space()?;
            let line = self.line();
            let Some(name) = self.word()? else {
                if !self.rest().is_empty() {
                    return Err(self.here(format!("expected a call, found {}", self.near())));
                }
                if calls.is_empty() {
                    return Err(Diagnostic::new(line, "the program has no edit"));
                }
                return Ok(Program { calls });
            };
            // Older programs end in this line, so its help says what to do.
            if name == "stage" {
                return Err(
                    not_a_call(line, name).help("remove the line; tx exec stages the program")
                );
            }
            if !VERBS.contains(&name) {
                let (last, first) = VERBS.split_last().expect("VERBS is not empty");
                let help = format!("the calls are {} and {last}", first.join(", "));
                return Err(not_a_call(line, name).help(help));
            }
            let verb = self.call(name)?;
            calls.push(Call { line, verb });
        }
    }

    fn call(&mut self, verb: &str) -> Result<Verb, Diagnostic> {
        self.take('(', "`(`")?;
        let mut args = Args::default();
        let mut want = order(verb).0.to_vec();
        while !self.peek(')')? {
            self.argument(verb, &mut want, &mut args)?;
            if !self.eat(',')? {
                break;
            }
        }
        self.take(')', "`,` or `)`")?;
        build(verb, args, self.line())
    }

    /// Read `name=value`. `want` holds the arguments that can still follow.
    fn argument(
        &mut self,
        verb: &str,
        want: &mut Vec<&'static str>,
        args: &mut Args,
    ) -> Result<(), Diagnostic> {
        let line = self.line();
        let key = self.word()?;
        let named = args.files.is_some() || args.find.is_some();
        let (Some(key), true) = (key, self.peek('=')?) else {
            let headline = format!("every argument of {verb} has a name");
            return Err(Diagnostic::new(line, headline).help(form(verb, named)));
        };
        let pattern = named || key == "files" || key == "find";
        // The first argument of a `replace` picks its form.
        if verb == "replace" && pattern && want.first() == Some(&"file") {
            *want = vec!["files", "find", "new"];
        }
        // `file` names the one file of a pattern call, as in every other call.
        if verb == "replace" && key == "find" && want.first() == Some(&"old|start") {
            *want = vec!["find", "new"];
            args.files = args.file.take().map(|file| vec![file]);
        }
        // With no `to`, the lines stay in the same file.
        if want.first() == Some(&"to") && key != "to" {
            want.remove(0);
        }
        if want.first() == Some(&"end") && key != "end" {
            return Err(no_end(verb, line));
        }
        if !want
            .first()
            .is_some_and(|names| names.split('|').any(|name| name == key))
        {
            let headline = format!("{verb} has no argument {key} here");
            return Err(Diagnostic::new(line, headline).help(form(verb, pattern)));
        }
        want.remove(0);
        if key == "start" {
            want.insert(0, "end");
        }
        self.take('=', "`=`")?;
        self.value(key, line, args)
    }

    fn value(&mut self, key: &str, line: usize, args: &mut Args) -> Result<(), Diagnostic> {
        match key {
            "file" => {
                let value = self.path(key, "write file=\"...\"")?;
                args.file = Some(Arg { line, value });
            }
            "to" => {
                let value = self.path(key, "write to=\"...\"")?;
                args.to = Some(Arg { line, value });
            }
            "files" => args.files = Some(self.paths(line)?),
            "at" => args.place = Some(self.edge(line)?),
            "find" => {
                let value = self.one_line(key)?;
                args.find = Some(Arg { line, value });
            }
            "new" if args.files.is_some() => {
                args.replacement = Some(Arg {
                    line,
                    value: self.one_line(key)?,
                });
            }
            _ => {
                let block = Arg {
                    line,
                    value: self.block(key)?,
                };
                match key {
                    "old" => args.old = Some(block),
                    "start" => args.start = Some(block),
                    "end" => args.end = Some(block),
                    "after" => args.place = Some(Place::After(block)),
                    "before" => args.place = Some(Place::Before(block)),
                    _ => args.new = Some(block),
                }
            }
        }
        Ok(())
    }

    fn string(&mut self, name: &str, help: &str) -> Result<String, Diagnostic> {
        self.space()?;
        if let Some(body) = self.rest().strip_prefix('"')
            && let Some(end) = body.find(['"', '\\', '\n'])
            && body[end..].starts_with('"')
            && !body[end + 1..].starts_with('"')
        {
            if end == 0 {
                return Err(self.here(format!("{name} is empty")).help(help));
            }
            self.at += end + 2;
            return Ok(body[..end].to_string());
        }
        let headline = format!("{name} takes a plain string, found {}", self.near());
        Err(self.here(headline).help(help))
    }

    /// A path of the workspace, which is a string with no version.
    fn path(&mut self, name: &str, help: &str) -> Result<String, Diagnostic> {
        let line = self.line();
        let path = self.string(name, help)?;
        if let Some((plain, version)) = path.rsplit_once("@v")
            && !version.is_empty()
            && version.chars().all(|ch| ch.is_ascii_digit())
        {
            let headline = format!("{name} is a plain path, with no version");
            return Err(Diagnostic::new(line, headline).help(format!("write \"{plain}\"")));
        }
        Ok(path)
    }

    fn paths(&mut self, line: usize) -> Result<Vec<Arg<String>>, Diagnostic> {
        let help = "write files=[\"PATH\"]";
        if !self.peek('[')? {
            let headline = format!("files takes a list, found {}", self.near());
            return Err(self.here(headline).help(help));
        }
        self.at += 1;
        let mut paths: Vec<Arg<String>> = Vec::new();
        let mut seen = HashSet::new();
        while !self.peek(']')? {
            let line = self.line();
            let value = self.path("each path in files", help)?;
            if !seen.insert(value.clone()) {
                let headline = format!("files names {value} twice");
                return Err(Diagnostic::new(line, headline).help("write each path once"));
            }
            paths.push(Arg { line, value });
            if !self.eat(',')? {
                break;
            }
        }
        self.take(']', "`]`").map_err(|error| error.help(help))?;
        if paths.is_empty() {
            return Err(Diagnostic::new(line, "files has no path").help(help));
        }
        Ok(paths)
    }

    fn edge(&mut self, line: usize) -> Result<Place, Diagnostic> {
        let value = self.string("at", "write at=\"top\" or at=\"bottom\"")?;
        match value.as_str() {
            "top" => Ok(Place::Top),
            "bottom" => Ok(Place::Bottom),
            other => {
                let meant = if ["start", "begin", "beginning", "first"].contains(&other) {
                    "top"
                } else {
                    "bottom"
                };
                Err(Diagnostic::new(line, "at is \"top\" or \"bottom\"")
                    .help(format!("write at=\"{meant}\"")))
            }
        }
    }

    /// The opening `r` and quotes, if they are here.
    fn quote(&self) -> Option<&'static str> {
        let rest = self.rest().strip_prefix('r')?;
        [QUOTES, SINGLE_QUOTES]
            .into_iter()
            .find(|quote| rest.starts_with(quote))
    }

    /// `find`, and the `new` that goes with it: one line, with its quotes on
    /// that line.
    fn one_line(&mut self, name: &str) -> Result<String, Diagnostic> {
        self.space()?;
        let line = self.line();
        let help = format!("write {name}=r{QUOTES}TEXT{QUOTES}, on one line");
        let Some(quote) = self.quote() else {
            let headline = format!("{name} takes a raw block, found {}", self.near());
            return Err(self.here(headline).help(help));
        };
        let body = &self.rest()[1 + quote.len()..];
        let end = line_end(body, quote).filter(|&end| end > 0 || name != "find");
        let Some(end) = end else {
            let what = if name == "new" {
                "with find, new"
            } else {
                name
            };
            let headline = format!("{what} is one line, with its quotes on that line");
            return Err(Diagnostic::new(line, headline).help(help));
        };
        let text = &body[..end];
        if name == "new"
            && let Some((found, write)) = backslash_group(text)
        {
            let headline = format!("new holds {found}, and tx writes a group with a dollar");
            return Err(Diagnostic::new(line, headline)
                .help(format!("write {write} in the place of {found}"))
                .help_lines([
                    "help: to write a real backslash into a file, use replace".to_string()
                ]));
        }
        self.at += 1 + 2 * quote.len() + end;
        Ok(text.to_string())
    }

    /// A block ends at the first line that starts with its quotes and a
    /// comma. All other quotes are code.
    fn block(&mut self, name: &str) -> Result<Lines, Diagnostic> {
        self.space()?;
        let line = self.line();
        let Some(quote) = self.quote() else {
            let headline = format!("{name} takes a raw block, found {}", self.near());
            return Err(block_form(self.here(headline), name));
        };
        let after = self.rest()[1 + quote.len()..].trim_start_matches([' ', '\t']);
        let Some(after) = after.strip_prefix('\n') else {
            let headline = format!(
                "the quotes of {name} stand on their own lines, with the code between them"
            );
            return Err(block_form(Diagnostic::new(line, headline), name));
        };
        let start = self.text.len() - after.len();
        let closing = format!("{quote},");
        let mut body: Vec<&str> = Vec::new();
        let mut end = None;
        let mut offset = start;
        for text in after.split('\n') {
            if text.starts_with(&closing) {
                end = Some(offset);
                break;
            }
            body.push(text);
            offset += text.len() + 1;
        }
        let lost = lost_line(&body, quote);
        if lost.is_some() || end.is_none() {
            let opens = lost.map(|index| self.line_of(start) + index);
            body.truncate(lost.unwrap_or(body.len()));
            return Err(unclosed(name, line, quote, &body, opens));
        }
        check_body(name, line, quote, &body)?;
        // The comma of the closing line stays: it ends the argument.
        self.at = end.unwrap_or(offset) + quote.len();
        Ok(body.into_iter().map(str::to_string).collect())
    }
}

fn not_a_call(line: usize, name: &str) -> Diagnostic {
    Diagnostic::new(line, format!("`{name}` is not a call of tx"))
}

/// Add the help that shows a block of `name`.
fn block_form(error: Diagnostic, name: &str) -> Diagnostic {
    error.help("write").help_lines(block_lines(name, &["CODE"]))
}

/// A block with no closing line. `part` is its text up to the line that
/// `opens` the next block.
fn unclosed(
    name: &str,
    line: usize,
    quote: &str,
    part: &[&str],
    opens: Option<usize>,
) -> Diagnostic {
    let mut indented = false;
    let mut no_comma = false;
    for text in part {
        let tail = text.trim();
        indented |=
            text.starts_with([' ', '\t']) && tail.strip_suffix(',').unwrap_or(tail) == quote;
        let end = text.strip_prefix(quote).map(str::trim_start);
        no_comma |= end.is_some_and(|end| end.is_empty() || end == ")");
    }
    let mut error = Diagnostic::new(line, format!("the block of {name} has no closing line"));
    if let Some(opens) = opens {
        error = error.note(format!("line {opens} opens the next block"));
    }
    // Quotes in the code can be a docstring, so these are only hints.
    let mut lines = vec![format!("{quote},")];
    if indented {
        lines.push(format!(
            "help: if an indented line is meant to close the block, the closing quotes start at column 1: {quote},"
        ));
    }
    if no_comma {
        lines.push(format!(
            "help: if the line {quote} is meant to close the block, write a comma after the closing quotes: {quote},"
        ));
    }
    if let Some(opens) = opens {
        let other = if quote == QUOTES {
            SINGLE_QUOTES
        } else {
            QUOTES
        };
        lines.push(format!(
            "help: if line {opens} is code, write r{other} and {other}, around the block"
        ));
    }
    error
        .help("add this line at column 1, after the last line of code")
        .help_lines(lines)
}

fn check_body(name: &str, line: usize, quote: &str, body: &[&str]) -> Result<(), Diagnostic> {
    if body.is_empty() {
        if name == "new" {
            let mut lines = vec!["help: to write one empty line, write".to_string()];
            lines.extend(block_lines(name, &[""]));
            return Err(Diagnostic::new(line, "new is empty")
                .help("to remove lines, use delete(file, old)")
                .help_lines(lines));
        }
        return Err(block_form(
            Diagnostic::new(line, format!("{name} is empty")),
            name,
        ));
    }
    if quote == QUOTES && body.iter().any(|text| has_escaped_quotes(text)) {
        let headline =
            format!("{name} holds an escaped {QUOTES}, and a raw block keeps the backslash");
        return Err(Diagnostic::new(line, headline)
            .help(format!("write {QUOTES} in the code with no backslash"))
            .help_lines([format!(
                "help: if the backslash is code, write r{SINGLE_QUOTES} and {SINGLE_QUOTES}, around it"
            )]));
    }
    if name == "end" && body.iter().all(|text| text.trim().is_empty()) {
        let headline = "end holds only blank lines, and the first blank line below start is seldom the one you mean";
        return Err(Diagnostic::new(line, headline)
            .help("write the last line of code, then the blank lines"));
    }
    Ok(())
}

/// The verb from its arguments. A missing one is an error at `line`.
fn build(verb: &str, args: Args, line: usize) -> Result<Verb, Diagnostic> {
    let pattern = args.files.is_some() || args.find.is_some();
    let missing = |name: &str| {
        Diagnostic::new(line, format!("{verb} has no argument {name}")).help(form(verb, pattern))
    };
    if verb == "replace" && pattern {
        return Ok(Verb::ReplaceMatches {
            files: args.files.ok_or_else(|| missing("files"))?,
            find: args.find.ok_or_else(|| missing("find"))?,
            new: args.replacement.ok_or_else(|| missing("new"))?,
        });
    }
    let file = args.file.ok_or_else(|| missing("file"))?;
    if verb == "delete_file" {
        return Ok(Verb::DeleteFile { file });
    }
    if verb == "rename_file" {
        let to = args.to.ok_or_else(|| missing("to"))?;
        return Ok(Verb::RenameFile { file, to });
    }
    if verb == "create" {
        let new = args.new.ok_or_else(|| missing("new"))?;
        return Ok(Verb::Create { file, new });
    }
    if verb == "insert" {
        let place = args.place.ok_or_else(|| missing("after"))?;
        let new = args.new.ok_or_else(|| missing("new"))?;
        return Ok(Verb::Insert { file, place, new });
    }
    let target = match (args.old, args.start) {
        (Some(old), _) => Target::Old(old),
        (None, Some(start)) => {
            let end = args.end.ok_or_else(|| no_end(verb, line))?;
            Target::Span { start, end }
        }
        (None, None) => return Err(missing("old")),
    };
    if verb == "delete" {
        return Ok(Verb::Delete { file, target });
    }
    if verb == "replace" {
        let new = args.new.ok_or_else(|| missing("new"))?;
        return Ok(Verb::Replace { file, target, new });
    }
    let place = args.place.ok_or_else(|| missing("after"))?;
    if let Some(to) = &args.to
        && to.value == file.value
    {
        return Err(Diagnostic::new(to.line, "to is the same path as file")
            .help("remove this line; with no to, the lines stay in the same file"));
    }
    Ok(Verb::Move {
        file,
        target,
        to: args.to,
        place,
    })
}
