use crate::protocol::FileSummary;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub line: usize,
    pub label: String,
}

/// Parses unified diff hunk headers (`@@ -old +new @@ [context]`) into
/// 1-based line numbers and display labels.
pub fn parse_diff_hunks(diff: &str) -> Vec<DiffHunk> {
    let mut hunks = Vec::new();
    for raw_line in diff.lines() {
        if raw_line.starts_with("--- ") || raw_line.starts_with("+++ ") {
            continue;
        }
        let Some(hunk) = parse_hunk_header(raw_line) else {
            continue;
        };
        hunks.push(hunk);
    }
    hunks
}

fn parse_hunk_header(raw_line: &str) -> Option<DiffHunk> {
    let rest = raw_line.strip_prefix("@@ ")?;
    let (range_part, trailing) = rest.split_once(" @@")?;
    if !trailing.is_empty() && !trailing.starts_with([' ', '\t']) {
        return None;
    }

    let mut tokens = range_part.split_whitespace();
    let old_token = tokens.next()?;
    let new_token = tokens.next()?;
    if tokens.next().is_some() {
        return None;
    }

    parse_hunk_span(old_token, '-')?;
    let (parsed_line, _) = parse_hunk_span(new_token, '+')?;

    let line = parsed_line.max(1);
    let context = trailing.trim();
    let raw_label = if context.is_empty() {
        raw_line.trim()
    } else {
        context
    };
    let label = sanitize_single_line(raw_label);
    Some(DiffHunk { line, label })
}

/// Parse a hunk span token such as `-5,3` (prefix `-`) into its start line
/// and length. A span without a length has length 1.
pub fn parse_hunk_span(token: &str, prefix: char) -> Option<(usize, usize)> {
    let body = token.strip_prefix(prefix)?;
    let (start, len) = match body.split_once(',') {
        Some((start, len)) => (start, len),
        None => (body, "1"),
    };
    Some((parse_strict_usize(start)?, parse_strict_usize(len)?))
}

fn parse_strict_usize(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<usize>().ok()
}

fn sanitize_single_line(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\n' || character == '\r' {
            cleaned.push(' ');
        } else {
            cleaned.push(character);
        }
    }
    cleaned
}

/// Formats `tx diff --qf` quickfix lines: one entry per hunk, sorted by
/// path then 1-based line number. Returns an empty string when there are
/// no modified files.
pub fn format_diff_quickfix(files: &[FileSummary]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut sorted: Vec<&FileSummary> = files.iter().collect();
    sorted.sort_by(|left, right| left.path.cmp(&right.path));

    let mut out = String::new();
    for file in sorted {
        let path = sanitize_single_line(&file.path);
        let actors = format_actors(&file.actors);
        let mut hunks = parse_diff_hunks(&file.diff);
        if hunks.is_empty() {
            let _ = writeln!(
                out,
                "{}:1:1: [+{} -{}] ({}) modified",
                path, file.added, file.removed, actors
            );
            continue;
        }
        hunks.sort_by_key(|hunk| hunk.line);
        for hunk in hunks {
            let label = sanitize_single_line(&hunk.label);
            let _ = writeln!(
                out,
                "{}:{}:1: [+{} -{}] ({}) {}",
                path, hunk.line, file.added, file.removed, actors, label
            );
        }
    }
    out
}

/// Formats `tx status --qf` quickfix lines: one entry per modified file
/// at its first hunk line (or line 1), sorted by path. Returns an empty
/// string when there are no modified files.
pub fn format_status_quickfix(files: &[FileSummary]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let mut sorted: Vec<&FileSummary> = files.iter().collect();
    sorted.sort_by(|left, right| left.path.cmp(&right.path));

    let mut out = String::new();
    for file in sorted {
        let path = sanitize_single_line(&file.path);
        let hunks = parse_diff_hunks(&file.diff);
        let first_line = match hunks.first() {
            Some(hunk) => hunk.line,
            None => 1,
        };
        let actors = format_actors(&file.actors);
        let _ = writeln!(
            out,
            "{}:{}:1: +{} -{} ({} tx, {})",
            path, first_line, file.added, file.removed, file.tx_count, actors
        );
    }
    out
}

fn format_actors(actors: &[String]) -> String {
    if actors.is_empty() {
        return "-".to_string();
    }
    sanitize_single_line(&actors.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_file(path: &str, added: u64, removed: u64, diff: &str) -> FileSummary {
        FileSummary {
            path: path.to_string(),
            version: 2,
            added,
            removed,
            tx_count: 1,
            actors: vec!["alice".to_string()],
            churn: 1,
            diff: diff.to_string(),
        }
    }

    #[test]
    fn parses_multiple_hunks_and_context() {
        let diff = "\
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -2,3 +2,4 @@ fn alpha()
 line
@@ -20 +21,2 @@
 other
";
        let hunks = parse_diff_hunks(diff);
        assert_eq!(
            hunks,
            vec![
                DiffHunk {
                    line: 2,
                    label: "fn alpha()".to_string(),
                },
                DiffHunk {
                    line: 21,
                    label: "@@ -20 +21,2 @@".to_string(),
                },
            ]
        );
    }

    #[test]
    fn clamps_zero_line_deletion_hunk_to_line_one() {
        let diff = "\
--- a/src/empty.rs
+++ b/src/empty.rs
@@ -1,3 +0,0 @@
-a
-b
-c
";
        let hunks = parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].line, 1);
    }

    #[test]
    fn ignores_malformed_hunk_headers() {
        let diff = "@@ not a valid header @@\n@@ -1,2 +abc,2 @@\n";
        assert_eq!(parse_diff_hunks(diff), Vec::new());
    }

    #[test]
    fn empty_files_produce_empty_output() {
        assert_eq!(format_diff_quickfix(&[]), "");
        assert_eq!(format_status_quickfix(&[]), "");
    }

    #[test]
    fn formats_diff_and_status_deterministically_sorted() {
        let file_b = sample_file(
            "src/b.rs",
            2,
            1,
            "@@ -10,2 +12,3 @@ fn second()\n@@ -2,1 +2,1 @@\n",
        );
        let file_a = sample_file("src/a.rs", 1, 0, "@@ -1,0 +1,1 @@\n");

        let diff_qf = format_diff_quickfix(&[file_b.clone(), file_a.clone()]);
        assert_eq!(
            diff_qf,
            "\
src/a.rs:1:1: [+1 -0] (alice) @@ -1,0 +1,1 @@
src/b.rs:2:1: [+2 -1] (alice) @@ -2,1 +2,1 @@
src/b.rs:12:1: [+2 -1] (alice) fn second()
"
        );

        let status_qf = format_status_quickfix(&[file_b, file_a]);
        assert_eq!(
            status_qf,
            "\
src/a.rs:1:1: +1 -0 (1 tx, alice)
src/b.rs:12:1: +2 -1 (1 tx, alice)
"
        );
    }

    #[test]
    fn file_without_hunks_falls_back_to_line_one() {
        let mut file = sample_file("src/no_hunks.rs", 0, 0, "");
        file.actors.clear();
        assert_eq!(
            format_diff_quickfix(&[file.clone()]),
            "src/no_hunks.rs:1:1: [+0 -0] (-) modified\n"
        );
        assert_eq!(
            format_status_quickfix(&[file]),
            "src/no_hunks.rs:1:1: +0 -0 (1 tx, -)\n"
        );
    }

    #[test]
    fn rejects_malformed_hunk_ranges_and_trailing_delimiters() {
        let malformed = [
            "@@ +5,oops @@",
            "@@ garbage +5 @@",
            "@@ -1,2 +5,3 @@@",
            "@@ -1,oops +5,3 @@",
            "@@ -1,2 +5,3 @@extra",
            "@@ -1,2 +5,3 extra @@",
        ];
        for header in malformed {
            assert_eq!(
                parse_hunk_header(header),
                None,
                "expected None for malformed header: {header}"
            );
        }
    }

    #[test]
    fn sanitizes_newlines_and_carriage_returns_in_quickfix_output() {
        let file = sample_file(
            "src/evil\npath\r.rs",
            1,
            0,
            "@@ -1,1 +1,1 @@ fn ctx\rwith_cr\n",
        );

        let diff_qf = format_diff_quickfix(std::slice::from_ref(&file));
        assert_eq!(diff_qf.lines().count(), 1);
        assert!(!diff_qf.contains('\r'));

        let status_qf = format_status_quickfix(&[file]);
        assert_eq!(status_qf.lines().count(), 1);
        assert!(!status_qf.contains('\r'));
    }
}
