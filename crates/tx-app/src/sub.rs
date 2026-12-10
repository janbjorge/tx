use crate::edit::{AppliedOpOutput, OpErr, format_conflict, lines_byte_len};
use crate::store::FileStore;
use crate::workspace::{InverseSplice, Workspace};
use regex::Regex;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use tx_domain::buffer::Buffer;

#[derive(Clone, Copy)]
pub(crate) struct SubSpec<'a> {
    pub(crate) path: &'a str,
    pub(crate) version: u64,
    pub(crate) pattern: &'a str,
    pub(crate) replacement: &'a str,
    pub(crate) start: Option<usize>,
    pub(crate) end: Option<usize>,
    pub(crate) expect: Option<usize>,
}

/// One maximal run of consecutive lines that a `sub` op changes.
pub(crate) struct SubRun {
    /// 1-based line number of the first changed line.
    pub(crate) start: usize,
    pub(crate) new_lines: Vec<String>,
}

impl SubRun {
    pub(crate) fn last_line(&self) -> usize {
        self.start + self.new_lines.len() - 1
    }
}

const SUB_DIFF_CONTEXT: usize = 2;

impl<S: FileStore> Workspace<S> {
    pub(crate) fn stage_sub(
        &self,
        staged: &mut HashMap<PathBuf, Buffer>,
        spec: SubSpec<'_>,
        actor: &str,
        tx_id: u64,
    ) -> Result<AppliedOpOutput, OpErr> {
        let rel = self
            .store
            .resolve_rel_path(spec.path)
            .map_err(|err| (3, format!("{err}\n"), None))?;
        let regex = compile_sub_regex(&spec)?;
        let buf = staged.get_mut(&rel).expect("preloaded");
        let (scope_start, scope_end) = sub_scope(buf, &spec)?;
        let scope = &buf.lines[scope_start - 1..scope_end];
        let (runs, substitutions) = compute_sub_runs(scope, scope_start, &regex, spec.replacement);
        check_sub_outcome(buf, &spec, &runs, substitutions)?;

        let diff = render_sub_diff(&buf.lines, &runs);
        let mut inverses = Vec::new();
        let mut changed = 0usize;
        let mut changed_bytes = 0usize;
        // Bottom-up order keeps each earlier run start valid for rebasing
        // and lets every run stay a separate history delta.
        for run in runs.iter().rev() {
            let run_len = run.new_lines.len();
            let removed_lines =
                buf.splice_lines(run.start, run_len, run.new_lines.clone(), actor, tx_id);
            changed += run_len;
            changed_bytes += lines_byte_len(&removed_lines);
            inverses.push(InverseSplice {
                path: rel.clone(),
                start: run.start,
                inserted_len: run_len,
                removed_lines,
            });
        }

        let first = runs.first().map_or(0, |run| run.start);
        let last = runs.last().map_or(0, SubRun::last_line);
        let header = format!(
            "{}@v{} sub {substitutions} matches on {changed} lines (first {first}, last {last})",
            rel.display(),
            buf.version
        );
        let labeled_diff = format!("--- a/{}\n+++ b/{}\n{diff}", rel.display(), rel.display());
        Ok(AppliedOpOutput {
            paths: vec![rel],
            added: changed,
            removed: changed,
            output_bytes_saved: changed_bytes
                .saturating_sub(spec.pattern.len() + spec.replacement.len()),
            substitutions,
            header,
            boundary_view: String::new(),
            diff: labeled_diff,
            inverses,
        })
    }
}

fn compile_sub_regex(spec: &SubSpec<'_>) -> Result<Regex, OpErr> {
    if spec.replacement.contains(['\n', '\r']) {
        let msg = "sub replacement must not contain a newline (sub keeps the line count)\n";
        return Err((3, msg.to_string(), None));
    }
    let regex = Regex::new(spec.pattern).map_err(|err| {
        let msg = format!("invalid regex '{}': {err}\n", spec.pattern);
        (3, msg, None)
    })?;
    if let Some(reference) = undefined_reference(&regex, spec.replacement) {
        let msg = format!(
            "sub replacement uses a group that the pattern does not define: '{reference}' ({})\n",
            reference_help(&reference)
        );
        return Err((3, msg, None));
    }
    Ok(regex)
}

/// The first `$name` or `${name}` of `replacement` that `regex` does not
/// define. The regex crate expands a missing group to nothing, so `sub`
/// rejects it. The scan follows `find_cap_ref` in regex-automata
/// `util/interpolate.rs`: `$$` is one dollar sign, an unbraced name is the
/// longest run of `[0-9A-Za-z_]`, and a `$` with no valid name is plain text.
pub(crate) fn undefined_reference(regex: &Regex, replacement: &str) -> Option<String> {
    let mut at = 0;
    while at < replacement.len() {
        if replacement.as_bytes()[at] != b'$' {
            at += 1;
            continue;
        }
        let rest = &replacement[at + 1..];
        let (name, used) = if rest.starts_with('$') {
            at += 2;
            continue;
        } else if let Some(braced) = rest.strip_prefix('{') {
            let Some(close) = braced.find('}') else {
                at += 1;
                continue;
            };
            (&braced[..close], close + 3)
        } else {
            let length = rest
                .bytes()
                .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                .count();
            if length == 0 {
                at += 1;
                continue;
            }
            (&rest[..length], length + 1)
        };
        if !group_is_defined(regex, name) {
            return Some(replacement[at..at + used].to_string());
        }
        at += used;
    }
    None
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

/// What to write instead of a reference that the pattern does not define.
pub(crate) fn reference_help(reference: &str) -> String {
    let name = reference.trim_start_matches('$');
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits < name.len() && !reference.starts_with("${") {
        return format!(
            "write `${{{}}}{}` to end the group number, or `$$` for a literal dollar sign",
            &name[..digits],
            &name[digits..]
        );
    }
    "define the group in the pattern, or write `$$` for a literal dollar sign".to_string()
}

/// Return the 1-based inclusive scope of a `sub` op in current coordinates.
/// An empty buffer gives the empty scope `(1, 0)`.
fn sub_scope(buf: &Buffer, spec: &SubSpec<'_>) -> Result<(usize, usize), OpErr> {
    let Some(start) = spec.start else {
        if spec.end.is_some() {
            return Err((3, "sub end line needs a start line\n".to_string(), None));
        }
        return Ok((1, buf.lines.len()));
    };
    let end = spec.end.unwrap_or(start);
    let (rebased_start, rebased_end, _) = buf
        .rebase_span(spec.version, start, end)
        .map_err(|conflict| format_conflict(&buf.rel_path, conflict))?;
    Ok((rebased_start, rebased_end))
}

/// Substitute on each line of `scope`, whose first line has the 1-based
/// number `scope_start`. Return the changed runs and the match count.
fn compute_sub_runs(
    scope: &[String],
    scope_start: usize,
    regex: &Regex,
    replacement: &str,
) -> (Vec<SubRun>, usize) {
    let mut runs: Vec<SubRun> = Vec::new();
    let mut substitutions = 0usize;
    for (offset, line) in scope.iter().enumerate() {
        let count = regex.find_iter(line).count();
        if count == 0 {
            continue;
        }
        substitutions += count;
        let replaced = regex.replace_all(line, replacement);
        if replaced == line.as_str() {
            continue;
        }
        push_changed_line(&mut runs, scope_start + offset, replaced.into_owned());
    }
    (runs, substitutions)
}

/// Add a changed line to `runs`. A line that follows the last run joins it.
/// This is the one place that merges lines, for `batch` and for `exec`.
pub(crate) fn push_changed_line(runs: &mut Vec<SubRun>, line_number: usize, line: String) {
    match runs.last_mut() {
        Some(run) if run.last_line() + 1 == line_number => run.new_lines.push(line),
        _ => runs.push(SubRun {
            start: line_number,
            new_lines: vec![line],
        }),
    }
}

fn check_sub_outcome(
    buf: &Buffer,
    spec: &SubSpec<'_>,
    runs: &[SubRun],
    substitutions: usize,
) -> Result<(), OpErr> {
    let target = format!("{}@v{}", buf.rel_path.display(), buf.version);
    let pattern = spec.pattern;
    let msg = if substitutions == 0 {
        format!("NO MATCH {target}: sub pattern '{pattern}' matches 0 lines\n")
    } else if let Some(expected) = spec.expect
        && expected != substitutions
    {
        format!(
            "MISMATCH {target}: sub expected {expected} substitutions of '{pattern}', found {substitutions}\n"
        )
    } else if runs.is_empty() {
        format!(
            "NO CHANGE {target}: sub found {substitutions} matches of '{pattern}' but the replacement changes 0 lines\n"
        )
    } else {
        return Ok(());
    };
    Err((2, msg, Some(buf.rel_path.display().to_string())))
}

/// Render unified hunks for same-length line replacements. Runs closer
/// than twice the context share one hunk, so hunks never overlap.
fn render_sub_diff(old_lines: &[String], runs: &[SubRun]) -> String {
    let mut out = String::new();
    let mut idx = 0;
    while idx < runs.len() {
        let mut last = idx;
        while last + 1 < runs.len()
            && runs[last + 1].start - runs[last].last_line() <= 2 * SUB_DIFF_CONTEXT + 1
        {
            last += 1;
        }
        let hunk_start = runs[idx].start.saturating_sub(SUB_DIFF_CONTEXT).max(1);
        let hunk_end = (runs[last].last_line() + SUB_DIFF_CONTEXT).min(old_lines.len());
        let hunk_len = hunk_end - hunk_start + 1;
        let _ = writeln!(
            out,
            "@@ -{hunk_start},{hunk_len} +{hunk_start},{hunk_len} @@"
        );
        let mut cursor = hunk_start;
        for run in &runs[idx..=last] {
            push_diff_lines(&mut out, ' ', &old_lines[cursor - 1..run.start - 1]);
            push_diff_lines(&mut out, '-', &old_lines[run.start - 1..run.last_line()]);
            push_diff_lines(&mut out, '+', &run.new_lines);
            cursor = run.last_line() + 1;
        }
        push_diff_lines(&mut out, ' ', &old_lines[cursor - 1..hunk_end]);
        idx = last + 1;
    }
    out
}

fn push_diff_lines(out: &mut String, sign: char, lines: &[String]) {
    for line in lines {
        out.push(sign);
        out.push_str(line);
        out.push('\n');
    }
}
