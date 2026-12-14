//! Indent alignment of the new lines of a `replace`.
//!
//! A writer often drops the base indent of the file from the new lines.
//! The first target line gives the indent that the new lines must have.

/// New lines that tx shifted to the indent of the target.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Aligned {
    pub lines: Vec<String>,
    /// Lines that tx shifted. Empty lines stay as they are and do not count.
    pub shifted: usize,
    /// The indent of the target line, in words.
    pub indent: String,
}

impl Aligned {
    /// The note for the reply, for the target line `number`.
    pub(crate) fn note(&self, number: usize) -> String {
        let lines = count_label(self.shifted, "new line");
        format!(
            "tx aligned {lines} to the indent of line {number}: {}",
            self.indent
        )
    }
}

pub(crate) fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn is_empty(line: &str) -> bool {
    line.trim().is_empty()
}

fn count_label(count: usize, word: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {word}{plural}")
}

/// An indent in words: `8 spaces`, `2 tabs`, or `no indent`.
pub(crate) fn describe_indent(indent: &str) -> String {
    let length = indent.chars().count();
    if length == 0 {
        "no indent".to_string()
    } else if indent.chars().all(|letter| letter == ' ') {
        count_label(length, "space")
    } else if indent.chars().all(|letter| letter == '\t') {
        count_label(length, "tab")
    } else {
        format!("{length} characters of mixed whitespace")
    }
}

/// Give `lines` the indent of `target_line`. The result is `Ok(None)` when
/// nothing changes, and `Err(reason)` when tx cannot shift the lines.
///
/// The first line that is not empty sets the shift of all lines. A line
/// of only whitespace counts as empty, and tx never changes it.
pub(crate) fn align(target_line: &str, lines: &[String]) -> Result<Option<Aligned>, String> {
    if is_empty(target_line) {
        return Ok(None);
    }
    let Some(first_line) = lines.iter().find(|line| !is_empty(line)) else {
        return Ok(None);
    };
    let target = indent_of(target_line);
    let first = indent_of(first_line);
    if first == target {
        return Ok(None);
    }
    let mut aligned = Aligned {
        lines: Vec::with_capacity(lines.len()),
        shifted: 0,
        indent: describe_indent(target),
    };
    let add = target.strip_prefix(first);
    let remove = first.strip_prefix(target);
    if add.is_none() && remove.is_none() {
        let refused = format!(
            "the first new line has {} and the target line has {}",
            describe_indent(first),
            describe_indent(target)
        );
        let Some(inner) = strip_margin(target.contains('\t'), lines) else {
            return Err(refused);
        };
        return match align(target_line, &inner) {
            Ok(Some(done)) => Ok(Some(done)),
            Ok(None) => Ok(Some(Aligned {
                shifted: inner.iter().filter(|line| !is_empty(line)).count(),
                lines: inner,
                indent: describe_indent(target),
            })),
            Err(_) => Err(refused),
        };
    }
    for (index, line) in lines.iter().enumerate() {
        if is_empty(line) {
            aligned.lines.push(line.clone());
            continue;
        }
        aligned.shifted += 1;
        if let Some(missing) = add {
            aligned.lines.push(format!("{missing}{line}"));
            continue;
        }
        let extra = remove.unwrap_or_default();
        let Some(rest) = line.strip_prefix(extra) else {
            return Err(format!(
                "new line {} does not start with {}, which tx would remove",
                index + 1,
                describe_indent(extra)
            ));
        };
        aligned.lines.push(rest.to_string());
    }
    Ok(Some(aligned))
}

/// The new lines without the spaces that a writer put before every one of
/// them in a file indented with tabs: a slip into the block margin. `None`
/// when the lines share no spaces, or when a line still starts with a space
/// after them, since that space may stand for a tab or not.
pub(crate) fn strip_margin(tabbed: bool, lines: &[String]) -> Option<Vec<String>> {
    let spaces = lines
        .iter()
        .filter(|line| !is_empty(line))
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()?;
    if spaces == 0 || !tabbed {
        return None;
    }
    let margin = " ".repeat(spaces);
    let inner: Vec<String> = lines
        .iter()
        .map(|line| {
            line.strip_prefix(margin.as_str())
                .unwrap_or(line)
                .to_string()
        })
        .collect();
    if inner
        .iter()
        .any(|line| !is_empty(line) && line.starts_with(' '))
    {
        return None;
    }
    Some(inner)
}

#[cfg(test)]
#[path = "align_tests.rs"]
mod tests;
