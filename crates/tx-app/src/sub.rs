use regex::Regex;

/// One maximal run of consecutive lines that a `sub` statement changes.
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

/// A replacement that the regex crate expands as the writer meant it.
pub(crate) struct Template {
    pub(crate) text: String,
    /// One note for each reference that tx read in another way than the
    /// regex crate does.
    pub(crate) notes: Vec<String>,
}

/// Read the `with` of a `sub` as a regex replacement template. The scan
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
pub(crate) fn push_changed_line(runs: &mut Vec<SubRun>, line_number: usize, line: String) {
    match runs.last_mut() {
        Some(run) if run.last_line() + 1 == line_number => run.new_lines.push(line),
        _ => runs.push(SubRun {
            start: line_number,
            new_lines: vec![line],
        }),
    }
}

#[cfg(test)]
#[path = "sub_tests.rs"]
mod tests;
