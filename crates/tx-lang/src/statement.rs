//! The meaning of the fields of one statement. The reader takes the
//! fields in the order of the form, and every other order is an error.

use std::collections::VecDeque;
use std::str::FromStr;

use crate::ast::{BlockKind, FileRef, Place, Scope, Target, Verb};
use crate::diagnose::{block_kind_missing, block_number_error, unknown_kind_error};
use crate::diagnostic::Diagnostic;
use crate::lines::Field;
use crate::print::{field_lines, pad_lines};

const LINES_HINT: &str = "write `first { TEXT }` and `last { TEXT }` with text from the first and \
                          the last line of the span";
const WHERE_HINT: &str = "write `where { TEXT }` with the text that the line contains";
const REGION_HINT: &str = "write `from { TEXT }`, then `until { TEXT }`, below `target { region }`";
const TARGETS: &str = "`lines N..N`, `line`, `block KIND` or `region`";
const PLACES: &str = "`before TARGET`, `after TARGET`, `before first line` or `after last line`";
const LOCATORS: [&str; 5] = ["where", "first", "last", "from", "until"];

/// The fields of one statement, or of the `to` field of a move.
pub(crate) struct Reader {
    items: VecDeque<Field>,
    seen: Vec<&'static str>,
    verb: &'static str,
    nested: bool,
    close: usize,
}

/// A path, with the program line that names it.
type Path = (FileRef, usize);

impl Reader {
    pub(crate) fn new(items: Vec<Field>, verb: &'static str, nested: bool, close: usize) -> Self {
        Self {
            items: items.into(),
            seen: Vec::new(),
            verb,
            nested,
            close,
        }
    }

    fn allowed(&self, name: &str) -> bool {
        if name == "file" || LOCATORS.contains(&name) {
            return true;
        }
        if self.nested {
            return name == "place";
        }
        matches!(
            (self.verb, name),
            ("replace", "target" | "with")
                | ("delete", "target")
                | ("insert", "place" | "with")
                | ("move", "target" | "to")
                | ("sub", "target" | "find" | "with" | "expect")
                | ("create", "with")
        )
    }

    fn owner(&self) -> String {
        if self.nested {
            "the `to` field".to_string()
        } else {
            format!("{} statement", self.verb)
        }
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
            format!("write the `{name}` field before the `}}`")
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
                "file" if self.verb == "move" && !self.nested => error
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
            return match (self.verb, name) {
                ("move", "place") if !self.nested => {
                    error.note("the place of a move goes in the `to` field")
                }
                _ => error,
            };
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
            return error.help_lines(indented(lines, self.pad()));
        }
        error
    }

    fn owner_with_article(&self) -> String {
        if self.nested {
            self.owner()
        } else {
            format!("a {}", self.owner())
        }
    }

    fn files(&mut self) -> Result<Vec<Path>, Diagnostic> {
        let field = self.take("file", "")?;
        paths(&field, self.nested)
    }

    fn check_versions(&self, files: &[Path], needs: bool) -> Result<(), Diagnostic> {
        let lone = files.len() == 1;
        for (file, number) in files {
            check_version(*number, file, needs, self.nested, lone)?;
        }
        Ok(())
    }

    pub(crate) fn replace(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        let target = self.target()?;
        self.check_versions(&files, is_lines(&target))?;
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
        self.check_versions(&files, is_lines(&target))?;
        Ok(Verb::Delete {
            files: refs(files),
            target,
        })
    }

    pub(crate) fn insert(&mut self) -> Result<Verb, Diagnostic> {
        let files = self.files()?;
        let place = self.place()?;
        self.check_versions(&files, place_is_lines(&place))?;
        let with = self.with_lines()?;
        Ok(Verb::Insert {
            files: refs(files),
            place,
            with,
            as_written: false,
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
        self.check_versions(&files, is_lines(&target))?;
        let to = self.take("to", "")?;
        let mut inner = Self::new(to.inner, "move", true, to.close);
        let mut to_files = inner.files()?;
        if let Some((_, number)) = to_files.get(1) {
            return Err(
                Diagnostic::new(*number, "a move has more than one destination file")
                    .help("write one statement for each destination"),
            );
        }
        let to_place = inner.place()?;
        inner.check_versions(&to_files, place_is_lines(&to_place))?;
        inner.finish()?;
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
        self.check_versions(&files, false)?;
        if let Some((file, number)) = files.first()
            && let Some(version) = file.version
        {
            return Err(Diagnostic::new(
                *number,
                "a create names a new file, so it has no version",
            )
            .at(format!("@v{version}"))
            .help("write")
            .help_lines(indented(field_lines("file", &[file.path.as_str()]), "  ")));
        }
        let with = self.take("with", "")?;
        // `with { }` is one empty line, and nobody wants a file of one
        // empty line.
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
        self.check_versions(&files, needs)?;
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
            return Err(
                Diagnostic::new(field.line, format!("the text of `{name}` is empty"))
                    .at(name)
                    .help(format!("write the text that the line contains in `{name}`")),
            );
        }
        Ok(text.to_string())
    }

    /// The text of `first` or `last`. An empty text is valid: it stands for
    /// a line with no text.
    fn edge(&mut self, name: &'static str, hint: &str) -> Result<String, Diagnostic> {
        let field = self.take(name, hint)?;
        Ok(one_line(&field)?.to_string())
    }

    fn pad(&self) -> &'static str {
        if self.nested { "    " } else { "  " }
    }

    fn target(&mut self) -> Result<Target, Diagnostic> {
        let field = self.take("target", "")?;
        let text = one_line(&field)?;
        let words = lowered(text);
        let head = target_head(&field, &as_strs(&words), TARGETS, (self.pad(), ""))?;
        self.locate(head, false)
    }

    fn scope(&mut self) -> Result<Scope, Diagnostic> {
        let field = self.take("target", "")?;
        let text = one_line(&field)?;
        let words = lowered(text);
        let names = as_strs(&words);
        if names == ["all", "lines"] {
            return Ok(Scope::AllLines);
        }
        let wanted = "`all lines`, `lines N..N`, `line`, `block KIND` or `region`";
        let head = target_head(&field, &names, wanted, (self.pad(), ""))?;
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
        let words = lowered(text);
        let names = as_strs(&words);
        let pad = self.pad();
        if let [word @ ("before" | "after"), ..] = names.as_slice()
            && let Some(error) = nested_place(&field, word, text, pad)
        {
            return Err(error);
        }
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

fn lowered(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        words.push(word.to_ascii_lowercase());
    }
    words
}

/// The one value line of a field that takes exactly one line.
fn one_line(field: &Field) -> Result<&str, Diagnostic> {
    if field.values.len() > 1 {
        return Err(Diagnostic::new(
            field.value_line(1),
            format!("`{}` takes one line", field.name),
        )
        .help(format!("write `{} {{ VALUE }}`", field.name)));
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

/// A place that holds fields, as in `place { after target { lines 5..9 } }`.
/// The place takes the words of a target field, and the other fields of
/// the target go on the lines below it. The help is built from the text of
/// the place, so the writer keeps their own values.
fn nested_place(field: &Field, word: &str, text: &str, pad: &str) -> Option<Diagnostic> {
    let rest = text.trim_start().get(word.len()..)?.trim_start();
    let fields = inline_fields(rest)?;
    let given = |name: &str| fields.iter().find(|(seen, _)| seen == name);
    let head = match (given("target"), given("where")) {
        (Some((_, head)), _) => head.clone(),
        (None, Some(_)) => "line".to_string(),
        (None, None) => return None,
    };
    let needs: &[&str] = match head.split_whitespace().next() {
        Some("lines") => &["first", "last"],
        Some("region") => &["from", "until"],
        _ => &["where"],
    };
    let mut help = vec![format!("place {{ {word} {head} }}")];
    for name in needs {
        let value = given(name).map_or("TEXT", |(_, value)| value.as_str());
        help.extend(field_lines(name, &[value]));
    }
    Some(
        Diagnostic::new(
            field.line,
            "a place holds the words of a target, not a field",
        )
        .at(rest)
        .note("the other fields of the target go on the lines below the place")
        .help("write")
        .help_lines(indented(help, pad)),
    )
}

/// The `NAME { value }` groups of a text that holds fields one after
/// another, as in `target { lines 5..9 } first { a }`. `None` when the
/// text does not start with a field of a target.
fn inline_fields(text: &str) -> Option<Vec<(String, String)>> {
    let mut fields = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (name, after) = rest.split_once(" {")?;
        if name != "target" && !LOCATORS.contains(&name) {
            return None;
        }
        let after = after.strip_prefix(' ').unwrap_or(after);
        let end = next_field(after).unwrap_or(after.len());
        let value = after[..end].trim_end().strip_suffix('}')?.trim_end();
        fields.push((name.to_string(), value.to_string()));
        rest = after[end..].trim_start();
    }
    (!fields.is_empty()).then_some(fields)
}

/// The offset just past the `}` that closes a group, when another field
/// of a target follows it.
fn next_field(text: &str) -> Option<usize> {
    let mut first: Option<usize> = None;
    for name in ["target", "where", "first", "last", "from", "until"] {
        if let Some(at) = text.find(&format!("}} {name} {{")) {
            first = Some(first.map_or(at + 1, |seen| seen.min(at + 1)));
        }
    }
    first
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
fn paths(field: &Field, nested: bool) -> Result<Vec<Path>, Diagnostic> {
    let pad = if nested { "    " } else { "  " };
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
        && let Some(digits) = suffix.strip_prefix(['v', 'V'])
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
fn check_version(
    number: usize,
    file: &FileRef,
    needs: bool,
    nested: bool,
    lone: bool,
) -> Result<(), Diagnostic> {
    if !needs || file.version.is_some() {
        return Ok(());
    }
    let pad = if nested { "    " } else { "  " };
    bare_number_version(number, file, pad, lone).map_or(Ok(()), Err)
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
