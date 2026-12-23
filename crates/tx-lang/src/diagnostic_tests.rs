//! The one renderer of a rejected program.

use crate::{Diagnostic, parse, render_rejection};

fn failure_of(source: &str) -> Diagnostic {
    let Err(error) = parse(source) else {
        panic!("parsed:\n{source}");
    };
    error
}

fn rendered(diagnostic: Diagnostic, source: &str) -> String {
    render_rejection(&[diagnostic.with_source(source)])
}

fn numbered_source(count: usize) -> String {
    let mut rows = Vec::new();
    for number in 1..=count {
        rows.push(format!("row {number}"));
    }
    rows.join("\n") + "\n"
}

const SUMMARY_ONE: &str = "error: program rejected with 1 error; nothing staged";

#[test]
fn the_gutter_is_as_wide_as_the_line_number() {
    let source = numbered_source(120);
    let one = rendered(Diagnostic::new(3, "bad").label("here"), &source);
    let two = rendered(Diagnostic::new(12, "bad").label("here"), &source);
    let three = rendered(Diagnostic::new(104, "bad").label("here"), &source);
    let expected_one = [
        "error: bad",
        " --> program:3",
        "  |",
        "3 | row 3",
        "  | ^^^^^ here",
    ];
    let expected_two = [
        "error: bad",
        "  --> program:12",
        "   |",
        "12 | row 12",
        "   | ^^^^^^ here",
    ];
    let expected_three = [
        "error: bad",
        "   --> program:104",
        "    |",
        "104 | row 104",
        "    | ^^^^^^^ here",
    ];
    for (text, expected) in [
        (one, &expected_one[..]),
        (two, &expected_two[..]),
        (three, &expected_three[..]),
    ] {
        let expected = format!("{}\n\n{SUMMARY_ONE}", expected.join("\n"));
        assert_eq!(text, expected);
    }
}

#[test]
fn a_tab_in_the_line_becomes_a_tab_before_the_carets() {
    let text = rendered(Diagnostic::new(1, "bad").span(5, 3), "\tfoo bar\n");
    let expected =
        format!("error: bad\n --> program:1\n  |\n1 | \tfoo bar\n  | \t    ^^^\n\n{SUMMARY_ONE}");
    assert_eq!(text, expected);
}

#[test]
fn the_span_counts_characters_not_bytes() {
    let source = "\u{fc}n\u{ef} x\u{2192}y\n";
    let text = rendered(Diagnostic::new(1, "bad").span(4, 3), source);
    assert!(text.contains("\n  |     ^^^\n"), "{text}");
}

#[test]
fn the_default_span_is_the_line_without_its_outer_whitespace() {
    let text = rendered(Diagnostic::new(2, "bad"), "a\n   two words  \nc\n");
    assert!(
        text.contains("\n2 |    two words\n  |    ^^^^^^^^^\n"),
        "{text}"
    );
}

#[test]
fn a_missing_program_line_leaves_out_the_snippet() {
    let text = rendered(Diagnostic::new(9, "late").label("lost"), "a\nb\n");
    assert_eq!(
        text,
        format!("error: late\n --> program:9\n\n{SUMMARY_ONE}")
    );
    let empty = rendered(Diagnostic::new(1, "empty"), "");
    assert_eq!(
        empty,
        format!("error: empty\n --> program:1\n\n{SUMMARY_ONE}")
    );
    let bare = Diagnostic::new(1, "no source");
    assert_eq!(bare.to_string(), "error: no source\n --> program:1");
}

#[test]
fn an_empty_program_line_gets_one_caret_and_no_trailing_space() {
    let text = rendered(Diagnostic::new(2, "bad"), "a\n\nb\n");
    assert_eq!(
        text,
        format!("error: bad\n --> program:2\n  |\n2 |\n  | ^\n\n{SUMMARY_ONE}")
    );
}

#[test]
fn several_diagnostics_share_one_summary() {
    let source = "a\nb\nc\n";
    let first = Diagnostic::new(1, "one").with_source(source);
    let second = Diagnostic::new(3, "three")
        .label("last")
        .with_source(source);
    let text = render_rejection(&[first, second]);
    let expected = [
        "error: one",
        " --> program:1",
        "  |",
        "1 | a",
        "  | ^",
        "",
        "error: three",
        " --> program:3",
        "  |",
        "3 | c",
        "  | ^ last",
        "",
        "error: program rejected with 2 errors; nothing staged",
    ]
    .join("\n");
    assert_eq!(text, expected);
    assert_eq!(text.matches("program rejected").count(), 1);
}

#[test]
fn the_summary_is_singular_for_one_error_and_plural_otherwise() {
    let one = render_rejection(&[Diagnostic::new(1, "a")]);
    assert!(
        one.ends_with("rejected with 1 error; nothing staged"),
        "{one}"
    );
    let three = [
        Diagnostic::new(1, "a"),
        Diagnostic::new(2, "b"),
        Diagnostic::new(3, "c"),
    ];
    let text = render_rejection(&three);
    assert!(
        text.ends_with("rejected with 3 errors; nothing staged"),
        "{text}"
    );
    assert!(render_rejection(&[]).ends_with("rejected with 0 errors; nothing staged"));
}

#[test]
fn no_line_of_any_reply_ends_with_a_space() {
    let sources = [
        "",
        "frobnicate()\n",
        "delete(  \n",
        "delete(file=\"a\", old=1)   \n",
        "# why   \n",
        "stage()  x   \n",
        "create(file=\"a\", new=r\"\"\"\nx \n",
        "\u{fc}\n",
    ];
    for source in sources {
        let text = render_rejection(&[failure_of(source)]);
        for line in text.split('\n') {
            assert_eq!(line, line.trim_end(), "trailing space in {text}");
        }
        assert!(!text.ends_with('\n'));
    }
}

#[test]
fn a_long_program_line_is_clipped_in_the_reply() {
    let reply = |value: &str| render_rejection(&[failure_of(&format!("delete(\n{value}\n"))]);
    for filler in ["x", "\u{65e5}"] {
        let text = reply(&filler.repeat(5000));
        for row in text.lines() {
            assert!(row.chars().count() <= 300, "{} chars", row.chars().count());
        }
        assert!(text.contains("..."), "{text}");
    }
    let short = reply("short");
    assert!(short.contains("2 | short"), "{short}");
    assert!(!short.contains("..."), "{short}");
}

#[test]
fn a_diagnostic_prints_all_its_notes_before_the_help() {
    let diagnostic = Diagnostic::new(1, "bad")
        .help("fix it")
        .note("first fact")
        .note("second fact")
        .note_lines(["  detail"]);
    let text = rendered(diagnostic, "x\n");
    let expected = [
        "error: bad",
        " --> program:1",
        "  |",
        "1 | x",
        "  | ^",
        "note: first fact",
        "note: second fact",
        "  detail",
        "help: fix it",
        "",
        SUMMARY_ONE,
    ]
    .join("\n");
    assert_eq!(text, expected);
}

#[test]
fn note_and_help_lines_print_raw_from_column_zero() {
    let diagnostic = Diagnostic::new(1, "bad")
        .note("a note")
        .note_lines(["  two spaces", "none", "\ttab"])
        .help("write")
        .help_lines(["  block indent", "delete", "    four"]);
    let text = rendered(diagnostic, "x\n");
    let tail =
        "note: a note\n  two spaces\nnone\n\ttab\nhelp: write\n  block indent\ndelete\n    four\n";
    assert!(text.contains(tail), "{text}");
}
