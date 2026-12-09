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

fn skip_char_literal(chars: &[char], start: usize) -> Option<usize> {
    let next_ch = *chars.get(start + 1)?;
    if next_ch == '\\' {
        let limit = (start + 14).min(chars.len());
        let mut scan = start + 3;
        while scan < limit {
            if chars[scan] == '\'' {
                return Some(scan + 1);
            }
            scan += 1;
        }
        return None;
    }
    if next_ch != '\'' && chars.get(start + 2) == Some(&'\'') {
        return Some(start + 3);
    }
    None
}

fn select_delim_block(
    lines: &[String],
    start_idx: usize,
    open: char,
    close: char,
) -> Result<(usize, usize), String> {
    let mut depth: usize = 0;
    let mut found_open = false;
    let mut in_double = false;

    for (line_idx, line) in lines.iter().enumerate().skip(start_idx) {
        let chars: Vec<char> = line.chars().collect();
        let mut pos = 0;
        while pos < chars.len() {
            let ch = chars[pos];
            if in_double {
                if ch == '\\' {
                    pos += 2;
                    continue;
                }
                if ch == '"' {
                    in_double = false;
                }
                pos += 1;
                continue;
            }
            if ch == '/' && chars.get(pos + 1) == Some(&'/') {
                break;
            }
            if ch == '"' {
                in_double = true;
                pos += 1;
                continue;
            }
            if ch == '\'' {
                pos = skip_char_literal(&chars, pos).unwrap_or(pos + 1);
                continue;
            }
            if ch == open {
                depth += 1;
                found_open = true;
            } else if ch == close && found_open {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Ok((start_idx + 1, line_idx + 1));
                }
            }
            pos += 1;
        }
        if line_idx == start_idx && !found_open {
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
    let mut start = idx;
    while start > 0 && !is_blank(&lines[start - 1]) {
        start -= 1;
    }
    let mut end = idx;
    while end + 1 < lines.len() && !is_blank(&lines[end + 1]) {
        end += 1;
    }
    Ok((start + 1, end + 1))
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
        assert_eq!(select_block(&lines, 3, BlockKind::Para).unwrap(), (2, 4));
    }

    #[test]
    fn para_block_rejects_blank_line() {
        let lines: Vec<String> = vec![String::new(), "a".into()];
        assert!(select_block(&lines, 1, BlockKind::Para).is_err());
    }

    #[test]
    fn brace_block_handles_rust_lifetimes_and_char_literals() {
        let lines: Vec<String> = vec![
            "struct TargetSpec<'a> {",
            "    name: &'a str,",
            "    closing: char, // '}'",
            "    brace: char,",
            "}",
            "fn after<'static>() {}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Brace).unwrap(), (1, 5));

        let char_lines: Vec<String> = vec![
            "fn demo<'a>(input: &'a str) -> char {",
            "    let close = '}';",
            "    let quote = '\\'';",
            "    close",
            "}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            select_block(&char_lines, 1, BlockKind::Brace).unwrap(),
            (1, 5)
        );
    }

    #[test]
    fn brace_block_ignores_line_comments() {
        let lines: Vec<String> = vec![
            "fn commented() {",
            "    // } not a real close",
            "    let url = \"https://example.com/{\";",
            "    let val = 1; // }",
            "}",
            "fn next() {}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Brace).unwrap(), (1, 5));
    }

    #[test]
    fn bracket_block_matches_nested_brackets() {
        let lines: Vec<String> = vec![
            "let items = [",
            "    [1, 2],",
            "    [3, 4], // ]",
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
            "    \"(\", // )",
            ");",
            "let after = ();",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Paren).unwrap(), (1, 4));
    }
}
