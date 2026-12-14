use super::*;

fn lines(text: &[&str]) -> Vec<String> {
    text.iter().map(ToString::to_string).collect()
}

fn aligned(target: &str, text: &[&str]) -> Option<Vec<String>> {
    align(target, &lines(text)).unwrap().map(|done| done.lines)
}

#[test]
fn nothing_changes() {
    let cases: [(&str, &[&str]); 6] = [
        ("    foo", &["    bar", "      baz"]),
        ("    foo", &[]),
        ("    foo", &["", "  "]),
        ("foo", &["bar"]),
        ("", &["bar"]),
        ("", &["  bar"]), // a blank target line has no indent to copy
    ];
    for (target, text) in cases {
        assert_eq!(aligned(target, text), None, "{target:?} {text:?}");
    }
}

#[test]
fn dedented_block_gets_the_indent() {
    assert_eq!(
        aligned("        foo();", &["if x {", "    bar();", "}"]),
        Some(lines(&[
            "        if x {",
            "            bar();",
            "        }"
        ]))
    );
}

#[test]
fn block_too_deep_is_shifted_left() {
    assert_eq!(
        aligned("  foo", &["      a", "        b"]),
        Some(lines(&["  a", "    b"]))
    );
    assert_eq!(aligned("foo", &["  a"]), Some(lines(&["a"])));
}

#[test]
fn later_lines_less_indented_than_the_first_line() {
    // Shift right keeps the shape, so a lower later line is fine.
    assert_eq!(
        aligned("    foo", &["  a", "b"]),
        Some(lines(&["    a", "  b"]))
    );
}

#[test]
fn shift_left_impossible() {
    let reason = align("  foo", &lines(&["      a", "  b"])).unwrap_err();
    assert_eq!(
        reason,
        "new line 2 does not start with 4 spaces, which tx would remove"
    );
}

#[test]
fn tabs_against_spaces_is_refused() {
    let reason = align("\tfoo", &lines(&["  bar", "baz"])).unwrap_err();
    assert_eq!(
        reason,
        "the first new line has 2 spaces and the target line has 1 tab"
    );
    assert!(align("    foo", &lines(&["\tbar"])).is_err());
}

#[test]
fn shared_spaces_before_tabbed_lines_are_margin() {
    // Haiku wrote each value line two spaces deep and kept the file's tabs after them.
    assert_eq!(
        aligned("\tfoo", &["  a {", "  \tb", "", "  }"]),
        Some(lines(&["\ta {", "\t\tb", "", "\t}"]))
    );
    // Spaces left after the margin may stand for a tab, or not: tx refuses.
    assert!(align("\t\tf(x,", &lines(&["  g(x,", "      y);"])).is_err());
    // A line of only spaces loses the margin too.
    assert_eq!(
        aligned("\tfoo", &["  a", "  ", "  b"]),
        Some(lines(&["\ta", "", "\tb"]))
    );
    let done = align("\tfoo", &lines(&["  \tbar"])).unwrap().unwrap();
    assert_eq!(done.lines, lines(&["\tbar"]));
    assert_eq!(
        done.note(3),
        "tx aligned 1 new line to the indent of line 3: 1 tab"
    );
}

#[test]
fn empty_lines_stay_empty_and_inner_whitespace_stays() {
    let done = align("    foo", &lines(&["a  b ", "", "  ", "\tc "]))
        .unwrap()
        .unwrap();
    assert_eq!(done.lines, lines(&["    a  b ", "", "  ", "    \tc "]));
    assert_eq!(done.shifted, 2);
}

#[test]
fn one_line_value() {
    let done = align("\t\tfoo", &lines(&["bar"])).unwrap().unwrap();
    assert_eq!(done.lines, lines(&["\t\tbar"]));
    assert_eq!(done.shifted, 1);
    assert_eq!(
        done.note(7),
        "tx aligned 1 new line to the indent of line 7: 2 tabs"
    );
}

#[test]
fn indent_words() {
    assert_eq!(describe_indent(""), "no indent");
    assert_eq!(describe_indent(" "), "1 space");
    assert_eq!(describe_indent("\t\t"), "2 tabs");
    assert_eq!(describe_indent("\t  "), "3 characters of mixed whitespace");
}
