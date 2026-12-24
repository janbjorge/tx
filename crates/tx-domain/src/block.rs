use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockKind {
    Indent,
    Brace,
    Bracket,
    Paren,
    Para,
}

impl BlockKind {
    pub fn parse_spec(spec: &str) -> Result<(Self, usize), String> {
        let (kind_str, line_str) = spec.split_once(':').ok_or_else(|| {
            format!(
                "invalid block spec '{spec}', expected <indent|brace|bracket|paren|para>:<line>"
            )
        })?;
        let kind = match kind_str {
            "indent" => Self::Indent,
            "brace" => Self::Brace,
            "bracket" => Self::Bracket,
            "paren" => Self::Paren,
            "para" => Self::Para,
            _ => {
                return Err(format!(
                    "unknown block kind '{kind_str}', expected indent|brace|bracket|paren|para"
                ));
            }
        };
        let line: usize = line_str
            .parse()
            .map_err(|_| format!("invalid line number '{line_str}' in block spec '{spec}'"))?;
        if line == 0 {
            return Err("line numbers are 1-based".to_string());
        }
        Ok((kind, line))
    }
}

fn indent_width(line: &str) -> usize {
    let mut width = 0;
    for ch in line.chars() {
        match ch {
            ' ' => width += 1,
            '\t' => width += 4,
            _ => break,
        }
    }
    width
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Select a 1-based inclusive `(start, end)` line range using universal zero-AST rules.
pub fn select_block(
    lines: &[String],
    line_1based: usize,
    kind: BlockKind,
) -> Result<(usize, usize), String> {
    if line_1based == 0 || line_1based > lines.len() {
        return Err(format!(
            "line {line_1based} out of bounds (file has {} lines)",
            lines.len()
        ));
    }

    let idx = line_1based - 1;
    match kind {
        BlockKind::Indent => select_indent_block(lines, idx),
        BlockKind::Brace => select_delim_block(lines, idx, '{', '}'),
        BlockKind::Bracket => select_delim_block(lines, idx, '[', ']'),
        BlockKind::Paren => select_delim_block(lines, idx, '(', ')'),
        BlockKind::Para => select_para_block(lines, idx),
    }
}

fn select_indent_block(lines: &[String], start_idx: usize) -> Result<(usize, usize), String> {
    if is_blank(&lines[start_idx]) {
        return Err(format!(
            "line {} is blank; cannot anchor indent block",
            start_idx + 1
        ));
    }
    let base_indent = indent_width(&lines[start_idx]);
    let mut end_idx = start_idx;
    let mut idx = start_idx + 1;
    while idx < lines.len() {
        if is_blank(&lines[idx]) {
            idx += 1;
            continue;
        }
        if indent_width(&lines[idx]) > base_indent {
            end_idx = idx;
            idx += 1;
        } else {
            break;
        }
    }
    Ok((start_idx + 1, end_idx + 1))
}

/// Count `open` and `close` from the line at `start_idx` down. Text in double
/// quotes does not count, up to the end of its line.
// shortcut: a delimiter in a comment counts too, read a line range if that misleads.
fn select_delim_block(
    lines: &[String],
    start_idx: usize,
    open: char,
    close: char,
) -> Result<(usize, usize), String> {
    let mut depth = 0;
    for (line_idx, line) in lines.iter().enumerate().skip(start_idx) {
        let mut in_string = false;
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            if ch == '"' {
                in_string = !in_string;
            } else if in_string {
                if ch == '\\' {
                    chars.next();
                }
            } else if ch == open {
                depth += 1;
            } else if ch == close && depth > 0 {
                depth -= 1;
                if depth == 0 {
                    return Ok((start_idx + 1, line_idx + 1));
                }
            }
        }
        if depth == 0 {
            return Err(format!(
                "no opening '{open}' found on line {}",
                start_idx + 1
            ));
        }
    }
    Err(format!(
        "unclosed '{open}' starting at line {}",
        start_idx + 1
    ))
}

fn select_para_block(lines: &[String], idx: usize) -> Result<(usize, usize), String> {
    if is_blank(&lines[idx]) {
        return Err(format!(
            "line {} is blank; cannot anchor paragraph",
            idx + 1
        ));
    }
    let mut end = idx;
    while end + 1 < lines.len() && !is_blank(&lines[end + 1]) {
        end += 1;
    }
    Ok((idx + 1, end + 1))
}

/// One entry of an outline: a line to show, or a closed fold of deeper lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineEntry {
    /// A 1-based line at the top level of the outline.
    Line(usize),
    /// The 1-based lines `start..=end`, all deeper than the top level.
    Fold { start: usize, end: usize },
}

/// The outline of the 1-based lines `start..=end`, as closed vim indent
/// folds: each line at the indent of the shallowest line shows, and each run
/// of deeper lines becomes one fold. Blank lines and lines of closing
/// delimiters only, such as `}` or `);`, are left out.
#[must_use]
pub fn outline_entries(lines: &[String], start: usize, end: usize) -> Vec<OutlineEntry> {
    let mut kept = Vec::new();
    for number in start..=end.min(lines.len()) {
        let line = &lines[number - 1];
        if !is_blank(line) && !is_closer_only(line) {
            kept.push(number);
        }
    }
    let Some(top) = kept
        .iter()
        .map(|&number| indent_width(&lines[number - 1]))
        .min()
    else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for number in kept {
        if indent_width(&lines[number - 1]) == top {
            entries.push(OutlineEntry::Line(number));
        } else if let Some(OutlineEntry::Fold { end, .. }) = entries.last_mut() {
            *end = number;
        } else {
            entries.push(OutlineEntry::Fold {
                start: number,
                end: number,
            });
        }
    }
    entries
}

/// Open the fold at the 1-based `line`, like vim `zo`: the indent block that
/// starts there, as `(start, end, entries)`. The entries are the line itself
/// and then the outline of the lines below it.
pub fn outline_block(
    lines: &[String],
    line: usize,
) -> Result<(usize, usize, Vec<OutlineEntry>), String> {
    let (start, end) = select_block(lines, line, BlockKind::Indent)?;
    let mut entries = vec![OutlineEntry::Line(start)];
    entries.extend(outline_entries(lines, start + 1, end));
    Ok((start, end, entries))
}

fn is_closer_only(line: &str) -> bool {
    line.trim()
        .trim_end_matches([';', ','])
        .chars()
        .all(|ch| matches!(ch, '}' | ']' | ')'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_block_python_fn() {
        let lines: Vec<String> = vec![
            "def foo():",
            "    x = 1",
            "",
            "    return x",
            "",
            "def bar():",
            "    pass",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Indent).unwrap(), (1, 4));
    }

    #[test]
    fn brace_block_rust_fn_with_strings() {
        let lines: Vec<String> = vec![
            "fn main() {",
            "    let s = \"}\";",
            "    if true {",
            "        println!(\"{}\", s);",
            "    }",
            "}",
            "fn next() {}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Brace).unwrap(), (1, 6));
    }

    #[test]
    fn brace_block_rejects_missing_open() {
        let lines: Vec<String> = vec!["let x = 1;".into()];
        assert!(select_block(&lines, 1, BlockKind::Brace).is_err());
    }

    #[test]
    fn para_block_selects_contiguous() {
        let lines: Vec<String> = vec!["", "a", "b", "c", "", "d"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(select_block(&lines, 3, BlockKind::Para).unwrap(), (3, 4));
    }

    #[test]
    fn para_block_rejects_blank_line() {
        let lines: Vec<String> = vec![String::new(), "a".into()];
        assert!(select_block(&lines, 1, BlockKind::Para).is_err());
    }

    #[test]
    fn a_delimiter_in_a_comment_counts() {
        let lines: Vec<String> = vec!["fn f() {", "    // }", "    x();", "}"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Brace).unwrap(), (1, 2));
    }

    #[test]
    fn bracket_block_matches_nested_brackets() {
        let lines: Vec<String> = vec![
            "let items = [",
            "    [1, 2],",
            "    [3, 4],",
            "];",
            "let after = [];",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Bracket).unwrap(), (1, 4));
    }

    #[test]
    fn paren_block_matches_nested_parens() {
        let lines: Vec<String> = vec![
            "let res = compute(",
            "    (1 + 2),",
            "    \"(\",",
            ");",
            "let after = ();",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Paren).unwrap(), (1, 4));
    }

    #[test]
    fn indent_block_of_a_nested_method_stops_at_its_sibling() {
        let lines: Vec<String> = vec![
            "class A:",
            "    def m(self):",
            "        if x:",
            "            return None",
            "",
            "        return 1",
            "",
            "    def n(self):",
            "        return None",
            "",
            "def top():",
            "    return None",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 2, BlockKind::Indent).unwrap(), (2, 6));
    }

    #[test]
    fn indent_block_counts_a_tab_as_four_spaces() {
        let lines: Vec<String> = vec![
            "class A:",
            "\tdef m(self):",
            "\t\treturn 1",
            "    def n(self):",
            "        return 2",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 2, BlockKind::Indent).unwrap(), (2, 3));
    }

    #[test]
    fn indent_block_without_a_body_is_its_own_line() {
        let lines: Vec<String> = vec!["def f():", "    pass", "x = 1", ""]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(select_block(&lines, 3, BlockKind::Indent).unwrap(), (3, 3));
        assert_eq!(select_block(&lines, 1, BlockKind::Indent).unwrap(), (1, 2));
    }

    #[test]
    fn brace_block_rejects_an_unclosed_brace() {
        let lines: Vec<String> = vec!["fn f() {", "    x;"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            select_block(&lines, 1, BlockKind::Brace),
            Err("unclosed '{' starting at line 1".to_string())
        );
    }

    #[test]
    fn brace_block_skips_an_escaped_quote_in_a_string() {
        let lines: Vec<String> = vec!["fn f() {", "    let s = \"a\\\"}\";", "}", "fn g() {}"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Brace).unwrap(), (1, 3));
    }

    #[test]
    fn indent_block_at_every_depth_of_deep_nesting() {
        const DEPTH: usize = 30;
        let mut lines = Vec::new();
        let mut heads = Vec::new();
        for depth in 0..DEPTH {
            heads.push(lines.len() + 1);
            lines.push(format!("{}def f{depth}():", "    ".repeat(depth)));
        }
        lines.push(format!("{}pass", "    ".repeat(DEPTH)));
        let mut ends = vec![0; DEPTH];
        for depth in (0..DEPTH).rev() {
            lines.push(format!("{}y{depth} = 1", "    ".repeat(depth + 1)));
            ends[depth] = lines.len();
            lines.push(String::new());
        }
        lines.push("tail = 1".to_string());
        for (depth, (head, end)) in heads.iter().zip(&ends).enumerate() {
            assert_eq!(
                select_block(&lines, *head, BlockKind::Indent).unwrap(),
                (*head, *end),
                "depth {depth}"
            );
        }
    }

    #[test]
    fn brace_block_at_every_depth_of_deep_nesting() {
        const DEPTH: usize = 30;
        let mut lines = Vec::new();
        let mut heads = Vec::new();
        for depth in 0..DEPTH {
            heads.push(lines.len() + 1);
            lines.push(format!("{}fn f{depth}() {{", "    ".repeat(depth)));
        }
        lines.push(format!("{}x;", "    ".repeat(DEPTH)));
        let mut ends = vec![0; DEPTH];
        for depth in (0..DEPTH).rev() {
            lines.push(format!("{}if z {{ w(\"}}\"); }}", "    ".repeat(depth + 1)));
            lines.push(format!("{}}}", "    ".repeat(depth)));
            ends[depth] = lines.len();
        }
        lines.push("fn after() {}".to_string());
        for (depth, (head, end)) in heads.iter().zip(&ends).enumerate() {
            assert_eq!(
                select_block(&lines, *head, BlockKind::Brace).unwrap(),
                (*head, *end),
                "depth {depth}"
            );
        }
    }

    #[test]
    fn outline_folds_every_run_below_the_top_level() {
        let lines = rust_sample();
        assert_eq!(
            outline_entries(&lines, 1, lines.len()),
            vec![
                OutlineEntry::Line(1),
                OutlineEntry::Line(3),
                OutlineEntry::Fold { start: 4, end: 7 },
                OutlineEntry::Line(9),
                OutlineEntry::Fold { start: 10, end: 11 },
            ]
        );
        assert_eq!(outline_entries(&[], 1, 0), Vec::new());
    }

    #[test]
    fn outline_block_opens_one_fold() {
        let lines = rust_sample();
        assert_eq!(
            outline_block(&lines, 3).unwrap(),
            (
                3,
                7,
                vec![
                    OutlineEntry::Line(3),
                    OutlineEntry::Line(4),
                    OutlineEntry::Fold { start: 5, end: 5 },
                    OutlineEntry::Line(7),
                ]
            )
        );
        assert!(outline_block(&lines, 2).is_err());
    }

    fn rust_sample() -> Vec<String> {
        vec![
            "use std::fmt;",
            "",
            "impl Thing {",
            "    fn a(&self) {",
            "        let x = 1;",
            "    }",
            "    const N: u8 = 1;",
            "}",
            "fn b() {",
            "    if true {",
            "        b();",
            "    }",
            "}",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    }
}
