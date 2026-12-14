//! Slips in the braces of a one-line field that tx reads in one way.

use crate::{parse, parse_noted};

fn statement(fields: &str) -> String {
    format!("replace {{\n  file {{ f.rs }}\n  target {{ line }}\n{fields}}}\n")
}

#[track_caller]
fn reads(fields: &str, canonical: &str) -> Vec<String> {
    let (program, notes) =
        parse_noted(&statement(fields)).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(program.to_string(), statement(canonical));
    notes
}

#[track_caller]
fn refuses(fields: &str, message: &str) {
    let error = parse(&statement(fields)).unwrap_err().to_string();
    assert!(error.contains(message), "{error}");
}

#[test]
fn a_value_with_no_closing_brace_before_a_field_is_read_whole() {
    let notes = reads(
        "  where { fn len(&self) -> usize {\n  with { fn size(&self) -> usize { }\n",
        "  where { fn len(&self) -> usize { }\n  with { fn size(&self) -> usize { }\n",
    );
    assert_eq!(
        notes,
        ["line 4: the value of `where` had no closing ` }`, so tx took the rest of the line"]
    );
}

#[test]
fn a_value_with_no_closing_brace_before_the_statement_close_is_read_whole() {
    let notes = reads(
        "  where { a }\n  with { | name | text |\n",
        "  where { a }\n  with { | name | text | }\n",
    );
    assert_eq!(notes.len(), 1);
}

#[test]
fn a_missing_closing_brace_before_other_text_stays_an_error() {
    refuses(
        "  where { a }\n  with { one line,\n  and two. }\n",
        "`with` has a bad value in braces",
    );
}

#[test]
fn a_closing_brace_with_no_space_before_it_is_read_as_the_close() {
    let notes = reads(
        "  where { x }\n  with { StringPrototypeSplit\\(}\n",
        "  where { x }\n  with { StringPrototypeSplit\\( }\n",
    );
    assert_eq!(
        notes,
        ["line 5: the value of `with` had no space before its closing `}`, so tx added one"]
    );
}

#[test]
fn a_closing_brace_that_may_end_the_text_stays_an_error() {
    for tight in [
        "iter::repeat\\}",
        "echo ${var}",
        "else {}",
        "{{ name }}",
        "a}}",
    ] {
        let line = format!("  with {{ {tight}\n");
        refuses(
            &format!("  where {{ x }}\n{line}"),
            "has a bad value in braces",
        );
    }
}

#[test]
fn a_space_after_a_last_brace_is_dropped() {
    let notes = reads(
        "  where { if s.last != nil {  }\n  with { x }\n",
        "  where { if s.last != nil { }\n  with { x }\n",
    );
    assert_eq!(
        notes,
        ["line 4: the value of `where` had a space after its last `{`, so tx dropped it"]
    );
}

#[test]
fn another_trailing_space_stays_an_error() {
    refuses(
        "  where { foo  }\n  with { x }\n",
        "ends with a space or a tab",
    );
    refuses(
        "  where { foo {   }\n  with { x }\n",
        "ends with a space or a tab",
    );
}

#[test]
fn a_value_line_in_a_block_is_not_repaired() {
    let source = "replace {\n  file { f.rs }\n  target { line }\n  where { x }\n  with {\n    where { fn f() {\n    with { y}\n  }\n}\n";
    let (program, notes) = parse_noted(source).unwrap();
    assert_eq!(notes, Vec::<String>::new());
    assert_eq!(program.to_string(), source);
}

#[test]
fn a_close_below_a_one_line_value_closes_the_field() {
    let notes = reads(
        "  where { fn f() {\n  }\n  with { fn g() { }\n",
        "  where { fn f() { }\n  with { fn g() { }\n",
    );
    assert_eq!(
        notes,
        [
            "line 4: the value of `where` had no closing ` }`, so tx took the rest of the line and the `}` below it as the end"
        ]
    );
}

#[test]
fn a_deeper_close_below_a_one_line_value_stays_an_error() {
    refuses(
        "  where { a }\n  with { fn f() {\n    }\n",
        "`with` has a bad value in braces",
    );
}
