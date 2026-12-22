use std::ffi::OsStr;
use std::path::Path;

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

/// `select_block` for the file at `path`. A backtick holds a string over lines only
/// in some languages. In other files it must not hide the lines below.
pub fn select_block_in(
    path: &Path,
    lines: &[String],
    line_1based: usize,
    kind: BlockKind,
) -> Result<(usize, usize), String> {
    let templates = path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        let known = [
            "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte", "go",
        ];
        known.contains(&ext)
    });
    if templates {
        return select_block(lines, line_1based, kind);
    }
    let plain: Vec<String> = lines.iter().map(|line| line.replace('`', " ")).collect();
    select_block(&plain, line_1based, kind)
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

fn is_rust_lifetime_or_label(chars: &[char], start: usize) -> bool {
    let mut back = start;
    while back > 0 && chars[back - 1].is_whitespace() {
        back -= 1;
    }
    if back > 0 && matches!(chars[back - 1], '<' | '&') {
        return true;
    }

    let Some(&first) = chars.get(start + 1) else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    let mut scan = start + 2;
    while scan < chars.len() && (chars[scan].is_ascii_alphanumeric() || chars[scan] == '_') {
        scan += 1;
    }
    match chars.get(scan) {
        Some('>') => true,
        // A label has space after its colon. `'http://` opens a string.
        Some(':') => chars.get(scan + 1).is_none_or(|next| next.is_whitespace()),
        _ => false,
    }
}

fn skip_single_quoted(chars: &[char], start: usize) -> Option<usize> {
    if let Some(next_pos) = skip_char_literal(chars, start) {
        return Some(next_pos);
    }
    if is_rust_lifetime_or_label(chars, start) {
        return None;
    }
    let mut scan = start + 1;
    while scan < chars.len() {
        if chars[scan] == '\\' {
            scan += 2;
            continue;
        }
        if chars[scan] == '\'' {
            return Some(scan + 1);
        }
        scan += 1;
    }
    None
}

// shortcut: a "#word" with no space after code is not a comment; allow it if a language needs it.
fn is_hash_comment(chars: &[char], pos: usize) -> bool {
    let preceded_by_boundary = pos == 0 || chars[pos - 1].is_whitespace();
    if !preceded_by_boundary {
        return false;
    }
    let starts_line = chars[..pos].iter().all(|ch| ch.is_whitespace());
    match chars.get(pos + 1) {
        Some('[' | '!') => false,
        Some(next) => starts_line || next.is_whitespace(),
        None => true,
    }
}

#[derive(Clone, Copy)]
enum Quote {
    Escaped,
    /// `r"..."`: Rust takes a backslash as text, Python still escapes the quote.
    BareRaw,
    /// `r#"..."#` with this many hashes.
    Raw(usize),
    /// A template literal, which can hold several lines.
    Template,
}

/// What the backtick at `pos` does: the next position, and the quote that it
/// opens. A pair on one line is skipped. A lone backtick opens a template
/// literal only where an expression can start, so one in a comment, a regex,
/// or a Lisp quasiquote does not hide the lines below.
// shortcut: this is a guess from one line, parse per language if it misses.
fn backtick_step(chars: &[char], pos: usize) -> (usize, Option<Quote>) {
    let rest = &chars[pos + 1..];
    let mut scan = 0;
    while scan < rest.len() && rest[scan] != '`' {
        scan += if rest[scan] == '\\' { 2 } else { 1 };
    }
    // A Go raw string can end in a backslash, so an escaped partner counts too.
    let partner = if scan < rest.len() {
        Some(scan)
    } else {
        rest.iter().position(|&ch| ch == '`')
    };
    if let Some(end) = partner {
        return (pos + end + 2, None);
    }
    // `(`, `)` or `]` next is a quasiquote or a regex such as `/(`)/`.
    let opens = !matches!(rest.first(), Some('(' | ')' | ']')) && template_can_start(&chars[..pos]);
    (pos + 1, opens.then_some(Quote::Template))
}

fn template_can_start(before: &[char]) -> bool {
    let Some(end) = before.iter().rposition(|ch| !ch.is_whitespace()) else {
        return true;
    };
    let last = before[end];
    // A name right before the backtick tags the template.
    let tag = end + 1 == before.len() && (last.is_alphanumeric() || last == '_');
    tag || "=(:,[{+?&|>".contains(last) || before[..=end].ends_with(&['r', 'e', 't', 'u', 'r', 'n'])
}

/// The kind of string that the `"` at `pos` opens.
fn open_quote(chars: &[char], pos: usize) -> Quote {
    let hashes = chars[..pos]
        .iter()
        .rev()
        .take_while(|&&ch| ch == '#')
        .count();
    let mut before = chars[..pos - hashes].iter().rev();
    let raw = before.next() == Some(&'r');
    let prefix = before.next().filter(|&&ch| ch != 'b' && ch != 'c');
    if !raw || prefix.is_some_and(|&ch| ch.is_alphanumeric() || ch == '_') {
        Quote::Escaped
    } else if hashes == 0 {
        Quote::BareRaw
    } else {
        Quote::Raw(hashes)
    }
}

/// One step inside a string: the next position, and true when it closed.
fn quote_step(chars: &[char], pos: usize, quote: Quote) -> (usize, bool) {
    match (chars[pos], quote) {
        ('\\', Quote::Template | Quote::Escaped) => (pos + 2, false),
        (ch, Quote::Template) => (pos + 1, ch == '`'),
        ('\\', Quote::BareRaw) => {
            // `r"C:\"` ends here when what follows cannot go on a string.
            let ends = chars.get(pos + 1) == Some(&'"')
                // A later quote means that this one is inside the string.
                && !chars.iter().skip(pos + 2).any(|&ch| ch == '"')
                && chars.get(pos + 2).is_none_or(|next| ";,)".contains(*next));
            (pos + if ends { 1 } else { 2 }, false)
        }
        ('"', Quote::Raw(hashes)) => {
            let tail = chars.iter().skip(pos + 1).take(hashes);
            let closed = tail.filter(|&&ch| ch == '#').count() == hashes;
            (pos + 1, closed)
        }
        ('"', _) => (pos + 1, true),
        _ => (pos + 1, false),
    }
}

fn select_delim_block(
    lines: &[String],
    start_idx: usize,
    open: char,
    close: char,
) -> Result<(usize, usize), String> {
    let mut depth: usize = 0;
    let mut found_open = false;
    let mut in_block_comment = false;
    let mut quoted: Option<Quote> = None;

    for (line_idx, line) in lines.iter().enumerate().skip(start_idx) {
        let chars: Vec<char> = line.chars().collect();
        let mut pos = 0;
        while pos < chars.len() {
            let ch = chars[pos];
            if in_block_comment {
                if ch == '*' && chars.get(pos + 1) == Some(&'/') {
                    in_block_comment = false;
                    pos += 1;
                }
                pos += 1;
                continue;
            }
            if let Some(quote) = quoted {
                let (next, closed) = quote_step(&chars, pos, quote);
                quoted = (!closed).then_some(quote);
                pos = next;
                continue;
            }
            if ch == '/' && chars.get(pos + 1) == Some(&'/') {
                break;
            }
            if ch == '/' && chars.get(pos + 1) == Some(&'*') {
                in_block_comment = true;
                pos += 2;
                continue;
            }
            if ch == '#' && is_hash_comment(&chars, pos) {
                break;
            }
            if ch == '"' {
                quoted = Some(open_quote(&chars, pos));
                pos += 1;
                continue;
            }
            if ch == '`' {
                (pos, quoted) = backtick_step(&chars, pos);
                continue;
            }
            if ch == '\'' {
                pos = skip_single_quoted(&chars, pos).unwrap_or(pos + 1);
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
    fn brace_block_reads_urls_and_raw_strings_as_text() {
        let end = |rows: &[&str]| {
            let lines: Vec<String> = rows.iter().map(ToString::to_string).collect();
            select_block(&lines, 1, BlockKind::Brace).unwrap().1
        };
        assert_eq!(
            end(&["function a() {", "  get('http://x', () => {", "  });", "}"]),
            4
        );
        assert_eq!(
            end(&["function a() {", "  get(`http://x/{`, {", "  });", "}"]),
            4
        );
        assert_eq!(
            end(&["fn a() {", "    let p = r\"\\\";", "}", "fn b() {}"]),
            3
        );
        assert_eq!(end(&["fn a() {", "    let p = r#\"\" } \"#;", "}"]), 3);
        assert_eq!(end(&["def a(): x = {", "    r\"\\\"}\"", "}"]), 3);
    }

    #[test]
    fn blocks_carry_a_template_literal_over_lines() {
        let end = |rows: &[&str], kind| {
            let lines: Vec<String> = rows.iter().map(ToString::to_string).collect();
            select_block(&lines, 1, kind).unwrap().1
        };
        let template = [
            "function a() {",
            "  const s = `",
            "  hello`; if (x) { y(`z`);",
            "  }",
            "}",
        ];
        assert_eq!(end(&template, BlockKind::Brace), 5);
        let lisp = ["(defmacro a ()", "  `(x))", "(defmacro b ()", "  `(y))"];
        assert_eq!(end(&lisp, BlockKind::Paren), 2);
    }

    #[test]
    fn a_backtick_opens_a_string_only_where_the_language_has_one() {
        let end = |path, rows: &[&str], kind| {
            let lines: Vec<String> = rows.iter().map(ToString::to_string).collect();
            select_block_in(Path::new(path), &lines, 1, kind).unwrap().1
        };
        let elisp = [
            "(defun a ()",
            "  ;; Like this, `car'.",
            "  (car x))",
            "(defun c ()",
            "  ;; And this, `cdr'.",
            "  (cdr x))",
        ];
        assert_eq!(end("f.el", &elisp, BlockKind::Paren), 3);
        let regex = [
            "function a(s) {",
            "  s.replace(/(`)/g, x);",
            "}",
            "// `",
            "}",
        ];
        assert_eq!(end("f.js", &regex, BlockKind::Brace), 3);
        let template = ["function a() {", "  s = `", "}", "`;", "}"];
        assert_eq!(end("f.ts", &template, BlockKind::Brace), 5);
    }

    #[test]
    fn a_lone_backtick_or_a_quoted_raw_string_keeps_the_block_small() {
        let end = |rows: &[&str], kind| {
            let lines: Vec<String> = rows.iter().map(ToString::to_string).collect();
            select_block(&lines, 1, kind).unwrap().1
        };
        let elisp = [
            "(defun a ()",
            "  ;; see `car for details.",
            "  (car x))",
            "(defun c ()",
            "  ;; see `cdr'",
            "  (cdr x))",
        ];
        assert_eq!(end(&elisp, BlockKind::Paren), 3);
        let regex = ["function a() {", "  s.replace(/`/g, x);", "}", "// `", "}"];
        assert_eq!(end(&regex, BlockKind::Brace), 3);
        let go = ["func a() {", "  split(p, `\\`)", "}", "x := `y`"];
        assert_eq!(end(&go, BlockKind::Brace), 3);
        let python = [
            "A = {",
            "    r\"[\\\",]\"),",
            "}",
            "def keep():",
            "    return \"}\"",
        ];
        assert_eq!(end(&python, BlockKind::Brace), 3);
    }

    #[test]
    fn brace_block_ignores_block_comments() {
        let to_lines =
            |rows: &[&str]| -> Vec<String> { rows.iter().map(ToString::to_string).collect() };
        let one = to_lines(&[
            "fn f() {",
            "    /* closes } here */",
            "    x();",
            "}",
            "fn g() {}",
        ]);
        assert_eq!(select_block(&one, 1, BlockKind::Brace).unwrap(), (1, 4));
        let many = to_lines(&["fn f() {", "    /* a } \\", "       b } */ x();", "}"]);
        assert_eq!(select_block(&many, 1, BlockKind::Brace).unwrap(), (1, 4));
        let inline = to_lines(&["fn f() { /* } */ g(); }", "fn h() {}"]);
        assert_eq!(select_block(&inline, 1, BlockKind::Brace).unwrap(), (1, 1));
        let in_string = to_lines(&["fn f() {", "    let s = \"/*\";", "}", "fn g() {}"]);
        assert_eq!(
            select_block(&in_string, 1, BlockKind::Brace).unwrap(),
            (1, 3)
        );
        let after_line = to_lines(&["fn f() {", "    x(); // /*", "}", "fn g() {}"]);
        assert_eq!(
            select_block(&after_line, 1, BlockKind::Brace).unwrap(),
            (1, 3)
        );
        let after_hash = to_lines(&["x = {", "    # /*", "}", "y = {}"]);
        assert_eq!(
            select_block(&after_hash, 1, BlockKind::Brace).unwrap(),
            (1, 3)
        );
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

    #[test]
    fn brace_block_ignores_single_quoted_strings() {
        let lines: Vec<String> = vec![
            "function demo() {",
            "    const text = 'hello } world';",
            "    const escaped = 'don\\'t } break';",
            "    return text;",
            "}",
            "function after() {}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(select_block(&lines, 1, BlockKind::Brace).unwrap(), (1, 5));
    }

    #[test]
    fn delim_block_ignores_hash_line_comments() {
        let bracket_lines: Vec<String> = vec![
            "items = [",
            "    1, # ]",
            "    # ] at indent",
            "]",
            "after = []",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            select_block(&bracket_lines, 1, BlockKind::Bracket).unwrap(),
            (1, 4)
        );

        let brace_lines: Vec<String> =
            vec!["config = {", "    'key': 'val', # }", "# } at col 0", "}"]
                .into_iter()
                .map(String::from)
                .collect();
        assert_eq!(
            select_block(&brace_lines, 1, BlockKind::Brace).unwrap(),
            (1, 4)
        );
    }

    #[test]
    fn brace_block_keeps_hash_that_is_not_a_comment() {
        let to_lines =
            |rows: &[&str]| -> Vec<String> { rows.iter().map(ToString::to_string).collect() };
        let css = to_lines(&["@media print {", ".a { color: #fff }", "}"]);
        assert_eq!(select_block(&css, 2, BlockKind::Brace).unwrap(), (2, 2));
        let one = to_lines(&[".a { color: #fff }"]);
        assert_eq!(select_block(&one, 1, BlockKind::Brace).unwrap(), (1, 1));
        let first = to_lines(&["x = {", "    #comment }", "}"]);
        assert_eq!(select_block(&first, 1, BlockKind::Brace).unwrap(), (1, 3));
    }

    #[test]
    fn brace_block_preserves_rust_lifetimes_labels_attributes_and_raw_strings() {
        let lifetime_lines: Vec<String> = vec![
            "fn pick<'a, 'b>(left: &'a str, right: &'b str) -> &'b str {",
            "    'outer: loop {",
            "        if left.is_empty() {",
            "            break 'outer right;",
            "        }",
            "        break 'outer right;",
            "    }",
            "}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            select_block(&lifetime_lines, 1, BlockKind::Brace).unwrap(),
            (1, 8)
        );

        let attr_and_raw_lines: Vec<String> = vec![
            "#[cfg(test)]",
            "mod inner {",
            "    #![allow(unused)]",
            "    const JSON: &str = r#\"{\"ops\":[]}\"#;",
            "    const VAL: usize = 1;",
            "}",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            select_block(&attr_and_raw_lines, 2, BlockKind::Brace).unwrap(),
            (2, 6)
        );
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
