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
