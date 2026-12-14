//! A block closer written at the margin of the value.

use crate::{parse, parse_noted};

fn statement(with: &str) -> String {
    format!(
        "insert {{\n  file {{ f.rs }}\n  place {{ after line }}\n  where {{ x }}\n  with {{\n{with}}}\n"
    )
}

#[test]
fn a_closer_at_the_margin_before_the_statement_close_is_the_closer() {
    let (program, notes) = parse_noted(&statement("      a {\n        b\n      }\n    }\n"))
        .unwrap_or_else(|error| panic!("{error}"));
    let canonical = statement("    a {\n      b\n    }\n  }\n");
    assert_eq!(program.to_string(), canonical);
    assert_eq!(
        notes,
        [
            "line 9: tx took this `}` as the end of `with`, and read the value lines with a margin of 6 spaces, two more than the `}`"
        ]
    );
}

#[test]
fn a_closer_at_the_margin_after_an_empty_line_keeps_the_empty_line() {
    let (program, _) =
        parse_noted(&statement("      a\n\n    }\n")).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(program.to_string(), statement("    a\n\n  }\n"));
}

#[test]
fn a_brace_line_that_the_value_needs_stays_an_error() {
    // Without it the value has an open `{`, so it ends the value.
    let error = parse(&statement("      a {\n        b\n    }\n"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("`with {` has no closing `}`"), "{error}");
}

#[test]
fn a_value_line_without_the_deeper_margin_stays_an_error() {
    for value in ["    a\n", "      a\n    b\n"] {
        let error = parse(&statement(&format!("{value}    }}\n")))
            .unwrap_err()
            .to_string();
        assert!(error.contains("has no closing"), "{error}");
    }
}

#[test]
fn a_closer_with_other_indent_stays_an_error() {
    for closer in ["        }", "   }"] {
        let error = parse(&statement(&format!("      a\n{closer}\n")))
            .unwrap_err()
            .to_string();
        assert!(error.contains("has no closing"), "{error}");
    }
}

#[test]
fn a_block_that_is_only_a_brace_stays_an_error() {
    assert!(parse(&statement("    }\n")).is_err());
}

#[test]
fn a_second_brace_at_column_zero_stays_an_error() {
    assert!(parse(&statement("      a\n    }\n}\n")).is_err());
}

#[test]
fn a_replace_keeps_the_error() {
    // A `}` that ends the new text may close a block of the file.
    let source = "replace {\n  file { f.rs }\n  target { line }\n  where { x }\n  with {\n      a\n    }\n}\n";
    let error = parse(source).unwrap_err().to_string();
    assert!(error.contains("has no closing"), "{error}");
}
