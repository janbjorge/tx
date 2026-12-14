//! Fields of the wrong shape that tx reads in one way.

use crate::{parse, parse_noted};

#[track_caller]
fn reads(slip: &str, canonical: &str) -> Vec<String> {
    let (program, notes) = parse_noted(slip).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(program.to_string(), canonical);
    assert_eq!(parse(canonical).unwrap().to_string(), canonical);
    notes
}

#[track_caller]
fn refuses(slip: &str, message: &str) {
    let error = parse(slip).unwrap_err().to_string();
    assert!(error.contains(message), "{error}");
    assert!(parse_noted(slip).is_err());
}

const INSERT_AFTER: &str =
    "insert {\n  file { f.rs }\n  place { after line }\n  where { a }\n  with { b }\n}\n";
const NOT_FIELD: &str = "`target` is not a field of a insert statement";

#[test]
fn an_insert_target_that_matches_the_place_is_dropped() {
    let slip = "insert {\n  file { f.rs }\n  target { line }\n  where { a }\n  place { after line }\n  with { b }\n}\n";
    let notes = reads(slip, INSERT_AFTER);
    assert_eq!(
        notes,
        [
            "line 3: an insert has no `target`, and `place` names the same position, so tx dropped it"
        ]
    );
}

#[test]
fn an_insert_target_before_the_place_with_the_where_after_it_is_dropped() {
    let slip = "insert {\n  file { f.rs }\n  target { line }\n  place { after line }\n  where { a }\n  with { b }\n}\n";
    assert_eq!(reads(slip, INSERT_AFTER).len(), 1);
}

#[test]
fn an_insert_target_that_names_a_one_line_span_is_dropped() {
    let slip = "insert {\n  file { f.rs@v1 }\n  target { lines 9..9 }\n  place { after lines 9..9 }\n  with { b }\n}\n";
    let canonical = "insert {\n  file { f.rs@v1 }\n  place { after lines 9..9 }\n  with { b }\n}\n";
    assert_eq!(reads(slip, canonical).len(), 1);
}

#[test]
fn an_insert_target_span_keeps_its_first_and_last_under_the_place() {
    let slip = "insert {\n  file { f.rs@v1 }\n  target { lines 5..5 }\n  first { a }\n  last { a }\n  place { before lines 5..5 }\n  with { b }\n}\n";
    let canonical = "insert {\n  file { f.rs@v1 }\n  place { before lines 5..5 }\n  first { a }\n  last { a }\n  with { b }\n}\n";
    assert_eq!(reads(slip, canonical).len(), 1);
}

#[test]
fn an_insert_that_names_the_same_where_twice_keeps_one() {
    let slip = "insert {\n  file { f.rs }\n  target { line }\n  where { a }\n  place { after line }\n  where { a }\n  with { b }\n}\n";
    assert_eq!(reads(slip, INSERT_AFTER).len(), 1);
}

#[test]
fn an_insert_target_that_disagrees_with_the_place_stays_an_error() {
    for place in ["after last line", "before first line", "after block brace"] {
        let slip = format!(
            "insert {{\n  file {{ f.rs }}\n  target {{ line }}\n  where {{ a }}\n  place {{ {place} }}\n  with {{ b }}\n}}\n"
        );
        assert!(parse_noted(&slip).is_err(), "{place}");
    }
    let last = "insert {\n  file { f.rs }\n  target { line }\n  where { a }\n  place { after last line }\n  with { b }\n}\n";
    refuses(last, NOT_FIELD);
    let block = "insert {\n  file { f.rs }\n  target { block brace }\n  where { a }\n  place { after line }\n  with { b }\n}\n";
    refuses(block, NOT_FIELD);
    let span = "insert {\n  file { f.rs@v1 }\n  target { lines 81..81 }\n  place { before first line }\n  with { b }\n}\n";
    refuses(span, NOT_FIELD);
}

#[test]
fn an_insert_with_two_different_wheres_stays_an_error() {
    let slip = "insert {\n  file { f.rs }\n  target { line }\n  where { a }\n  place { after line }\n  where { c }\n  with { b }\n}\n";
    refuses(slip, NOT_FIELD);
}

#[test]
fn a_target_that_holds_a_where_is_a_line_and_a_where() {
    let slip = "replace {\n  file { f.rs }\n  target { where { a } }\n  with { b }\n}\n";
    let canonical =
        "replace {\n  file { f.rs }\n  target { line }\n  where { a }\n  with { b }\n}\n";
    let notes = reads(slip, canonical);
    assert_eq!(
        notes,
        [
            "line 3: the value of `target` held a `where`, so tx read `target { line }` and a `where` below it"
        ]
    );
    let sub = "sub {\n  file { f.rs }\n  target { where { a } }\n  find { a }\n  with { c }\n  expect { 1 }\n}\n";
    let canonical = "sub {\n  file { f.rs }\n  target { line }\n  where { a }\n  find { a }\n  with { c }\n  expect { 1 }\n}\n";
    assert_eq!(reads(sub, canonical).len(), 1);
}

#[test]
fn a_target_that_holds_more_than_a_where_stays_an_error() {
    for value in ["where { a } first { b }", "where { }", "line where { a }"] {
        let slip =
            format!("replace {{\n  file {{ f.rs }}\n  target {{ {value} }}\n  with {{ b }}\n}}\n");
        assert!(parse_noted(&slip).is_err(), "{value}");
    }
}

#[test]
fn a_where_with_no_target_is_a_line() {
    let slip = "replace {\n  file { f.rs }\n  where { a }\n  with { b }\n}\n";
    let canonical =
        "replace {\n  file { f.rs }\n  target { line }\n  where { a }\n  with { b }\n}\n";
    let notes = reads(slip, canonical);
    assert_eq!(
        notes,
        ["line 3: the statement has `where` and no `target`, so tx read `target { line }`"]
    );
    let delete = "delete {\n  file { f.rs }\n  where { a }\n}\n";
    let canonical = "delete {\n  file { f.rs }\n  target { line }\n  where { a }\n}\n";
    assert_eq!(reads(delete, canonical).len(), 1);
    let sub =
        "sub {\n  file { f.rs }\n  where { a }\n  find { a }\n  with { c }\n  expect { 1 }\n}\n";
    let canonical = "sub {\n  file { f.rs }\n  target { line }\n  where { a }\n  find { a }\n  with { c }\n  expect { 1 }\n}\n";
    assert_eq!(reads(sub, canonical).len(), 1);
}

#[test]
fn a_statement_with_no_target_and_no_where_stays_an_error() {
    refuses(
        "replace {\n  file { f.rs }\n  with { b }\n}\n",
        "expected `target`",
    );
    let spans = "replace {\n  file { f.rs@v1 }\n  first { a }\n  last { b }\n  with { b }\n}\n";
    refuses(spans, "expected `target`");
    let late = "replace {\n  file { f.rs }\n  with { b }\n  where { a }\n}\n";
    refuses(late, "expected `target`");
}

#[test]
fn file_fields_that_repeat_are_one_file_field() {
    let slip = "sub {\n  file { a.rs }\n  file { b.rs }\n  file { c.rs }\n  target { all lines }\n  find { x }\n  with { y }\n  expect { 3 }\n}\n";
    let canonical = "sub {\n  file {\n    a.rs\n    b.rs\n    c.rs\n  }\n  target { all lines }\n  find { x }\n  with { y }\n  expect { 3 }\n}\n";
    let notes = reads(slip, canonical);
    assert_eq!(
        notes,
        ["line 3: tx read the `file` fields as one `file` field with all the paths"]
    );
}

#[test]
fn file_fields_that_repeat_stay_an_error_when_the_one_field_would_be() {
    let twice = "sub {\n  file { a.rs }\n  file { a.rs }\n  target { all lines }\n  find { x }\n  with { y }\n  expect { 2 }\n}\n";
    assert!(parse_noted(twice).is_err());
    let create = "create {\n  file { a.rs }\n  file { b.rs }\n  with { x }\n}\n";
    refuses(create, "`file` is given twice");
}
