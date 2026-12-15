//! The meaning of the fields of one statement. The reader takes the
//! fields in the order of the form, and every other order is an error.

use std::collections::VecDeque;
use std::str::FromStr;

use crate::ast::{BlockKind, FileRef, Place, Scope, Target, Verb};
use crate::diagnose::{block_kind_missing, block_number_error, unknown_kind_error};
use crate::diagnostic::Diagnostic;
use crate::lines::Field;
use crate::print::{field_lines, pad_lines};

const PAD: &str = "  ";

const LINES_HINT: &str = "write a `first` field and a `last` field with text from the first and \
                          the last line of the span";
const WHERE_HINT: &str = "write a `where` field with the text that the line contains";
const REGION_HINT: &str = "write a `from` field, then an `until` field, below the `target` field";
const TARGETS: &str = "`lines N..N`, `line`, `block KIND` or `region`";
const PLACES: &str = "`before TARGET`, `after TARGET`, `before first line` or `after last line`";
const LOCATORS: [&str; 5] = ["where", "first", "last", "from", "until"];

/// The fields of one statement.
pub(crate) struct Reader {
    items: VecDeque<Field>,
    seen: Vec<&'static str>,
    verb: &'static str,
    /// The program line that ends the statement: the next verb line or `end`.
    close: usize,
}

/// A path, with the program line that names it.
type Path = (FileRef, usize);

impl Reader {
    pub(crate) fn new(items: Vec<Field>, verb: &'static str, close: usize) -> Self {
        Self {
            items: items.into(),
            seen: Vec::new(),
            verb,
            close,
        }
    }

    fn allowed(&self, name: &str) -> bool {
        if name == "file" || LOCATORS.contains(&name) {
            return true;
        }
        matches!(
            (self.verb, name),
            ("replace", "target" | "with")
                | ("delete", "target")
                | ("insert", "place" | "with")
                | ("move", "target" | "to" | "place")
                | ("sub", "target" | "find" | "with" | "expect")
                | ("create", "with")
        )
    }

    fn owner(&self) -> String {
        format!("{} statement", self.verb)
    }

    pub(crate) fn finish(&mut self) -> Result<(), Diagnostic> {
        match self.items.front() {
            Some(found) => Err(self.wrong(found, None, "")),
            None => Ok(()),
        }
    }

    fn take(&mut self, name: &'static str, hint: &str) -> Result<Field, Diagnostic> {
        match self.items.pop_front() {
            Some(field) if field.name == name => {
                self.seen.push(name);
                Ok(field)
            }
            Some(field) => Err(self.wrong(&field, Some(name), hint)),
            None => Err(self.missing(name, hint)),
        }
    }

    fn missing(&self, name: &str, hint: &str) -> Diagnostic {
        let help = if hint.is_empty() {
            format!("write the `{name}` field before the next statement or `end`")
        } else {
            hint.to_string()
        };
        let error = Diagnostic::new(
            self.close,
            format!("{} has no `{name}` field", self.owner()),
        )
        .label("the statement ends here")
        .help(help);
        let sample = match name {
            "where" | "first" | "last" | "with" => "TEXT",
            "from" => "FROM",
            "until" => "UNTIL",
            "find" => "PATTERN",
            "expect" => "N",
            _ => return error,
        };
        error.help_lines(pad_lines(field_lines(name, &[sample])))
    }

    /// An error for a field that is not the one that the form wants next.
    fn wrong(&self, found: &Field, wanted: Option<&str>, hint: &str) -> Diagnostic {
        let name = found.name;
        let number = found.line;
        if self.seen.contains(&name) {
            let error = Diagnostic::new(number, format!("`{name}` is given twice")).at(name);
            return match name {
                "file" if self.verb == "move" => error
                    .note("the destination of a move is in the `to` field")
                    .help("list all paths in one `file` field, one on each line"),
                "file" => error.help("list all paths in one `file` field, one on each line"),
                "with" => error.help("write all lines of the text in one `with` block"),
                _ => error.help("write each field once"),
            };
        }
        if !self.allowed(name) {
            let error = Diagnostic::new(
                number,
                format!("`{name}` is not a field of {}", self.owner_with_article()),
            )
            .at(name)
            .help("remove this field");
            return error;
        }
        let headline = match wanted {
            Some(field) => format!("expected `{field}`"),
            None => format!("`{name}` is out of order"),
        };
        let error = Diagnostic::new(number, headline)
            .at(name)
            .label(format!("found `{name}`"));
        let error = if hint.is_empty() {
            error
        } else {
            error.help(hint)
        };
        if wanted == Some("first") {
            let mut lines = field_lines("first", &["TEXT"]);
            lines.extend(field_lines("last", &["TEXT"]));
            return error.help_lines(indented(lines, PAD));
        }
        error
    }

    fn owner_with_article(&self) -> String {
        format!("a {}", self.owner())
    }

    fn files(&mut self) -> Result<Vec<Path>, Diagnostic> {
        let field = self.take("file", "")?;
        paths(&field)
    }

    fn check_versions(files: &[Path], needs: bool) -> Result<(), Diagnostic> {
        let lone = files.len() == 1;
        for (file, number) in files {
            check_version(*number, file, needs, lone)?;
        }
        Ok(())
    }

    pub(crate) fn replace(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        let target = self.target()?;
        Self::check_versions(&files, is_lines(&target))?;
        let with = self.with_lines()?;
        Ok(Verb::Replace {
            files: refs(files),
            target,
            with,
        })
    }

    pub(crate) fn delete(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        let target = self.target()?;
        Self::check_versions(&files, is_lines(&target))?;
        Ok(Verb::Delete {
            files: refs(files),
            target,
        })
    }

    pub(crate) fn insert(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        let place = self.place()?;
        Self::check_versions(&files, place_is_lines(&place))?;
        let with = self.with_lines()?;
        Ok(Verb::Insert {
            files: refs(files),
            place,
            with,
        })
    }

    pub(crate) fn move_verb(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        if let Some((_, number)) = files.get(1) {
            return Err(
                Diagnostic::new(*number, "a move has more than one source file")
                    .help("write one statement for each file"),
            );
        }
        let target = self.target()?;
        Self::check_versions(&files, is_lines(&target))?;
        let to = self.take("to", "")?;
        // The place after `to` has its own locator fields, so a name can come twice.
        self.seen.clear();
        let mut to_files = paths(&to)?;
        if let Some((_, number)) = to_files.get(1) {
            return Err(
                Diagnostic::new(*number, "a move has more than one destination file")
                    .help("write one statement for each destination"),
            );
        }
        let to_place = self.place()?;
        Self::check_versions(&to_files, place_is_lines(&to_place))?;
        let (to_file, _) = to_files.remove(0);
        Ok(Verb::Move {
            files: refs(files),
            target,
            to_file,
            to_place,
        })
    }

    pub(crate) fn create(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        if let Some((_, number)) = files.get(1) {
            return Err(Diagnostic::new(*number, "a create has more than one file")
                .help("write one statement for each file"));
        }
        Self::check_versions(&files, false)?;
        if let Some((file, number)) = files.first()
            && let Some(version) = file.version
        {
            return Err(Diagnostic::new(
                *number,
                "a create names a new file, so it has no version",
            )
            .at(format!("@v{version}"))
            .help("write")
            .help_lines(indented(field_lines("file", &[file.path.as_str()]), PAD)));
        }
        let with = self.take("with", "")?;
        // A `with` of one empty line is a file of one empty line, which nobody wants.
        if with.values == [""] {
            return Err(Diagnostic::new(with.line, "a create has no text")
                .at("with")
                .help(
                    "write the lines of the new file in `with`; tx does not create an empty file",
                ));
        }
        Ok(Verb::Create {
            files: refs(files),
            with: with.values,
        })
    }

    pub(crate) fn sub(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        let scope = self.scope()?;
        let needs = matches!(&scope, Scope::Target(target) if is_lines(target));
        Self::check_versions(&files, needs)?;
        let find = self.text("find", "")?;
        let with = self.take("with", "")?;
        if with.values.len() > 1 {
            return Err(Diagnostic::new(
                with.value_line(1),
                "sub has a second line of `with` text",
            )
            .note("sub takes exactly one line of `with` text")
            .help("remove this line"));
        }
        let expect = self.expect()?;
        Ok(Verb::Sub {
            files: refs(files),
            scope,
            find,
            with: with.values.into_iter().next().unwrap_or_default(),
            expect,
        })
    }

    fn with_lines(&mut self) -> Result<Vec<String>, Diagnostic> {
        Ok(self.take("with", "")?.values)
    }

    fn expect(&mut self) -> Result<usize, Diagnostic> {
        let field = self.take("expect", "")?;
        let text = one_line(&field)?;
        if text == "any" {
            return Err(Diagnostic::new(field.line, "`expect any` is not in v0")
                .at("any")
                .help("write the exact number of substitutions")
                .help_lines(pad_lines(field_lines("expect", &["N"]))));
        }
        whole_number(field.line, text, "the number in `expect`", text)
    }

    fn text(&mut self, name: &'static str, hint: &str) -> Result<String, Diagnostic> {
        let field = self.take(name, hint)?;
        let text = one_line(&field)?;
        if text.is_empty() {
            return Err(Diagnostic::new(field.line, format!("'{name}' is empty"))
                .at(name)
                .help(format!("write the text that the line contains in `{name}`")));
        }
        Ok(text.to_string())
    }

    /// The text of `first` or `last`. An empty text is valid: it stands for
    /// a line with no text.
    fn edge(&mut self, name: &'static str, hint: &str) -> Result<String, Diagnostic> {
        let field = self.take(name, hint)?;
        Ok(one_line(&field)?.to_string())
    }

    fn target(&mut self) -> Result<Target, Diagnostic> {
        let field = self.take("target", "")?;
        let text = one_line(&field)?;
        let words = words_of(text);
        let head = target_head(&field, &as_strs(&words), TARGETS, (PAD, ""))?;
        self.locate(head, false)
    }

    fn scope(&mut self) -> Result<Scope, Diagnostic> {
        let field = self.take("target", "")?;
        let text = one_line(&field)?;
        let words = words_of(text);
        let names = as_strs(&words);
        if names == ["all", "lines"] {
            return Ok(Scope::AllLines);
        }
        let wanted = "`all lines`, `lines N..N`, `line`, `block KIND` or `region`";
        let head = target_head(&field, &names, wanted, (PAD, ""))?;
        // Without `where`, `line` is the line that `find` matches, and `expect`
        // checks the count. A span of one line may leave out `first` and `last`
        // for the same reason: the version names the line, and `find` checks it.
        if matches!(head, TargetHead::Line)
            && self.items.front().map(|field| field.name) == Some("find")
        {
            return Ok(Scope::MatchingLine);
        }
        Ok(Scope::Target(self.locate(head, true)?))
    }

    fn place(&mut self) -> Result<Place, Diagnostic> {
        let field = self.take("place", "")?;
        let text = one_line(&field)?;
        let words = words_of(text);
        let names = as_strs(&words);
        let pad = PAD;
        match names.as_slice() {
            ["before", "first", "line"] => Ok(Place::BeforeFirstLine),
            ["after", "last", "line"] => Ok(Place::AfterLastLine),
            [word @ ("before" | "after"), "line", digits] if is_number(digits) => {
                Err(place_number_error(field.line, word, digits, pad))
            }
            [word @ ("before" | "after"), rest @ ..] => {
                let head = target_head(&field, rest, PLACES, (pad, &format!("{word} ")))?;
                let target = self.locate(head, true)?;
                Ok(if *word == "before" {
                    Place::Before(target)
                } else {
                    Place::After(target)
                })
            }
            _ => Err(not_wanted(&field, text, PLACES)),
        }
    }

    /// `point` is true for a place or a sub scope: one of one line may leave out
    /// `first` and `last`, because the line number and the version name the line.
    fn locate(&mut self, head: TargetHead, point: bool) -> Result<Target, Diagnostic> {
        Ok(match head {
            TargetHead::Lines(start, end) => {
                let next = self.items.front().map(|field| field.name);
                if point && start == end && !matches!(next, Some("first" | "last")) {
                    Target::Lines {
                        start,
                        end,
                        first: None,
                        last: None,
                    }
                } else {
                    Target::Lines {
                        start,
                        end,
                        first: Some(self.edge("first", LINES_HINT)?),
                        last: Some(self.edge("last", "")?),
                    }
                }
            }
            TargetHead::Line => Target::Line {
                where_text: self.text("where", WHERE_HINT)?,
            },
            TargetHead::Block(kind) => Target::Block {
                kind,
                where_text: self.text("where", WHERE_HINT)?,
            },
            TargetHead::Region => Target::Region {
                from: self.text("from", REGION_HINT)?,
                until: self.text("until", "")?,
            },
        })
    }
}

fn as_strs(words: &[String]) -> Vec<&str> {
    let mut names = Vec::new();
    for word in words {
        names.push(word.as_str());
    }
    names
}

fn refs(files: Vec<Path>) -> Vec<FileRef> {
    let mut plain = Vec::new();
    for (file, _) in files {
        plain.push(file);
    }
    plain
}

fn words_of(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        words.push(word.to_string());
    }
    words
}

/// The one value line of a field that takes exactly one line.
fn one_line(field: &Field) -> Result<&str, Diagnostic> {
    if field.values.len() > 1 {
        return Err(Diagnostic::new(
            field.value_line(1),
            format!("'{}' takes one line", field.name),
        )
        .help(format!("write one '| ' line after '{}'", field.name)));
    }
    Ok(field.values.first().map_or("", String::as_str))
}

fn not_wanted(field: &Field, text: &str, wanted: &str) -> Diagnostic {
    Diagnostic::new(field.line, format!("expected {wanted}"))
        .at(text)
        .label(format!("found `{text}`"))
}

#[derive(Clone, Copy)]
enum TargetHead {
    Lines(usize, usize),
    Line,
    Block(BlockKind),
    Region,
}

fn target_head(
    field: &Field,
    names: &[&str],
    wanted: &str,
    (pad, place): (&str, &str),
) -> Result<TargetHead, Diagnostic> {
    let number = field.line;
    match names {
        ["lines", range] => lines_head(number, range),
        ["line"] => Ok(TargetHead::Line),
        ["region"] => Ok(TargetHead::Region),
        ["line", digits] if is_number(digits) => Err(line_number_error(number, digits, pad)),
        ["block"] => Err(block_kind_missing(number)),
        ["block", word] => block_head(number, word, pad, place),
        ["block", word, digits] if is_number(digits) && BlockKind::from_keyword(word).is_some() => {
            Err(block_number_error(number, pad, place, word, digits))
        }
        _ => Err(not_wanted(field, &names.join(" "), wanted)),
    }
}

fn block_head(number: usize, word: &str, pad: &str, place: &str) -> Result<TargetHead, Diagnostic> {
    if let Some(kind) = BlockKind::from_keyword(word) {
        return Ok(TargetHead::Block(kind));
    }
    if let Some((kind, digits)) = word.split_once(':')
        && BlockKind::from_keyword(kind).is_some()
        && is_number(digits)
    {
        return Err(block_number_error(
            number,
            pad,
            place,
            kind,
            &format!(":{digits}"),
        ));
    }
    Err(unknown_kind_error(number, word))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit())
}

/// The fields that name a span from a read, with a number as the span.
fn span_lines(pad: &str, place: &str, number: &str) -> Vec<String> {
    let field = if place.is_empty() { "target" } else { "place" };
    let mut lines = Vec::new();
    lines.extend(field_lines(
        field,
        &[format!("{place}lines {number}..{number}")],
    ));
    lines.extend(field_lines("first", &["TEXT"]));
    lines.extend(field_lines("last", &["TEXT"]));
    indented(lines, pad)
}

fn indented(lines: Vec<String>, pad: &str) -> Vec<String> {
    let mut padded = Vec::new();
    for line in lines {
        if line.is_empty() {
            padded.push(line);
        } else {
            padded.push(format!("{pad}{line}"));
        }
    }
    padded
}

fn place_number_error(number: usize, word: &str, digits: &str, pad: &str) -> Diagnostic {
    let mut write = field_lines("place", &[format!("{word} line")]);
    write.extend(field_lines("where", &["TEXT"]));
    Diagnostic::new(number, "a place has no line number")
        .at(digits)
        .note("to name a span from a read, write this instead")
        .note_lines(span_lines(pad, &format!("{word} "), digits))
        .help("write")
        .help_lines(indented(write, pad))
}

fn line_number_error(number: usize, digits: &str, pad: &str) -> Diagnostic {
    let mut write = field_lines("target", &["line"]);
    write.extend(field_lines("where", &["TEXT"]));
    Diagnostic::new(number, "`line` takes no number")
        .at(digits)
        .note("to name a span from a read, write this instead")
        .note_lines(span_lines(pad, "", digits))
        .help("write")
        .help_lines(indented(write, pad))
}

fn lines_head(number: usize, range: &str) -> Result<TargetHead, Diagnostic> {
    let Some((first, last)) = range.split_once("..") else {
        return Err(span_error(number, range));
    };
    if first.is_empty() || last.is_empty() {
        return Err(span_error(number, range));
    }
    let start: usize = whole_number(number, first, "the first line number", first)?;
    let end: usize = whole_number(number, last, "the last line number", last)?;
    if start > end {
        return Err(
            Diagnostic::new(number, "the first line number is above the second")
                .at(range)
                .label(format!("{start} is above {end}"))
                .help(format!(
                    "write the lower number first, as `lines {end}..{start}`"
                )),
        );
    }
    Ok(TargetHead::Lines(start, end))
}

fn span_error(number: usize, range: &str) -> Diagnostic {
    let suggestion = if is_number(range) {
        format!("{range}..{range}")
    } else {
        "N..N".to_string()
    };
    Diagnostic::new(
        number,
        format!("`lines {range}` is not a span of two numbers"),
    )
    .at(range)
    .label("expected `N..N`")
    .help(format!("write `lines {suggestion}`"))
}

fn whole_number<T: FromStr>(
    number: usize,
    text: &str,
    what: &str,
    mark: &str,
) -> Result<T, Diagnostic> {
    let valid =
        !text.is_empty() && !text.starts_with('0') && text.chars().all(|ch| ch.is_ascii_digit());
    if let (true, Ok(value)) = (valid, text.parse()) {
        return Ok(value);
    }
    Err(
        Diagnostic::new(number, format!("{what} must be a whole number above 0"))
            .at(mark)
            .label(format!("found `{text}`"))
            .help("write a whole number above 0 with no leading zero"),
    )
}

/// The paths of a `file` field, one on each value line.
fn paths(field: &Field) -> Result<Vec<Path>, Diagnostic> {
    let pad = PAD;
    let mut files: Vec<Path> = Vec::new();
    for (index, text) in field.values.iter().enumerate() {
        let number = field.value_line(index);
        check_path_text(number, text, pad)?;
        let file = file_ref(number, text)?;
        if files.iter().any(|(seen, _)| seen.path == file.path) {
            return Err(Diagnostic::new(number, "path named twice")
                .at(text.as_str())
                .help("write each path once"));
        }
        files.push((file, number));
    }
    Ok(files)
}

fn check_path_text(number: usize, text: &str, pad: &str) -> Result<(), Diagnostic> {
    if text.is_empty() {
        return Err(Diagnostic::new(number, "a path is empty")
            .help("write one path on each line of the block"));
    }
    let mut bare = String::new();
    for ch in text.chars() {
        if !matches!(ch, '"' | '\'') {
            bare.push(ch);
        }
    }
    let quoted = text.starts_with(['"', '\'']) || text.ends_with(['"', '\'']);
    if quoted && !bare.trim().is_empty() {
        return Err(Diagnostic::new(number, "a path has no quotes")
            .at(text)
            .help("write")
            .help_lines(indented(field_lines("file", &[bare.trim()]), pad)));
    }
    Ok(())
}

fn file_ref(number: usize, word: &str) -> Result<FileRef, Diagnostic> {
    let mut path = word;
    let mut version = None;
    // Only a trailing `@v` plus digits is a version; any other `@` belongs
    // to the path, as in `packages/@scope/lib/index.ts`.
    if let Some((head, suffix)) = word.rsplit_once('@')
        && let Some(digits) = suffix.strip_prefix('v')
        && !digits.is_empty()
        && digits.chars().all(|ch| ch.is_ascii_digit())
    {
        path = head;
        version = Some(whole_number(
            number,
            digits,
            "the version in @vN",
            &word[head.len()..],
        )?);
    }
    if path.is_empty() {
        return Err(Diagnostic::new(number, "a path is empty")
            .at(word)
            .help(format!("write a path before `{word}`")));
    }
    Ok(FileRef {
        path: path.to_string(),
        version,
    })
}

/// A `lines N..N` span may leave out the version: tx decides at run time
/// whether the version can change the lines. Every other target may name
/// a version too: tx then checks the located lines from that version.
/// Only `PATH@3` on a `lines N..N` span, a version without the `v`, is an
/// error here. `lone` is false for a `file` field with several paths,
/// where one line cannot name the fix.
fn check_version(number: usize, file: &FileRef, needs: bool, lone: bool) -> Result<(), Diagnostic> {
    if !needs || file.version.is_some() {
        return Ok(());
    }
    bare_number_version(number, file, PAD, lone).map_or(Ok(()), Err)
}

fn bare_number_version(number: usize, file: &FileRef, pad: &str, lone: bool) -> Option<Diagnostic> {
    let (head, digits) = file.path.rsplit_once('@')?;
    if head.is_empty() || !is_number(digits) {
        return None;
    }
    let error = Diagnostic::new(number, "a version is `@v` and a number").at(format!("@{digits}"));
    Some(if lone {
        error.help("write").help_lines(indented(
            field_lines("file", &[format!("{head}@v{digits}")]),
            pad,
        ))
    } else {
        error.help(format!("write `{head}@v{digits}`"))
    })
}

fn is_lines(target: &Target) -> bool {
    matches!(target, Target::Lines { .. })
}

fn place_is_lines(place: &Place) -> bool {
    match place {
        Place::Before(target) | Place::After(target) => is_lines(target),
        Place::BeforeFirstLine | Place::AfterLastLine => false,
    }
}
