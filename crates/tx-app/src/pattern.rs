#![expect(
    clippy::result_large_err,
    reason = "a failure exists only on the error path; boxing it adds noise to every planning step"
)]

use crate::exec::Failure;
use regex::Regex;
use std::fmt::Write as _;
use tx_lang::Diagnostic;
use tx_lang::{Arg, line_argument};

/// One maximal run of consecutive lines that a pattern `replace` changes.
pub(crate) struct MatchRun {
    /// 1-based line number of the first changed line.
    pub(crate) start: usize,
    pub(crate) new_lines: Vec<String>,
}

impl MatchRun {
    pub(crate) fn last_line(&self) -> usize {
        self.start + self.new_lines.len() - 1
    }
}

/// A replacement that the regex crate expands as the writer meant it.
pub(crate) struct Template {
    pub(crate) text: String,
    /// One note for each reference that tx read in another way than the
    /// regex crate does.
    pub(crate) notes: Vec<String>,
}

/// Read the `new` of a pattern `replace` as a regex replacement template. The scan
/// follows `find_cap_ref` in regex-automata `util/interpolate.rs`: `$$` is
/// one dollar sign, an unbraced name is the longest run of `[0-9A-Za-z_]`,
/// and a `$` with no name is plain text. The regex crate expands a group
/// that the pattern lacks to nothing. Agents write `$this` or `$1text` for
/// text, so a reference that names no group of the pattern is read so:
/// - a braced text that is no name, such as `${(k)x}`: plain text;
/// - a name with no digit first, when the pattern has no group: plain text;
/// - `$`, a group number, then more name text: the group, then the text.
///
/// In doubt the result is the first reference to refuse.
pub(crate) fn read_replacement(regex: &Regex, replacement: &str) -> Result<Template, String> {
    let mut text = String::new();
    let mut notes = Vec::new();
    let mut at = 0;
    while let Some(offset) = replacement[at..].find('$') {
        text.push_str(&replacement[at..at + offset]);
        at += offset;
        let rest = &replacement[at + 1..];
        if rest.starts_with('$') {
            text.push_str("$$");
            at += 2;
            continue;
        }
        let Some((name, used)) = reference_at(rest) else {
            text.push('$');
            at += 1;
            continue;
        };
        let reference = &replacement[at..at + used];
        let braced = rest.starts_with('{');
        at += used;
        if !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || name.is_empty()
        {
            text.push('$');
            text.push_str(reference);
            notes.push(format!(
                "tx kept `{reference}` as text: it is no group name"
            ));
        } else if group_is_defined(regex, name) {
            text.push_str(reference);
        } else if name.as_bytes()[0].is_ascii_digit() {
            let digits = name.bytes().take_while(u8::is_ascii_digit).count();
            if braced || digits == name.len() || !group_is_defined(regex, &name[..digits]) {
                return Err(reference.to_string());
            }
            let read = format!("${{{}}}{}", &name[..digits], &name[digits..]);
            text.push_str(&read);
            notes.push(format!(
                "tx read `{reference}` as `{read}`: group {} and the text",
                &name[..digits]
            ));
        } else if regex.captures_len() == 1 {
            text.push('$');
            text.push_str(reference);
            notes.push(format!(
                "tx kept `{reference}` as text: the pattern has no group"
            ));
        } else {
            return Err(reference.to_string());
        }
    }
    text.push_str(&replacement[at..]);
    Ok(Template { text, notes })
}

/// The changes of one pattern `replace`.
pub(crate) struct MatchPlan {
    /// For each file, the runs of its lines with a match. `true` marks a run
    /// that the replacement leaves as it is: it claims its lines for the
    /// overlap check and is never staged.
    pub(crate) files: Vec<Vec<(MatchRun, bool)>>,
    /// The text of the `OK` line after the file names, with a line for
    /// each note.
    pub(crate) summary: String,
}

/// The matches of one file.
struct FileCount<'a> {
    file: &'a Arg<String>,
    count: usize,
    /// Occurrences of the pattern text, read as literal text.
    literal: usize,
}

/// Plan a pattern `replace` over all lines of each file. Each file must have a match.
pub(crate) fn plan_matches(
    texts: &[(&Arg<String>, &[String])],
    find: &Arg<String>,
    new: &Arg<String>,
) -> Result<MatchPlan, Failure> {
    let regex = Regex::new(&find.value).map_err(|err| invalid_pattern(find, &err))?;
    let template = read_replacement(&regex, &new.value)
        .map_err(|reference| undefined_group(new.line, &reference))?;
    let mut files = Vec::new();
    let mut counts = Vec::new();
    for &(file, lines) in texts {
        let mut found = FileCount {
            file,
            count: 0,
            literal: 0,
        };
        let mut changed = Vec::new();
        let mut claimed = Vec::new();
        for (index, text) in lines.iter().enumerate() {
            found.literal += text.matches(find.value.as_str()).count();
            let hits = regex.find_iter(text).count();
            if hits == 0 {
                continue;
            }
            found.count += hits;
            let replaced = regex.replace_all(text, template.text.as_str());
            if replaced == text.as_str() {
                push_changed_line(&mut claimed, index + 1, text.clone());
            } else {
                push_changed_line(&mut changed, index + 1, replaced.into_owned());
            }
        }
        let mut runs: Vec<(MatchRun, bool)> = Vec::new();
        runs.extend(changed.into_iter().map(|run| (run, false)));
        runs.extend(claimed.into_iter().map(|run| (run, true)));
        files.push(runs);
        counts.push(found);
    }
    check_counts(find, &counts, &files)?;
    let mut summary = summary_line(&counts);
    for note in template.notes {
        let _ = write!(summary, "\nnote: {note}");
    }
    Ok(MatchPlan { files, summary })
}

fn check_counts(
    find: &Arg<String>,
    counts: &[FileCount<'_>],
    files: &[Vec<(MatchRun, bool)>],
) -> Result<(), Failure> {
    let first = counts.first().map_or("", |found| found.file.value.as_str());
    if counts.iter().all(|found| found.count == 0) {
        return Err(no_match(find, counts, first));
    }
    if let Some(absent) = counts.iter().find(|found| found.count == 0) {
        return Err(absent_failure(counts, absent));
    }
    if files.iter().flatten().all(|(_, claim_only)| *claim_only) {
        let headline = format!("replace changes nothing in {}", paths_of(counts));
        let diagnostic = Diagnostic::new(find.line, headline)
            .note("every match is replaced by the same text")
            .help("write a `new` that differs from the match, or remove this call");
        return Err(Failure::new(3, Some(first), diagnostic));
    }
    Ok(())
}

fn paths_of(counts: &[FileCount<'_>]) -> String {
    let paths: Vec<&str> = counts
        .iter()
        .map(|found| found.file.value.as_str())
        .collect();
    paths.join(", ")
}

/// `a.py 2, b.py 1`, for the files with a match.
fn counts_of(counts: &[FileCount<'_>]) -> String {
    let mut parts = Vec::new();
    for found in counts.iter().filter(|found| found.count > 0) {
        parts.push(format!("{} {}", found.file.value, found.count));
    }
    parts.join(", ")
}

/// `3 matches`, with a count for each file when there is more than one.
fn summary_line(counts: &[FileCount<'_>]) -> String {
    let total: usize = counts.iter().map(|found| found.count).sum();
    let noun = if total == 1 { "match" } else { "matches" };
    let mut summary = format!("{total} {noun}");
    if counts.len() > 1 {
        let _ = write!(summary, " ({})", counts_of(counts));
    }
    summary
}

/// A replacement that uses a group the pattern does not define.
fn undefined_group(line: usize, reference: &str) -> Failure {
    let diagnostic = Diagnostic::new(
        line,
        "the replacement uses a group that the pattern does not define",
    )
    .label(format!("no group `{reference}`"))
    .help("define the group in the pattern, or write `$$` for a literal dollar sign");
    Failure::new(3, None, diagnostic)
}

fn invalid_pattern(find: &Arg<String>, err: &regex::Error) -> Failure {
    let text = err.to_string();
    let last = text.lines().next_back().unwrap_or("");
    let reason = last.strip_prefix("error: ").unwrap_or(last);
    let mut diagnostic =
        Diagnostic::new(find.line, "the pattern is not a valid regular expression").label(reason);
    let escaped = regex::escape(&find.value);
    if escaped != find.value {
        diagnostic = diagnostic
            .help("for literal text write")
            .help_lines([line_argument("find", &escaped)]);
    }
    Failure::new(3, None, diagnostic)
}

/// The pattern has no match in any file.
fn no_match(find: &Arg<String>, counts: &[FileCount<'_>], path: &str) -> Failure {
    let literal: usize = counts.iter().map(|found| found.literal).sum();
    let escaped = regex::escape(&find.value);
    let headline = format!("the pattern has no match in {}", paths_of(counts));
    let head = Diagnostic::new(find.line, headline);
    let diagnostic = if literal == 0 || escaped == find.value {
        head.note("`find` is a regular expression and is case-sensitive")
    } else {
        let times = if literal == 1 { "time" } else { "times" };
        head.label("matches nothing as a regular expression")
            .note(format!(
                "the same characters occur {literal} {times} as literal text"
            ))
            .help("for literal text write")
            .help_lines([line_argument("find", &escaped)])
    };
    Failure::new(3, Some(path), diagnostic)
}

/// The pattern has no match in one file of several.
fn absent_failure(counts: &[FileCount<'_>], absent: &FileCount<'_>) -> Failure {
    let path = &absent.file.value;
    let listed = counts_of(counts);
    let diagnostic = Diagnostic::new(
        absent.file.line,
        format!("the pattern has no match in {path}"),
    )
    .note(format!("the pattern has matches in {listed}"))
    .help("remove this path from `files`, or change the pattern");
    Failure::new(3, Some(path), diagnostic)
}

/// The name that follows a `$`, and the length of the reference with the
/// `$`. A braced name may hold any text up to the first `}`.
fn reference_at(rest: &str) -> Option<(&str, usize)> {
    if let Some(braced) = rest.strip_prefix('{') {
        let close = braced.find('}')?;
        return Some((&braced[..close], close + 3));
    }
    let length = rest
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        .count();
    (length > 0).then(|| (&rest[..length], length + 1))
}

fn group_is_defined(regex: &Regex, name: &str) -> bool {
    let Ok(number) = name.parse::<usize>() else {
        for group in regex.capture_names().flatten() {
            if group == name {
                return true;
            }
        }
        return false;
    };
    number < regex.captures_len()
}

/// Add a changed line to `runs`. A line that follows the last run joins it.
/// This is the one place that merges changed lines.
pub(crate) fn push_changed_line(runs: &mut Vec<MatchRun>, line_number: usize, line: String) {
    match runs.last_mut() {
        Some(run) if run.last_line() + 1 == line_number => run.new_lines.push(line),
        _ => runs.push(MatchRun {
            start: line_number,
            new_lines: vec![line],
        }),
    }
}

#[cfg(test)]
#[path = "pattern_tests.rs"]
mod tests;
