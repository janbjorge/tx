//! Find the quoted lines of a program in the lines of a file, and say what
//! to write when they are not in exactly one place.

#![expect(
    clippy::result_large_err,
    reason = "a failure exists only on the error path; boxing it adds noise to every planning step"
)]

use tx_lang::Diagnostic;
use tx_lang::{Arg, Lines, Place, Target};

/// Most line numbers or file lines that an error prints.
pub(crate) const LISTED_LINES_CAP: usize = 10;

/// Most quoted lines that the search for a near match compares at each place.
const COMPARED_LINES_CAP: usize = 100;

/// Most characters of a line that an error prints.
const PRINTED_CHARS_CAP: usize = 200;

/// The start of each place at or after `from` where `have` holds all of `want`.
fn places(have: &[String], want: &[String], from: usize) -> Vec<usize> {
    let mut found = Vec::new();
    for at in from..have.len() {
        if have[at..].starts_with(want) {
            found.push(at);
        }
    }
    found
}

/// The index of the one place of the argument `name` of a `verb` call.
fn locate(
    have: &[String],
    want: &Arg<Lines>,
    name: &str,
    verb: &str,
    path: &str,
) -> Result<usize, Diagnostic> {
    match places(have, &want.value, 0).as_slice() {
        [only] => Ok(*only),
        [] => Err(missing(have, want, name, path)),
        several => Err(ambiguous(several, want.line, (name, verb), path)),
    }
}

/// The first and the last line number of a target, both included.
pub(crate) fn span(
    have: &[String],
    target: &Target,
    verb: &str,
    path: &str,
) -> Result<(usize, usize), Diagnostic> {
    match target {
        Target::Old(old) => {
            let at = locate(have, old, "old", verb, path)?;
            Ok((at + 1, at + old.value.len()))
        }
        Target::Span { start, end } => {
            let at = locate(have, start, "start", verb, path)?;
            let below = at + start.value.len();
            if let Some(&found) = places(have, &end.value, below).first() {
                return Ok((at + 1, found + end.value.len()));
            }
            if places(have, &end.value, 0).is_empty() {
                return Err(missing(have, end, "end", path));
            }
            let headline = format!("`end` is not below `start` in {path}");
            Err(Diagnostic::new(end.line, headline)
                .note(format!("`start` is lines {}..{below}", at + 1))
                .help("write as `end` lines that are below `start`"))
        }
    }
}

/// The line number before which a place adds lines. One past the last line
/// is the end of the file.
pub(crate) fn place(have: &[String], place: &Place, path: &str) -> Result<usize, Diagnostic> {
    match place {
        Place::Before(lines) => Ok(locate(have, lines, "before", "insert", path)? + 1),
        Place::After(lines) => {
            Ok(locate(have, lines, "after", "insert", path)? + lines.value.len() + 1)
        }
        Place::Top => Ok(1),
        Place::Bottom => Ok(have.len() + 1),
    }
}

fn ambiguous(found: &[usize], line: usize, (name, verb): (&str, &str), path: &str) -> Diagnostic {
    let mut numbers = Vec::new();
    for at in found.iter().take(LISTED_LINES_CAP) {
        numbers.push((at + 1).to_string());
    }
    let mut listed = numbers.join(", ");
    if found.len() > LISTED_LINES_CAP {
        listed = format!("{listed} and {} more", found.len() - LISTED_LINES_CAP);
    }
    let headline = format!(
        "`{name}` is in {} places of {path}: lines {listed}",
        found.len()
    );
    // The help must not lead to an edit that the writer does not want: a line
    // added to a target is replaced, deleted or moved with it.
    let unique = format!("to `{name}`, so that it is in one place");
    let help = match (name, verb) {
        ("old", "delete") => {
            "use `replace`: quote a neighbour line in `old` too, and keep that line in `new`"
                .to_string()
        }
        ("old", "move") => {
            "the lines that you add to `old` move too, so add only lines that belong to the move"
                .to_string()
        }
        ("old", _) => format!("add the lines above or below {unique}, and write them in `new` too"),
        ("after", _) => "add the lines above to `after`, or write `before` with the lines below that place, so that it is in one place"
            .to_string(),
        ("before", _) => "add the lines below to `before`, or write `after` with the lines above that place, so that it is in one place"
            .to_string(),
        // Lines added below `start` can pass the wanted `end`, and the span then
        // takes a later one.
        _ => "quote the whole block in `old`, or add to `start` only lines that are above the `end` lines"
            .to_string(),
    };
    Diagnostic::new(line, headline).help(help)
}

/// The error for lines that are in no place. It names the closest thing
/// that the file has.
fn missing(have: &[String], want: &Arg<Lines>, name: &str, path: &str) -> Diagnostic {
    let lines = want.value.as_slice();
    let absent = Diagnostic::new(want.line, format!("`{name}` is not in {path}"));
    if let Some(at) = hidden_control(have, lines) {
        let note = format!(
            "line {} holds a control character that `{name}` cannot show",
            at + 1
        );
        return absent.note(note).help(
            "quote other lines that do not hold that character, or replace the text with `files` and `find`",
        );
    }
    if let Some((at, differs)) = other_indent(have, lines) {
        // Start at the line that differs when the lines from `at` do not reach it.
        let from = if differs - at < LISTED_LINES_CAP {
            at
        } else {
            differs
        };
        let shown = &have[from..have.len().min(from + lines.len().min(LISTED_LINES_CAP))];
        let headline = format!("`{name}` is not in {path} with this indent");
        return Diagnostic::new(want.line, headline)
            .note(format!(
                "line {} has the same text with other spaces",
                differs + 1
            ))
            .help(copy_help(shown, "copy the lines as the file has them"))
            .help_lines(shown.iter().map(|line| clip(line)));
    }
    if let [only] = lines
        && let Some((at, whole)) = holds_part(have, only.trim())
    {
        let headline = format!(
            "`{name}` takes whole lines, and this is a part of line {} of {path}",
            at + 1
        );
        return Diagnostic::new(want.line, headline)
            .help(copy_help(
                std::slice::from_ref(whole),
                "copy the whole line",
            ))
            .help_lines([clip(whole)]);
    }
    near_miss(have, lines, name, absent)
}

/// Add the closest lines of the file to `absent`, with the first that differs.
fn near_miss(have: &[String], lines: &[String], name: &str, absent: Diagnostic) -> Diagnostic {
    let Some((best, differs)) = closest(have, lines) else {
        return absent.help("copy whole lines from `tx peek`, without the number and the `|`");
    };
    let got = have
        .get(best + differs)
        .map_or("the end of the file", String::as_str);
    let (got, quoted) = printed_pair(got, &lines[differs]);
    absent
        .note(format!(
            "it is close to lines {}..{}, but line {} is different",
            best + 1,
            best + lines.len(),
            best + differs + 1
        ))
        .note_lines([format!("  file: {got}"), format!("  {name}: {quoted}")])
}

/// Two different lines as an error prints them. When the cut would hide the
/// difference, both start just before it.
fn printed_pair(one: &str, other: &str) -> (String, String) {
    if clip(one) != clip(other) {
        return (clip(one), clip(other));
    }
    let equal = one
        .chars()
        .zip(other.chars())
        .take_while(|(left, right)| left == right);
    let from = equal.count().saturating_sub(20);
    let tail = |line: &str| {
        let rest: String = line.chars().skip(from).collect();
        format!("[cut] {}", clip(&rest))
    };
    (tail(one), tail(other))
}

/// The line, cut after `PRINTED_CHARS_CAP` characters with a mark.
fn clip(line: &str) -> String {
    match line.char_indices().nth(PRINTED_CHARS_CAP) {
        Some((end, _)) => format!("{} [cut]", &line[..end]),
        None => line.to_string(),
    }
}

/// The help for printed lines. A cut line cannot be copied from the error.
fn copy_help<'a>(shown: &[String], whole: &'a str) -> &'a str {
    if shown.iter().any(|line| clip(line) != *line) {
        "a line is cut here; copy it whole from `tx peek`, or replace the text with `files` and `find`"
    } else {
        whole
    }
}

/// A character that `tx` does not print.
fn is_hidden(ch: char) -> bool {
    ch.is_control() && ch != '\t'
}

/// The characters of a line that `tx peek` prints.
fn visible(line: &str) -> impl Iterator<Item = char> {
    line.chars().filter(|&ch| !is_hidden(ch))
}

/// A place where each line of the file is `alike` its quoted line, and the
/// first line there that is not equal to it. The first lines find the places,
/// and all lines of a place are compared before it counts.
fn alike_place(
    have: &[String],
    want: &[String],
    alike: impl Fn(&str, &str) -> bool,
) -> Option<(usize, usize)> {
    let head = &want[..want.len().min(COMPARED_LINES_CAP)];
    let holds = |at: usize, part: &[String]| {
        have.get(at..at + part.len())
            .is_some_and(|rest| rest.iter().zip(part).all(|(one, other)| alike(one, other)))
    };
    (0..have.len())
        .filter(|&at| holds(at, head))
        // shortcut: only the first places are compared in full, to bound the time.
        .take(LISTED_LINES_CAP)
        .find_map(|at| {
            if !holds(at, want) {
                return None;
            }
            let differs = have[at..]
                .iter()
                .zip(want)
                .position(|(one, other)| one != other)?;
            Some((at, at + differs))
        })
}

/// The first line that differs from its quoted line only in characters that
/// `tx peek` does not print.
fn hidden_control(have: &[String], want: &[String]) -> Option<usize> {
    let (_, line) = alike_place(have, want, |one, other| visible(one).eq(visible(other)))?;
    have[line].chars().any(is_hidden).then_some(line)
}

/// The first place that has the text of `want` with other spaces at the edges,
/// and its first line with other spaces.
fn other_indent(have: &[String], want: &[String]) -> Option<(usize, usize)> {
    alike_place(have, want, |one, other| one.trim() == other.trim())
}

fn holds_part<'a>(have: &'a [String], part: &str) -> Option<(usize, &'a String)> {
    if part.is_empty() {
        return None;
    }
    have.iter()
        .enumerate()
        .find(|(_, line)| line.contains(part))
}

/// The place with the most equal lines, and the index of the first line of
/// `want` that differs there. `None` when no line is equal anywhere.
fn closest(have: &[String], want: &[String]) -> Option<(usize, usize)> {
    let mut best = None;
    let mut most = 0;
    for at in 0..have.len() {
        let equal = have[at..]
            .iter()
            .zip(want.iter().take(COMPARED_LINES_CAP))
            .filter(|(one, other)| one == other)
            .count();
        if equal > most {
            (best, most) = (Some(at), equal);
        }
    }
    let at = best?;
    let differs = (0..want.len()).find(|&index| have.get(at + index) != Some(&want[index]))?;
    Some((at, differs))
}
