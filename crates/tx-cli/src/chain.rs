//! Chained reads. A command whose path is `-` reads the addresses that
//! `tx find` and `tx ls` print: a `path@vN` header, then `LINE:TEXT` hits.

/// Lines of context on each side of a hit that `tx peek -` shows.
const PEEK_CONTEXT: usize = 3;

/// A file named on stdin, and the hit lines printed below its header.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) path: String,
    pub(crate) lines: Vec<usize>,
}

/// The files in `text`, in order of first appearance. Every other line is
/// noise, such as `0 matches` or a truncation notice.
pub(crate) fn parse_addresses(text: &str) -> Vec<Address> {
    let mut found: Vec<Address> = Vec::new();
    let mut current: Option<usize> = None;
    for line in text.lines() {
        // A line after a hit, from `tx find -A`. Its text can end like a header.
        if is_context_line(line) {
            continue;
        }
        if let Some(number) = hit_line(line) {
            if let Some(index) = current {
                found[index].lines.push(number);
            }
        } else if let Some(path) = header_path(line) {
            let index = found.iter().position(|seen| seen.path == path);
            let index = if let Some(index) = index {
                index
            } else {
                found.push(Address {
                    path: path.to_string(),
                    lines: Vec::new(),
                });
                found.len() - 1
            };
            current = Some(index);
        }
    }
    for address in &mut found {
        address.lines.sort_unstable();
        address.lines.dedup();
    }
    found
}

fn is_context_line(line: &str) -> bool {
    line.split_once('|')
        .is_some_and(|(number, _)| number.parse::<usize>().is_ok())
}

/// `path` of a `path@vN` line, with the `dirty` or `new` mark of `tx ls` cut.
fn header_path(line: &str) -> Option<&str> {
    let line = line
        .strip_suffix(" dirty")
        .or_else(|| line.strip_suffix(" new"))
        .unwrap_or(line);
    let (path, version) = line.rsplit_once("@v")?;
    let numeric = !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit());
    (numeric && !path.is_empty()).then_some(path)
}

/// `LINE` of a `LINE:TEXT` hit.
fn hit_line(line: &str) -> Option<usize> {
    let (number, _) = line.split_once(':')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// The spans to peek for sorted hit `lines`: each hit with its context, and
/// spans that touch joined into one.
pub(crate) fn peek_windows(lines: &[usize]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for &line in lines {
        let start = line.saturating_sub(PEEK_CONTEXT).max(1);
        let end = line.saturating_add(PEEK_CONTEXT);
        match spans.last_mut() {
            Some((_, last_end)) if start <= last_end.saturating_add(1) => *last_end = end,
            _ => spans.push((start, end)),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::{Address, parse_addresses, peek_windows};

    #[test]
    fn reads_find_output_and_skips_noise() {
        let text = "a.rs@v2\n4:fn a() {\n9:fn b() {\nsub/b.rs@v1\n12:let x = 1:2;\n... (more matches truncated; pass --max to see more)\n";
        assert_eq!(
            parse_addresses(text),
            vec![
                Address {
                    path: "a.rs".into(),
                    lines: vec![4, 9]
                },
                Address {
                    path: "sub/b.rs".into(),
                    lines: vec![12]
                },
            ]
        );
    }

    #[test]
    fn reads_ls_output_with_its_marks() {
        let paths: Vec<String> = parse_addresses("a.py@v2 dirty\nb.py@v1 new\nc.py@v1\n")
            .into_iter()
            .map(|address| address.path)
            .collect();
        assert_eq!(paths, ["a.py", "b.py", "c.py"]);
    }

    #[test]
    fn a_repeated_header_takes_the_hits_below_it() {
        let text = "a.rs@v1\n3:x\nb.rs@v1\n5:y\na.rs@v1\n9:z";
        let found = parse_addresses(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].lines, [3, 9]);
        assert_eq!(found[1].lines, [5]);
    }

    #[test]
    fn a_hit_text_that_looks_like_a_header_is_not_a_file() {
        let text = "a.rs@v1\n3:see b.rs@v9\n";
        assert_eq!(parse_addresses(text).len(), 1);
        assert_eq!(parse_addresses("0 matches\n").len(), 0);
    }

    #[test]
    fn a_huge_hit_line_does_not_overflow() {
        assert_eq!(peek_windows(&[usize::MAX]).len(), 1);
    }

    #[test]
    fn windows_join_hits_that_touch() {
        assert_eq!(peek_windows(&[1, 5, 30]), [(1, 8), (27, 33)]);
        assert_eq!(peek_windows(&[10, 17]), [(7, 20)]);
        assert_eq!(peek_windows(&[]).len(), 0);
    }
}
