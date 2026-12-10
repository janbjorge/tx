use crate::{
    BlockKind, Diagnostic, FileRef, Help, ParseFailure, Place, Program, Scope, Statement, Target,
    Verb, parse, reference, render_rejection,
};

const EXAMPLE_MOVE_AND_FIX: &str = "\
move {
  file pipeline.py
  block indent
  where|def parse_kv_pairs(
  to file parsers.py
  to after last line
}

sub {
  file pipeline.py
  all lines
  find|^(from parsers import .*)$
  with|$1, parse_kv_pairs
  expect 1
}
";

const EXAMPLE_MORE: &str = "\
replace {
  file pricing.py@v1
  lines 147..149
  first|taxed =
  last|return discounted
  with|    clamped_discount = min(max(discount_pct, 0.0), 100.0)
  with|    discounted = subtotal * (1.0 - clamped_discount / 100.0)
  with|    total = discounted * (1.0 + tax_rate)
  with|    return round(total, 2)
}

delete {
  file legacy.py
  block indent
  where|def _old_helper(
}

insert {
  file parsers.py
  after line
  where|import csv
  with|import json
}

sub {
  file normalize.py catalog.py routes.py
  all lines
  find|\\bnormalize_slug\\b
  with|canonicalize_slug
  expect 7
}

sub {
  file client.py
  block indent
  where|def fetch_user(
  find|timeout=5
  with|timeout=15
  expect 1
}
";

const ALL_VERBS: &str = "\
replace {
  file a.py@v1
  lines 1..2
  first|x
  last|y
  with|z
}

delete {
  file a.py
  block brace
  where|fn main
}

insert {
  file a.py
  after line
  where|import os
  with|import sys
}

move {
  file a.py@v2
  lines 3..4
  first|p
  last|q
  to file b.py
  to before block para
  to where|hello
}

sub {
  file a.py b.py
  all lines
  find|a|b
  with|$1
  expect 2
}
";

fn rejects(source: &str, line: usize, fragment: &str) {
    let Err(failure) = parse(source) else {
        panic!("accepted a program that must fail:\n{source}");
    };
    let error = &failure.errors[0];
    assert_eq!(error.line, line, "wrong line for {error}\n{source}");
    let text = error.to_string();
    assert!(
        text.contains(fragment),
        "diagnostic `{text}` lacks `{fragment}`"
    );
}

fn only_verb(source: &str) -> Verb {
    let program = parse(source).unwrap();
    assert_eq!(program.statements.len(), 1);
    program.statements[0].verb.clone()
}

fn file(path: &str, version: Option<u64>) -> FileRef {
    FileRef {
        path: path.to_string(),
        version,
    }
}

fn lines_target() -> Target {
    Target::Lines {
        start: 3,
        end: 4,
        first: "a | b".to_string(),
        last: "} \"c\" $1 \\ ".to_string(),
    }
}

fn all_targets() -> Vec<Target> {
    let mut targets = vec![
        lines_target(),
        Target::Line {
            where_text: " lead and trail ".to_string(),
        },
    ];
    for kind in [
        BlockKind::Indent,
        BlockKind::Brace,
        BlockKind::Bracket,
        BlockKind::Paren,
        BlockKind::Para,
    ] {
        targets.push(Target::Block {
            kind,
            where_text: "x { y".to_string(),
        });
    }
    targets.push(Target::Region {
        from: "## a | b".to_string(),
        until: " end } ".to_string(),
    });
    targets
}

fn all_places() -> Vec<Place> {
    let mut places = vec![Place::BeforeFirstLine, Place::AfterLastLine];
    for target in all_targets() {
        places.push(Place::Before(target.clone()));
        places.push(Place::After(target));
    }
    places
}

fn versioned(path: &str, needs: bool) -> FileRef {
    file(path, needs.then_some(7))
}

fn place_needs_version(place: &Place) -> bool {
    matches!(
        place,
        Place::Before(Target::Lines { .. }) | Place::After(Target::Lines { .. })
    )
}

fn generated_verbs() -> Vec<Verb> {
    let with = vec!["one".to_string(), String::new(), "  two | }".to_string()];
    let mut verbs = Vec::new();
    for target in all_targets() {
        let needs = matches!(target, Target::Lines { .. });
        verbs.push(Verb::Replace {
            file: versioned("a.py", needs),
            target: target.clone(),
            with: with.clone(),
        });
        verbs.push(Verb::Delete {
            file: versioned("a.py", needs),
            target: target.clone(),
        });
        for place in all_places() {
            verbs.push(Verb::Move {
                file: versioned("a.py", needs),
                target: target.clone(),
                to_file: versioned("b/c.py", place_needs_version(&place)),
                to_place: place,
            });
        }
        let scope = Scope::Target(target);
        verbs.push(sub_verb(vec![versioned("a.py", needs)], scope));
    }
    for place in all_places() {
        verbs.push(Verb::Insert {
            file: versioned("a.py", place_needs_version(&place)),
            place,
            with: with.clone(),
        });
    }
    verbs.push(sub_verb(vec![file("a.py", None)], Scope::AllLines));
    verbs.push(sub_verb(
        vec![file("a.py", None), file("b.py", None), file("c.py", None)],
        Scope::AllLines,
    ));
    verbs
}

fn sub_verb(files: Vec<FileRef>, scope: Scope) -> Verb {
    Verb::Sub {
        files,
        scope,
        find: "(a|b)\\s*$".to_string(),
        with: "$1$$ \"q\" ".to_string(),
        expect: 12,
    }
}

/// Give each statement the program line that the printer gives it.
fn program_of(verbs: Vec<Verb>) -> Program {
    let mut program = Program {
        statements: verbs
            .into_iter()
            .map(|verb| Statement { line: 0, verb })
            .collect(),
    };
    let printed = program.to_string();
    let mut headers = Vec::new();
    let mut after_blank = true;
    for (index, text) in printed.lines().enumerate() {
        if after_blank {
            headers.push(index + 1);
        }
        after_blank = text.is_empty();
    }
    for (statement, header) in program.statements.iter_mut().zip(headers) {
        statement.line = header;
    }
    program
}

#[test]
fn parses_replace_with_lines_target() {
    let verb = only_verb(
        "replace {\n  file a.py@v3\n  lines 5..5\n  first|f\n  last|l\n  with|one\n  with|\n}\n",
    );
    assert_eq!(
        verb,
        Verb::Replace {
            file: file("a.py", Some(3)),
            target: Target::Lines {
                start: 5,
                end: 5,
                first: "f".to_string(),
                last: "l".to_string(),
            },
            with: vec!["one".to_string(), String::new()],
        }
    );
}

#[test]
fn parses_delete_line_and_block_targets() {
    let verb = only_verb("delete {\n  file a.py\n  line\n  where|x\n}\n");
    assert_eq!(
        verb,
        Verb::Delete {
            file: file("a.py", None),
            target: Target::Line {
                where_text: "x".to_string()
            },
        }
    );
    for (word, kind) in [
        ("indent", BlockKind::Indent),
        ("brace", BlockKind::Brace),
        ("bracket", BlockKind::Bracket),
        ("paren", BlockKind::Paren),
        ("para", BlockKind::Para),
    ] {
        let source = format!("delete {{\n  file a.py\n  block {word}\n  where|x\n}}\n");
        let Verb::Delete { target, .. } = only_verb(&source) else {
            panic!("not a delete");
        };
        assert_eq!(
            target,
            Target::Block {
                kind,
                where_text: "x".to_string()
            }
        );
    }
}

#[test]
fn parses_every_insert_place() {
    let cases = [
        ("before first line\n", Place::BeforeFirstLine, None),
        ("after last line\n", Place::AfterLastLine, None),
        (
            "before line\n  where|a\n",
            Place::Before(Target::Line {
                where_text: "a".to_string(),
            }),
            None,
        ),
        (
            "after block brace\n  where|a\n",
            Place::After(Target::Block {
                kind: BlockKind::Brace,
                where_text: "a".to_string(),
            }),
            None,
        ),
        (
            "after lines 2..3\n  first|a\n  last|b\n",
            Place::After(Target::Lines {
                start: 2,
                end: 3,
                first: "a".to_string(),
                last: "b".to_string(),
            }),
            Some(4),
        ),
    ];
    for (place_text, place, version) in cases {
        let path = version.map_or("a.py".to_string(), |number| format!("a.py@v{number}"));
        let source = format!("insert {{\n  file {path}\n  {place_text}  with|x\n}}\n");
        assert_eq!(
            only_verb(&source),
            Verb::Insert {
                file: file("a.py", version),
                place,
                with: vec!["x".to_string()],
            }
        );
    }
}

#[test]
fn parses_move_with_located_and_end_destinations() {
    let verb = only_verb(
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to before line\n  to where|y\n}\n",
    );
    assert_eq!(
        verb,
        Verb::Move {
            file: file("a.py", None),
            target: Target::Line {
                where_text: "x".to_string()
            },
            to_file: file("b.py", None),
            to_place: Place::Before(Target::Line {
                where_text: "y".to_string()
            }),
        }
    );
    let Verb::Move { to_place, .. } = only_verb(
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after last line\n}\n",
    ) else {
        panic!("not a move");
    };
    assert_eq!(to_place, Place::AfterLastLine);
}

#[test]
fn parses_move_to_lines_destination_with_version() {
    let source = "move {\n  file a.py\n  line\n  where|x\n  to file b.py@v2\n  \
                  to after lines 1..2\n  to first|p\n  to last|q\n}\n";
    let Verb::Move { to_file, .. } = only_verb(source) else {
        panic!("not a move");
    };
    assert_eq!(to_file, file("b.py", Some(2)));
}

#[test]
fn parses_sub_with_all_lines_and_many_files() {
    let verb =
        only_verb("sub {\n  file a.py b.py c.py\n  all lines\n  find|x\n  with|y\n  expect 3\n}\n");
    assert_eq!(
        verb,
        Verb::Sub {
            files: vec![file("a.py", None), file("b.py", None), file("c.py", None)],
            scope: Scope::AllLines,
            find: "x".to_string(),
            with: "y".to_string(),
            expect: 3,
        }
    );
}

#[test]
fn parses_sub_scoped_to_each_target_form() {
    let scopes = [
        ("line\n  where|w\n", None),
        ("block para\n  where|w\n", None),
        ("lines 1..9\n  first|a\n  last|b\n", Some(1)),
    ];
    for (scope_text, version) in scopes {
        let path = version.map_or("a.py".to_string(), |number| format!("a.py@v{number}"));
        let source =
            format!("sub {{\n  file {path}\n  {scope_text}  find|x\n  with|\n  expect 1\n}}\n");
        let Verb::Sub { scope, with, .. } = only_verb(&source) else {
            panic!("not a sub");
        };
        assert!(matches!(scope, Scope::Target(_)));
        assert_eq!(with, "");
    }
}

#[test]
fn keeps_special_characters_in_text_exactly() {
    let text = "  a | b } \"q\" 'r' $1 ${name} $$ \\n \\\\ {  ";
    let source = format!("replace {{\n  file a.py\n  line\n  where|{text}\n  with|{text}\n}}\n");
    let Verb::Replace { target, with, .. } = only_verb(&source) else {
        panic!("not a replace");
    };
    assert_eq!(with, vec![text.to_string()]);
    assert_eq!(
        target,
        Target::Line {
            where_text: text.to_string()
        }
    );
}

#[test]
fn accepts_empty_with_text() {
    let Verb::Insert { with, .. } =
        only_verb("insert {\n  file a.py\n  after last line\n  with|\n}\n")
    else {
        panic!("not an insert");
    };
    assert_eq!(with, vec![String::new()]);
}

#[test]
fn records_statement_lines() {
    let program = parse(ALL_VERBS).unwrap();
    let lines: Vec<usize> = program
        .statements
        .iter()
        .map(|statement| statement.line)
        .collect();
    assert_eq!(lines, vec![1, 9, 15, 22, 32]);
}

#[test]
fn parses_the_examples_of_the_notation() {
    for source in [EXAMPLE_MOVE_AND_FIX, EXAMPLE_MORE, ALL_VERBS] {
        let program = parse(source).unwrap();
        assert_eq!(program.to_string(), source);
    }
    assert_eq!(parse(EXAMPLE_MOVE_AND_FIX).unwrap().statements.len(), 2);
    assert_eq!(parse(EXAMPLE_MORE).unwrap().statements.len(), 5);
}

#[test]
fn round_trips_a_generated_family_of_programs() {
    let verbs = generated_verbs();
    for verb in &verbs {
        let program = program_of(vec![verb.clone()]);
        assert_eq!(parse(&program.to_string()), Ok(program));
    }
    let program = program_of(verbs);
    assert!(program.statements.len() > 100);
    assert_eq!(parse(&program.to_string()), Ok(program));
}

#[test]
fn diagnostic_display_has_no_summary_line() {
    let error = Diagnostic::new(4, "bad").with_source("a\nb\nc\nd\n");
    assert_eq!(
        error.to_string(),
        "error: bad\n --> program:4\n  |\n4 | d\n  | ^"
    );
}

#[test]
fn rejects_empty_program() {
    rejects("", 1, "the program is empty");
    rejects("\n", 1, "the program is empty");
}

#[test]
fn rejects_unknown_verb_and_stray_lines() {
    rejects(
        "frobnicate {\n  file a\n}\n",
        1,
        "unknown verb `frobnicate`",
    );
    rejects("delete a.py\n", 1, "a statement header has no `{`");
    rejects("}\n", 1, "`}` closes no statement");
    rejects("with|x\n", 1, "a text line is outside a statement");
    let ok = "delete {\n  file a.py\n  line\n  where|x\n}\n";
    rejects(&format!("{ok}}}\n"), 6, "`}` closes no statement");
    rejects(&format!("{ok}\nextra\n"), 7, "unknown verb `extra`");
}

#[test]
fn rejects_each() {
    rejects("each {\n  file a.py\n}\n", 1, "`each` is not in v0");
    rejects(
        "delete {\n  file a.py\n  each line\n}\n",
        3,
        "`each` is not in v0",
    );
}

#[test]
fn rejects_colon_and_equals_after_field_name() {
    rejects("replace {\n  file: a.py\n}\n", 2, "  file a.py");
    rejects("replace {\n  file = a.py\n}\n", 2, "  file a.py");
    let sub = "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n  expect = 1\n}\n";
    rejects(sub, 6, "  expect 1");
    rejects(&sub.replace("expect = 1", "expect: 1"), 6, "  expect 1");
}

#[test]
fn rejects_quotes_and_missing_bar() {
    let head = "insert {\n  file a.py\n  after last line\n";
    rejects(
        &format!("{head}  with \"text\"\n}}\n"),
        4,
        "text has no quotes",
    );
    rejects(
        &format!("{head}  with \"a|b\"\n}}\n"),
        4,
        "text has no quotes",
    );
    rejects(
        &format!("{head}  with text\n}}\n"),
        4,
        "has no `|` before its text",
    );
    rejects(
        &format!("{head}  with\n}}\n"),
        4,
        "has no `|` before its text",
    );
}

#[test]
fn rejects_unknown_and_misplaced_field_lines() {
    rejects(
        "delete {\n  file a.py\n  colour red\n}\n",
        3,
        "expected `lines N..N`, `line`, `block KIND` or `region`",
    );
    rejects(
        "delete {\n  line\n  file a.py\n}\n",
        2,
        "expected `file PATH`",
    );
    rejects(
        "replace {\n  file a.py\n  line\n  where|x\n  line\n}\n",
        5,
        "expected `with|text`",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  first|x\n}\n",
        4,
        "expected `where|text`",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n  with|y\n}\n",
        5,
        "delete takes no `with|` line",
    );
    rejects(
        "delete {\n  file a.py\n  to line\n  to where|x\n}\n",
        3,
        "a `to` line outside a move statement",
    );
    rejects(
        "insert {\n  file a.py\n  before last line\n  with|x\n}\n",
        3,
        "expected `before TARGET`",
    );
    rejects(
        "insert {\n  file a.py\n  before first line\n  where|x\n  with|y\n}\n",
        4,
        "expected `with|text`",
    );
    rejects(
        "delete {\n  file a.py\n  block func\n  where|x\n}\n",
        3,
        "unknown block kind `func`",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n  where|y\n}\n",
        5,
        "expected `}`",
    );
}

#[test]
fn rejects_mode_words() {
    let head = "delete {\n  file a.py\n  line\n";
    rejects(&format!("{head}  where exact|x\n}}\n"), 4, "  where|x");
    rejects(
        &format!("{head}  where regex|x\n}}\n"),
        4,
        "has a mode word",
    );
    let sub = "sub {\n  file a.py\n  all lines\n  find regex|x\n  with|y\n  expect 1\n}\n";
    rejects(sub, 4, "  find|x");
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n  file x|y\n}\n",
        5,
        "a statement has a second `file` line",
    );
}

#[test]
fn rejects_nested_statement_and_missing_close() {
    rejects(
        "delete {\n  file a.py\n  delete {\n}\n",
        3,
        "a statement starts inside a delete statement",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n",
        1,
        "delete statement has no closing `}`",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n\nreplace {\n  file b.py\n}\n",
        5,
        "write `}` on its own line before this empty line",
    );
    rejects(
        "replace {\n  file a.py\n  line\n  where|x\n  with|y\n\n  with|z\n}\n",
        6,
        "write `}` to close the statement, or `with|` for an empty text line",
    );
    rejects(
        "delete {\n  file a.py\n\n  line\n  where|x\n}\n",
        3,
        "empty line inside a statement",
    );
}

#[test]
fn rejects_sub_without_expect() {
    let source = "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n}\n";
    rejects(source, 6, "sub has no `expect` line");
}

#[test]
fn rejects_expect_outside_sub() {
    let source = "delete {\n  file a.py\n  line\n  where|x\n  expect 1\n}\n";
    rejects(source, 5, "`expect` outside a sub statement");
    let source = "replace {\n  file a.py\n  line\n  where|x\n  with|y\n  expect 1\n}\n";
    rejects(source, 6, "`expect` outside a sub statement");
}

#[test]
fn rejects_expect_any_and_misplaced_expect() {
    let head = "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n";
    rejects(
        &format!("{head}  expect any\n}}\n"),
        6,
        "`expect any` is not in v0",
    );
    rejects(&format!("{head}  expect\n}}\n"), 6, "expected `expect N`");
    rejects(
        &format!("{head}  with|z\n  expect 1\n}}\n"),
        6,
        "sub has a second `with|` line",
    );
    rejects(
        "sub {\n  file a.py\n  all lines\n  expect 1\n}\n",
        4,
        "expected `find|text`",
    );
}

#[test]
fn rejects_missing_and_unexpected_versions() {
    let lines = "  lines 1..2\n  first|a\n  last|b\n";
    rejects(
        &format!("replace {{\n  file a.py\n{lines}  with|x\n}}\n"),
        2,
        "needs a version",
    );
    rejects(
        &format!("delete {{\n  file a.py\n{lines}}}\n"),
        2,
        "needs a version",
    );
    rejects(
        "delete {\n  file a.py@v1\n  line\n  where|x\n}\n",
        2,
        "valid only with `lines N..N`",
    );
    rejects(
        &format!(
            "insert {{\n  file a.py\n  before {}  with|x\n}}\n",
            lines.trim_start()
        ),
        2,
        "needs a version",
    );
    rejects(
        "insert {\n  file a.py@v1\n  after last line\n  with|x\n}\n",
        2,
        "valid only with",
    );
    let moved =
        "move {\n  file a.py@v1\n  line\n  where|x\n  to file b.py\n  to after last line\n}\n";
    rejects(moved, 2, "valid only with");
    let moved =
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py@v1\n  to after last line\n}\n";
    rejects(moved, 5, "valid only with");
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after lines 1..2\n  to first|a\n  to last|b\n}\n";
    rejects(moved, 5, "needs a version");
    let moved = "move {\n  file a.py\n  lines 1..2\n  first|a\n  last|b\n  to file b.py\n  to after last line\n}\n";
    rejects(moved, 2, "needs a version");
    let scoped = "sub {\n  file a.py\n  lines 1..2\n  first|a\n  last|b\n  find|x\n  with|y\n  expect 1\n}\n";
    rejects(scoped, 2, "needs a version");
    let all = "sub {\n  file a.py@v1\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n";
    rejects(all, 2, "valid only with");
}

#[test]
fn rejects_bad_numbers() {
    let lines = |range: &str| {
        format!("delete {{\n  file a.py@v1\n  lines {range}\n  first|a\n  last|b\n}}\n")
    };
    rejects(&lines("0..2"), 3, "above 0");
    rejects(&lines("01..2"), 3, "no leading zero");
    rejects(
        &lines("3..2"),
        3,
        "the first line number is above the second",
    );
    rejects(&lines("1.."), 3, "is not a span of two numbers");
    rejects(&lines("-1..2"), 3, "whole number");
    rejects(&lines("1"), 3, "is not a span of two numbers");
    rejects(&lines("99999999999999999999999..1"), 3, "whole number");
    let version = |text: &str| {
        format!("delete {{\n  file a.py@{text}\n  lines 1..2\n  first|a\n  last|b\n}}\n")
    };
    rejects(&version("v0"), 2, "above 0");
    rejects(&version("v01"), 2, "no leading zero");
    rejects(&version("3"), 2, "a version is `@v` and a number");
    let sub = |count: &str| {
        format!("sub {{\n  file a.py\n  all lines\n  find|x\n  with|y\n  expect {count}\n}}\n")
    };
    rejects(&sub("0"), 6, "above 0");
    rejects(&sub("01"), 6, "no leading zero");
    rejects(&sub("-2"), 6, "whole number");
    assert!(parse(&sub("10")).is_ok());
}

#[test]
fn rejects_empty_locating_text() {
    rejects(
        "delete {\n  file a.py\n  line\n  where|\n}\n",
        4,
        "text after `where|` is empty",
    );
    let lines = "delete {\n  file a.py@v1\n  lines 1..2\n";
    rejects(
        &format!("{lines}  first|\n  last|b\n}}\n"),
        4,
        "text after `first|`",
    );
    rejects(
        &format!("{lines}  first|a\n  last|\n}}\n"),
        5,
        "text after `last|`",
    );
    let sub = "sub {\n  file a.py\n  all lines\n  find|\n  with|y\n  expect 1\n}\n";
    rejects(sub, 4, "text after `find|`");
}

#[test]
fn rejects_bad_paths() {
    rejects("delete {\n  file\n}\n", 2, "a file line has no path");
    rejects(
        "delete {\n  file a.py b.py\n  line\n  where|x\n}\n",
        2,
        "a file line has more than one path",
    );
    let scoped = "sub {\n  file a.py b.py\n  line\n  where|x\n  find|x\n  with|y\n  expect 1\n}\n";
    rejects(scoped, 2, "a sub with a target has several paths");
    rejects(
        "delete {\n  file @v1\n  line\n  where|x\n}\n",
        2,
        "a path is empty",
    );
}

#[test]
fn keeps_at_signs_in_paths() {
    let scoped = "packages/@scope/lib/index.ts";
    let Verb::Delete { file: parsed, .. } = only_verb(&format!(
        "delete {{\n  file {scoped}\n  line\n  where|x\n}}\n"
    )) else {
        panic!("not a delete");
    };
    assert_eq!(parsed, file(scoped, None));

    let source = format!(
        "replace {{\n  file {scoped}@v3\n  lines 1..2\n  first|a\n  last|b\n  with|z\n}}\n"
    );
    let program = parse(&source).unwrap();
    let Verb::Replace { file: parsed, .. } = &program.statements[0].verb else {
        panic!("not a replace");
    };
    assert_eq!(*parsed, file(scoped, Some(3)));
    assert_eq!(parse(&program.to_string()), Ok(program));
}

#[test]
fn rejects_bad_versions_and_empty_path_with_lines_target() {
    let source =
        |path: &str| format!("delete {{\n  file {path}\n  lines 1..2\n  first|a\n  last|b\n}}\n");
    rejects(&source("a.py@v0"), 2, "whole number above 0");
    rejects(&source("a.py@v01"), 2, "whole number above 0");
    rejects(&source("a.py@vx"), 2, "needs a version");
    rejects(&source("a.py@"), 2, "needs a version");
    rejects(&source("@v3"), 2, "a path is empty");
}

#[test]
fn rejects_missing_with_lines() {
    rejects(
        "replace {\n  file a.py\n  line\n  where|x\n}\n",
        5,
        "replace has no `with|` line",
    );
    rejects(
        "insert {\n  file a.py\n  after last line\n}\n",
        4,
        "insert has no `with|` line",
    );
}

#[test]
fn rejects_move_without_destination_parts() {
    let head = "move {\n  file a.py\n  line\n  where|x\n";
    rejects(&format!("{head}}}\n"), 5, "expected `to file PATH`");
    rejects(
        &format!("{head}  to file b.py\n}}\n"),
        6,
        "expected `before TARGET`",
    );
    rejects(
        &format!("{head}  to file b.py\n  after last line\n}}\n"),
        6,
        "expected `before TARGET`",
    );
    let located = format!("{head}  to file b.py\n  to after line\n  where|y\n}}\n");
    rejects(&located, 7, "expected `to where|text`");
    rejects(
        &format!("{head}  to file a.py b.py\n  to after last line\n}}\n"),
        5,
        "a path cannot contain a space",
    );
}

#[test]
fn rejects_carriage_return() {
    rejects(
        "delete {\r\n  file a.py\r\n  line\r\n  where|x\r\n}\r\n",
        1,
        "LF",
    );
    rejects("delete {\n  file a.py\n  line\n  where|x\r\n}\n", 4, "LF");
    rejects("delete {\n  file a.py\n  line\n  where|x\n}\r", 5, "LF");
}

#[test]
fn reports_layout_mistakes_with_the_canonical_line() {
    let delete = "delete {\n  file a.py\n  line\n  where|x\n}\n";
    let two = format!("{delete}{delete}");
    let cases = [
        ("Delete {\n  file a.py\n  line\n  where|x\n}\n", 1),
        ("delete {\n\tfile a.py\n  line\n  where|x\n}\n", 2),
        ("delete {\n  file a.py\n  line\n  where|x\n}", 5),
        ("delete {\n  file a.py\n  line\n  where|x\n}\n\n", 6),
        ("\ndelete {\n  file a.py\n  line\n  where|x\n}\n", 1),
        ("delete {\n  file  a.py\n  line\n  where|x\n}\n", 2),
        ("delete {\n  file a.py\n  line\n  where |x\n}\n", 4),
        ("delete {\n  file a.py\n  line\n  where|x\n }\n", 5),
        ("delete {\n  file a.py \n  line\n  where|x\n}\n", 2),
        (two.as_str(), 6),
    ];
    for (source, line) in cases {
        rejects(source, line, "the layout is not canonical");
        let fixed = corrected(source);
        let program = parse(&fixed).unwrap();
        assert_eq!(program.to_string(), fixed);
    }
}

/// The program that a layout error asks the agent to send.
fn corrected(source: &str) -> String {
    let failure = parse(source).unwrap_err();
    assert_eq!(failure.errors.len(), 1, "{failure}");
    assert_eq!(failure.errors[0].form, Help::None);
    let Some(help) = &failure.errors[0].help else {
        panic!("no help in `{}`", failure.errors[0]);
    };
    format!("{}\n", help.lines.join("\n"))
}

#[test]
fn layout_error_has_the_exact_text_and_no_closing_note() {
    let source = "replace {\n  file f.txt\n    line\n  where|bravo\n  with|x\n}\n";
    let expected = [
        "error: the layout is not canonical",
        " --> program:3",
        "  |",
        "3 |     line",
        "  | ^^^^^^^^ write `  line`",
        "help: tx read your program as the program below; send it",
        "replace {",
        "  file f.txt",
        "  line",
        "  where|bravo",
        "  with|x",
        "}",
        "",
        "error: program rejected with 1 error; nothing staged",
    ]
    .join("\n");
    assert_eq!(parse(source).unwrap_err().to_string(), expected);
}

fn mutate_each_line(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut mutants = Vec::new();
    let mut replace_line = |index: usize, text: String| {
        let mut copy: Vec<String> = lines.iter().map(ToString::to_string).collect();
        copy[index] = text;
        let joined = copy.join("\n");
        if joined != source {
            mutants.push(joined);
        }
    };
    for (index, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let is_text = line.contains('|');
        replace_line(index, format!(" {line}"));
        if let Some(rest) = line.strip_prefix("  ") {
            replace_line(index, format!("\t{rest}"));
            replace_line(index, rest.to_string());
        }
        if !is_text {
            replace_line(index, format!("{line} "));
            replace_line(index, line.replacen(' ', "  ", 1));
        }
        let mut chars = line.trim_start().chars();
        let leading = line.len() - line.trim_start().len();
        if let Some(first) = chars.next().filter(|first| first.is_alphabetic()) {
            let upper: String = first.to_uppercase().chain(chars).collect();
            replace_line(index, format!("{}{upper}", &line[..leading]));
        }
    }
    mutants
}

#[test]
fn rejects_single_mutations_of_canonical_programs() {
    for source in [ALL_VERBS, EXAMPLE_MORE, EXAMPLE_MOVE_AND_FIX] {
        assert!(parse(source).is_ok());
        for mutant in mutate_each_line(source) {
            let Err(failure) = parse(&mutant) else {
                panic!("accepted mutant:\n{mutant}");
            };
            if failure.errors[0].form == Help::None {
                assert_eq!(corrected(&mutant), source, "mutant:\n{mutant}");
            }
        }
    }
}

#[test]
fn rejects_blank_line_mutations_and_line_end_mutations() {
    let blank_positions: Vec<usize> = ALL_VERBS
        .split('\n')
        .enumerate()
        .filter(|(_, line)| line.is_empty())
        .map(|(index, _)| index)
        .collect();
    let lines: Vec<&str> = ALL_VERBS.split('\n').collect();
    for position in blank_positions
        .iter()
        .copied()
        .filter(|&index| index + 1 < lines.len())
    {
        let mut removed = lines.clone();
        removed.remove(position);
        assert!(
            parse(&removed.join("\n")).is_err(),
            "missing blank at {position}"
        );
        let mut doubled = lines.clone();
        doubled.insert(position, "");
        assert!(
            parse(&doubled.join("\n")).is_err(),
            "double blank at {position}"
        );
    }
    assert!(parse(ALL_VERBS.trim_end_matches('\n')).is_err());
    assert!(parse(&format!("{ALL_VERBS}\n")).is_err());
    assert!(parse(&ALL_VERBS.replace('\n', "\r\n")).is_err());
}

fn failure_of(source: &str) -> ParseFailure {
    let Err(failure) = parse(source) else {
        panic!("accepted a program that must fail:\n{source}");
    };
    failure
}

fn error_lines(source: &str) -> Vec<usize> {
    let mut lines = Vec::new();
    for error in failure_of(source).errors {
        lines.push(error.line);
    }
    lines
}

fn count(text: &str, part: &str) -> usize {
    text.matches(part).count()
}

const GOOD: &str = "delete {\n  file a.py\n  line\n  where|x\n}\n";
const BAD_BLOCK: &str = "delete {\n  file a.py\n  block function\n  where|x\n}\n";
const BAD_SUB: &str = "sub {\n  file a.py\n  find|x\n  with|y\n  expect 1\n}\n";
const BAD_REPLACE: &str = "replace {\n  file a.py\n  line\n  where|x\n}\n";

#[test]
fn reports_one_error_for_each_statement() {
    let source = format!("{BAD_BLOCK}\n{GOOD}\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![3, 15]);
    let source = format!("{BAD_BLOCK}\n{BAD_SUB}\n{BAD_REPLACE}");
    assert_eq!(error_lines(&source), vec![3, 9, 18]);
    let failure = failure_of(&source);
    assert_eq!(failure.errors[0].form, Help::Form("delete"));
    assert_eq!(failure.errors[1].form, Help::Form("sub"));
    assert_eq!(failure.errors[2].form, Help::Form("replace"));
}

#[test]
fn reports_one_error_for_a_statement_with_two_mistakes() {
    let source = "delete {\n  file a.py\n  block function\n  where|x\n  with|y\n}\n";
    assert_eq!(error_lines(source), vec![3]);
}

#[test]
fn good_statements_alone_have_no_failure() {
    assert!(parse(&format!("{GOOD}\n{GOOD}")).is_ok());
}

#[test]
fn recovers_after_an_error_on_the_close_line() {
    // The error is on the `}` of the first statement. The scan must not
    // skip the next close line.
    let source = format!("{BAD_REPLACE}\n{BAD_REPLACE}");
    assert_eq!(error_lines(&source), vec![5, 11]);
    let source = format!("{BAD_REPLACE}\n{GOOD}\n{BAD_REPLACE}");
    assert_eq!(error_lines(&source), vec![5, 17]);
}

#[test]
fn recovers_at_the_next_header_when_the_close_line_is_missing() {
    let source = "delete {\n  file a.py\n  line\n  where|x\n\
                  delete {\n  file b.py\n  line\n  where|y\n  with|z\n}\n";
    assert_eq!(error_lines(source), vec![5, 9]);
    let source = format!("delete {{\n  file a.py\n  line\n  where|x\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![5, 7]);
}

#[test]
fn recovers_at_a_header_after_a_skipped_stray_line() {
    let source = "delete {\n  file a.py\n  colour red\n  where|x\nsub {\n  file a.py\n}\n";
    assert_eq!(error_lines(source), vec![3, 7]);
}

#[test]
fn recovers_after_an_error_in_the_header() {
    let source = format!("frobnicate {{\n  file a.py\n}}\n\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![1, 7]);
    let source = format!("{GOOD}}}\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![6, 9]);
}

#[test]
fn a_split_header_brace_is_not_a_header() {
    let source = "delete\n{\n  file a.py\n  line\n  where|x\n}\n";
    assert_eq!(error_lines(source), vec![1]);
}

#[test]
fn a_with_text_of_a_brace_is_not_a_close_line() {
    // `with|}` trims to `with|}`, so the scan goes on to the real `}`.
    let source = format!("delete {{\n  file a.py\n  line\n  where|x\n  with|}}\n}}\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![5, 9]);
    // A real close line directly before the error line ends the scan.
    let source = format!("replace {{\n  file a.py\n  line\n  where|}}\n}}\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![5, 8]);
}

#[test]
fn an_indented_brace_line_is_a_close_line() {
    let source = format!("delete {{\n  file a.py\n  colour\n  }}\n{BAD_SUB}");
    assert_eq!(error_lines(&source), vec![3, 7]);
}

#[test]
fn carriage_return_and_empty_program_stay_single_errors() {
    let failure = failure_of("delete {\r\n}\r\n");
    assert_eq!(failure.errors.len(), 1);
    assert_eq!(failure.errors[0].form, Help::None);
    let failure = failure_of("\n\n");
    assert_eq!(failure.errors.len(), 1);
    assert_eq!(failure.errors[0].line, 1);
    assert_eq!(failure.errors[0].form, Help::Verbs);
}

#[test]
fn display_lists_errors_then_forms_then_parts() {
    let source = format!("{BAD_BLOCK}\n{BAD_SUB}");
    let text = failure_of(&source).to_string();
    assert!(
        text.starts_with("error: unknown block kind `function`\n --> program:3\n"),
        "{text}"
    );
    let second = "\n\nerror: expected `all lines`, `lines N..N`, `line`, `block KIND` or `region`\n --> program:9\n";
    assert!(text.contains(second), "{text}");
    assert!(!text.ends_with('\n'));
    let delete_form =
        text.find("\n\nnote: the form of delete\n  delete {\n    file PATH\n    TARGET\n  }");
    let sub_form = text.find("\n\nnote: the form of sub\n  sub {\n    file PATH\n    SCOPE\n");
    let scope = text.find("\n\nSCOPE is one of:\n");
    let target = text.find("\n\nTARGET is one of:\n");
    let order = [delete_form, sub_form, scope, target];
    assert!(order.iter().all(Option::is_some), "{text}");
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
    assert_eq!(count(&text, "PLACE is one of:"), 0);
    assert_eq!(count(&text, "SCOPE is one of:"), 1);
    assert_eq!(count(&text, "TARGET is one of:"), 1);
    assert_eq!(count(&text, "the verbs are"), 0);
    assert_eq!(count(&text, "note: the form of"), 2);
    assert!(text.ends_with("\n\nerror: program rejected with 2 errors; nothing staged"));
}

#[test]
fn display_shows_each_form_once_and_in_order_of_first_error() {
    let source = format!("{BAD_SUB}\n{BAD_BLOCK}\n{BAD_SUB}");
    let text = failure_of(&source).to_string();
    assert_eq!(count(&text, "note: the form of sub\n"), 1);
    assert_eq!(count(&text, "note: the form of delete\n"), 1);
    assert!(text.find("note: the form of sub") < text.find("note: the form of delete"));
    assert_eq!(count(&text, "TARGET is one of:"), 1);
    assert!(text.ends_with("program rejected with 3 errors; nothing staged"));
}

#[test]
fn display_shows_the_place_definition_for_insert_and_move() {
    let insert = "insert {\n  file a.py\n  at end\n  with|x\n}\n";
    let text = failure_of(insert).to_string();
    assert_eq!(count(&text, "note: the form of insert\n"), 1);
    assert_eq!(count(&text, "PLACE is one of:"), 1);
    assert_eq!(count(&text, "TARGET is one of:"), 1);
    assert_eq!(count(&text, "SCOPE is one of:"), 0);
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to end\n}\n";
    let text = failure_of(moved).to_string();
    assert!(text.contains("note: the form of move\n  move {\n    file PATH\n    TARGET\n"));
    assert_eq!(count(&text, "PLACE is one of:"), 1);
    assert!(text.find("PLACE is one of:") < text.find("TARGET is one of:"));
}

#[test]
fn display_of_delete_has_no_place_or_scope_definition() {
    let text = failure_of(BAD_BLOCK).to_string();
    assert_eq!(count(&text, "PLACE is one of:"), 0);
    assert_eq!(count(&text, "SCOPE is one of:"), 0);
    assert_eq!(count(&text, "TARGET is one of:"), 1);
}

const VERBS_NOTE: &str = "note: the verbs are replace, delete, insert, move, and sub; tx exec --help prints the notation";

#[test]
fn display_has_a_verbs_note_for_an_unknown_verb_and_an_empty_program() {
    for source in ["frobnicate {\n  file a.py\n}\n", "frobnicate\n", "", "\n\n"] {
        let text = failure_of(source).to_string();
        let tail = format!("\n\n{VERBS_NOTE}\n\nerror: program rejected with");
        assert!(text.contains(&tail), "{text}");
        assert_eq!(count(&text, "note: the form of"), 0);
        assert_eq!(count(&text, "is one of:"), 0);
    }
}

#[test]
fn display_has_no_verbs_note_for_a_line_that_is_no_verb_at_all() {
    let sources = [
        "peek {\n  file a.py\n}\n",
        "}\n",
        "```\n",
        "# a comment\n",
        "[{\"op\": 1}]\n",
        "tx peek a.py\n",
        "where|x\n",
        "append {\n}\n",
        "delete {\r\n}\r\n",
    ];
    for source in sources {
        let text = failure_of(source).to_string();
        assert_eq!(count(&text, "the verbs are"), 0, "{text}");
    }
}

#[test]
fn display_has_one_verbs_note_for_several_unknown_verbs() {
    let text = failure_of("peek {\n}\n\nread {\n}\n").to_string();
    assert_eq!(count(&text, "note: the verbs are"), 1);
    assert!(text.starts_with("error: `peek` is a tx command"));
}

#[test]
fn display_mixes_forms_and_the_verbs_note() {
    let source = format!("frobnicate {{\n}}\n\n{BAD_BLOCK}");
    let text = failure_of(&source).to_string();
    assert_eq!(count(&text, "note: the form of delete\n"), 1);
    assert_eq!(count(&text, "note: the verbs are"), 1);
    assert!(text.ends_with("\n\nerror: program rejected with 2 errors; nothing staged"));
}

#[test]
fn display_of_a_known_verb_header_without_brace_shows_its_form() {
    let text = failure_of("delete a.py\n").to_string();
    assert!(text.contains("note: the form of delete\n"), "{text}");
    assert_eq!(count(&text, "the verbs are"), 0);
}

#[test]
fn a_diagnostic_with_help_lines_adds_no_closing_note() {
    let text = failure_of("replace {\n  file: a.py\n}\n").to_string();
    assert_eq!(count(&text, "note: the form of"), 0);
    assert_eq!(count(&text, "the verbs are"), 0);
    let text = failure_of("append {\n}\n").to_string();
    assert_eq!(count(&text, "the verbs are"), 0);
}

#[test]
fn layout_error_has_no_closing_note() {
    let text = parse("Delete {\n  file a.py\n  line\n  where|x\n}\n")
        .unwrap_err()
        .to_string();
    assert!(
        text.ends_with("  where|x\n}\n\nerror: program rejected with 1 error; nothing staged"),
        "{text}"
    );
    for part in ["note:", "is one of:"] {
        assert_eq!(count(&text, part), 0, "{text}");
    }
}

#[test]
fn tolerant_errors_come_before_the_layout_check() {
    // The layout is also bad, but the parse error is the one to fix.
    let source = "Delete {\n file a.py\n block function\n where|x\n}\n";
    let failure = failure_of(source);
    assert_eq!(failure.errors.len(), 1);
    assert!(failure.errors[0].to_string().contains("unknown block kind"));
}

#[test]
fn corrected_program_of_a_bad_layout_parses() {
    let source = "SUB {\n    file a.py   b.py\n all lines\n  find|x\n\twith|y\n  EXPECT  2\n}\n\n\n\
                  delete {\n  file a.py\n  line\n  where|x\n}";
    let fixed = corrected(source);
    let program = parse(&fixed).unwrap();
    assert_eq!(program.statements.len(), 2);
    assert!(fixed.ends_with("}\n"));
}

#[test]
fn rejects_field_and_text_on_one_line() {
    let head = "delete {\n  file a.py\n";
    let source = format!("{head}  line where|bravo\n}}\n");
    let expected = [
        "error: each field has its own line",
        " --> program:3",
        "  |",
        "3 |   line where|bravo",
        "  |        ^^^^^^^^^^^",
        "help: write",
        "  line",
        "  where|bravo",
    ]
    .join("\n");
    assert_eq!(first_text(&source), expected);
    let cases = [
        (
            "insert {\n  file a.py\n  after line where|x\n  with|y\n}\n",
            "  after line\n  where|x",
        ),
        (
            "delete {\n  file a.py\n  block indent where|def f(\n}\n",
            "  block indent\n  where|def f(",
        ),
        (
            "delete {\n  file a.py@v1\n  lines 1..2 first|a\n  last|b\n}\n",
            "  lines 1..2\n  first|a",
        ),
        (
            "sub {\n  file a.py\n  all lines find|x\n  with|y\n  expect 1\n}\n",
            "  all lines\n  find|x",
        ),
        (
            "insert {\n  file a.py\n  after last line with|x\n}\n",
            "  after last line\n  with|x",
        ),
    ];
    for (source, lines) in cases {
        assert_eq!(first_message(source), "each field has its own line");
        assert!(first_text(source).ends_with(&format!("help: write\n{lines}")));
    }
}

#[test]
fn rejects_field_and_text_on_one_line_in_a_move_destination() {
    let source =
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after line where|y\n}\n";
    assert_eq!(first_message(source), "each field has its own line");
    assert!(first_text(source).ends_with("help: write\n  to after line\n  to where|y"));
}

#[test]
fn keeps_other_text_line_messages() {
    let head = "delete {\n  file a.py\n";
    rejects(
        &format!("{head}  line where x|bravo\n}}\n"),
        3,
        "is not a text line",
    );
    rejects(
        &format!("{head}  line wher|bravo\n}}\n"),
        3,
        "is not a text line",
    );
    rejects(&format!("{head}  line| x\n}}\n"), 3, "is not a text line");
}

#[test]
fn rejects_a_line_number_in_a_place() {
    let place = |text: &str| format!("insert {{\n  file a.py\n  {text}\n  with|x\n}}\n");
    let source = place("after line 2");
    assert_eq!(first_message(&source), "a place has no line number");
    let expected = [
        "error: a place has no line number",
        " --> program:3",
        "  |",
        "3 |   after line 2",
        "  |              ^",
        "note: to name a span from a read, write this instead",
        "  after lines 2..2",
        "  first|TEXT",
        "  last|TEXT",
        "help: write",
        "  after line",
        "  where|TEXT",
    ]
    .join("\n");
    assert_eq!(first_text(&source), expected);
    let text = first_text(&place("before line 10"));
    assert!(text.contains("\n  before lines 10..10\n"), "{text}");
    assert!(
        text.ends_with("help: write\n  before line\n  where|TEXT"),
        "{text}"
    );
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after line 4\n}\n";
    let text = first_text(moved);
    assert!(text.contains("\n  to after lines 4..4\n  to first|TEXT\n  to last|TEXT\n"));
    assert!(
        text.ends_with("help: write\n  to after line\n  to where|TEXT"),
        "{text}"
    );
    rejects(&place("after line x"), 3, "expected `before TARGET`");
    rejects(&place("after line"), 4, "expected `where|text`");
}

#[test]
fn rejects_a_line_number_in_a_target() {
    let sources = [
        "replace {\n  file a.py\n  line 5\n  with|x\n}\n",
        "delete {\n  file a.py\n  line 5\n}\n",
        "sub {\n  file a.py\n  line 5\n  find|x\n  with|y\n  expect 1\n}\n",
    ];
    for source in sources {
        assert_eq!(first_message(source), "`line` takes no number");
        let text = first_text(source);
        assert!(
            text.contains("\n  lines 5..5\n  first|TEXT\n  last|TEXT\n"),
            "{text}"
        );
        assert!(
            text.ends_with("help: write\n  line\n  where|TEXT"),
            "{text}"
        );
    }
    rejects(
        "delete {\n  file a.py\n  line 5x\n}\n",
        3,
        "expected `lines N..N`",
    );
    rejects(
        "delete {\n  file a.py\n  line five\n}\n",
        3,
        "expected `lines N..N`",
    );
}

#[test]
fn explains_lines_without_first_and_line_without_where() {
    let lines_hint = "help: write `first|TEXT` and `last|TEXT` with text from the first and the \
                      last line of the span";
    let source = "delete {\n  file a.py@v1\n  lines 2..3\n  where|x\n}\n";
    let expected = [
        "error: expected `first|text`",
        " --> program:4",
        "  |",
        "4 |   where|x",
        "  |   ^^^^^^^ found this line",
        lines_hint,
    ]
    .join("\n");
    assert_eq!(first_text(source), expected);
    let source = "delete {\n  file a.py@v1\n  lines 2..3\n}\n";
    rejects(source, 4, lines_hint);
    let where_hint = "help: write `where|TEXT` with the text that the line contains";
    let source = "delete {\n  file a.py\n  line\n  first|x\n}\n";
    rejects(source, 4, "expected `where|text`");
    rejects(source, 4, where_hint);
    let source = "delete {\n  file a.py\n  block brace\n}\n";
    rejects(source, 4, where_hint);
    let moved =
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after line\n  where|y\n}\n";
    rejects(moved, 7, where_hint);
}

#[test]
fn hints_are_only_on_expected_messages() {
    let source = "delete {\n  file a.py\n  line\n  where|\n}\n";
    let failure = failure_of(source);
    assert!(
        !failure.errors[0]
            .to_string()
            .contains("write `where|TEXT` with")
    );
    let source = "delete {\n  file a.py\n  line\n\n}\n";
    let failure = failure_of(source);
    assert!(
        !failure.errors[0]
            .to_string()
            .contains("write `where|TEXT` with")
    );
}

#[test]
fn keeps_the_messages_for_a_place_word_and_a_split_brace() {
    for word in ["at end", "end", "append", "top"] {
        let source = format!("insert {{\n  file a.py\n  {word}\n  with|x\n}}\n");
        rejects(&source, 3, "expected `before TARGET`");
    }
    rejects(
        "delete\n{\n  file a.py\n}\n",
        1,
        "a statement header has no `{`",
    );
}

// The reference.

fn example_of(text: &str) -> String {
    let mut example = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line == "  TX" {
            break;
        }
        if inside {
            example.push_str(line.strip_prefix("  ").unwrap_or(line));
            example.push('\n');
        }
        if line.starts_with("  tx exec ") {
            inside = true;
        }
    }
    example
}

#[test]
fn the_example_in_the_reference_parses() {
    let example = example_of(&reference());
    let program = parse(&example).unwrap();
    assert_eq!(program.statements.len(), 2);
    assert_eq!(program.to_string(), example);
}

#[test]
fn the_reference_has_a_plain_layout() {
    let text = reference();
    assert!(text.ends_with("shell changes $ and backslashes.\n"));
    assert!(!text.ends_with("\n\n"));
    assert!(!text.contains('\u{2014}'));
    for line in text.lines() {
        assert_eq!(line, line.trim_end(), "trailing space in `{line}`");
    }
}

#[test]
fn the_reference_names_every_verb_and_block_kind() {
    let text = reference();
    for verb in ["replace", "delete", "insert", "move", "sub"] {
        assert!(text.contains(&format!("\n{verb}: ")), "no entry for {verb}");
        assert!(
            text.contains(&format!("\n  {verb} {{\n")),
            "no form for {verb}"
        );
    }
    for kind in [
        BlockKind::Indent,
        BlockKind::Brace,
        BlockKind::Bracket,
        BlockKind::Paren,
        BlockKind::Para,
    ] {
        assert!(text.contains(kind.keyword()), "no {}", kind.keyword());
    }
    for part in ["TARGET", "PLACE", "SCOPE"] {
        assert!(text.contains(&format!("\n{part} is one of:\n")));
    }
}

fn target_alternatives() -> Vec<(Vec<&'static str>, bool)> {
    let mut targets = vec![
        (vec!["line", "where|x"], false),
        (vec!["lines 2..3", "first|a", "last|b"], true),
    ];
    for kind in ["indent", "brace", "bracket", "paren", "para"] {
        targets.push((vec![kind_line(kind), "where|x"], false));
    }
    targets
}

fn kind_line(kind: &str) -> &'static str {
    match kind {
        "indent" => "block indent",
        "brace" => "block brace",
        "bracket" => "block bracket",
        "paren" => "block paren",
        _ => "block para",
    }
}

fn place_alternatives(to: bool) -> Vec<(Vec<String>, bool)> {
    let prefix = if to { "to " } else { "" };
    let mut places = Vec::new();
    for fixed in ["before first line", "after last line"] {
        places.push((vec![format!("{prefix}{fixed}")], false));
    }
    for word in ["before", "after"] {
        for (target, versioned) in target_alternatives() {
            let mut lines = vec![format!("{prefix}{word} {}", target[0])];
            for line in &target[1..] {
                lines.push(format!("{prefix}{line}"));
            }
            places.push((lines, versioned));
        }
    }
    places
}

fn scope_alternatives() -> Vec<(Vec<String>, bool)> {
    let mut scopes = vec![(vec!["all lines".to_string()], false)];
    for (target, versioned) in target_alternatives() {
        let mut lines = Vec::new();
        for line in target {
            lines.push(line.to_string());
        }
        scopes.push((lines, versioned));
    }
    scopes
}

fn path_for(versioned: bool) -> &'static str {
    if versioned { "a.py@v1" } else { "a.py" }
}

/// Fill the placeholders of a form with sample values. Each alternative
/// is a list of lines and says whether it needs a versioned path.
struct Fill {
    target: (Vec<String>, bool),
    place: (Vec<String>, bool),
    scope: (Vec<String>, bool),
}

fn fill_form(form: &str, fill: &Fill) -> String {
    let lines: Vec<&str> = form.lines().collect();
    let mut program = String::new();
    for (index, line) in lines.iter().enumerate() {
        let field = line.trim();
        let next = lines.get(index + 1).map_or("", |next| next.trim());
        let versioned = match next {
            "TARGET" => fill.target.1,
            "PLACE" | "to PLACE" => fill.place.1,
            "SCOPE" => fill.scope.1,
            _ => false,
        };
        let replacement: Vec<String> = match field {
            "file PATH" => vec![format!("file {}", path_for(versioned))],
            "to file PATH" => vec![format!("to file b/{}", path_for(versioned))],
            "TARGET" => fill.target.0.clone(),
            "PLACE" | "to PLACE" => fill.place.0.clone(),
            "SCOPE" => fill.scope.0.clone(),
            "with|TEXT" => vec!["with|x".to_string()],
            "find|PATTERN" => vec!["find|a.c".to_string()],
            "expect N" => vec!["expect 1".to_string()],
            other => vec![other.to_string()],
        };
        for text in replacement {
            let indent = if field == "VERB {" || !line.starts_with(' ') {
                ""
            } else {
                "  "
            };
            program.push_str(indent);
            program.push_str(&text);
            program.push('\n');
        }
    }
    program
}

fn owned(alternatives: Vec<(Vec<&'static str>, bool)>) -> Vec<(Vec<String>, bool)> {
    let mut result = Vec::new();
    for (lines, versioned) in alternatives {
        let mut texts = Vec::new();
        for line in lines {
            texts.push(line.to_string());
        }
        result.push((texts, versioned));
    }
    result
}

fn unused() -> (Vec<String>, bool) {
    (vec!["UNUSED".to_string()], false)
}

#[test]
fn every_form_with_every_alternative_parses() {
    let mut parsed = 0;
    for entry in &crate::reference::VERB_TABLE {
        let uses = |part: &str| entry.parts.contains(&part);
        let targets = if uses("TARGET") {
            owned(target_alternatives())
        } else {
            vec![unused()]
        };
        let places = if uses("PLACE") {
            place_alternatives(entry.name == "move")
        } else {
            vec![unused()]
        };
        let scopes = if uses("SCOPE") {
            scope_alternatives()
        } else {
            vec![unused()]
        };
        for target in &targets {
            for place in &places {
                for scope in &scopes {
                    let fill = Fill {
                        target: target.clone(),
                        place: place.clone(),
                        scope: scope.clone(),
                    };
                    let source = fill_form(entry.form, &fill);
                    let program =
                        parse(&source).unwrap_or_else(|failure| panic!("{failure}\n{source}"));
                    assert_eq!(program.to_string(), source);
                    parsed += 1;
                }
            }
        }
    }
    assert!(parsed > 100);
}

#[test]
fn a_form_with_a_part_of_another_kind_does_not_parse() {
    let delete = crate::reference::verb_entry("delete").unwrap();
    let fill = Fill {
        target: (vec!["after last line".to_string()], false),
        place: unused(),
        scope: unused(),
    };
    assert!(parse(&fill_form(delete.form, &fill)).is_err());
    let insert = crate::reference::verb_entry("insert").unwrap();
    let fill = Fill {
        target: unused(),
        place: (vec!["line".to_string(), "where|x".to_string()], false),
        scope: unused(),
    };
    assert!(parse(&fill_form(insert.form, &fill)).is_err());
}

#[test]
fn the_parts_of_each_form_match_its_placeholders() {
    for entry in &crate::reference::VERB_TABLE {
        let mut placeholders = Vec::new();
        for line in entry.form.lines() {
            for part in ["TARGET", "PLACE", "SCOPE"] {
                if line.trim() == part || line.trim() == format!("to {part}") {
                    placeholders.push(part);
                }
            }
        }
        assert_eq!(placeholders, entry.parts, "{}", entry.name);
    }
}

#[test]
fn the_reference_shows_each_form_of_the_table() {
    let text = reference();
    for entry in &crate::reference::VERB_TABLE {
        let mut block = String::new();
        for line in entry.form.lines() {
            block.push_str("  ");
            block.push_str(line);
            block.push('\n');
        }
        assert!(text.contains(&block), "{block}");
    }
}

#[test]
fn target_line_counts_follow_the_form() {
    assert_eq!(lines_target().line_count(), 3);
    assert_eq!(lines_target().where_offset(), None);
    for target in all_targets().into_iter().skip(1) {
        if matches!(target, Target::Region { .. }) {
            assert_eq!(target.line_count(), 3, "{target:?}");
            assert_eq!(target.where_offset(), None, "{target:?}");
            continue;
        }
        assert_eq!(target.line_count(), 2, "{target:?}");
        assert_eq!(target.where_offset(), Some(1), "{target:?}");
    }
}

#[test]
fn place_and_scope_line_counts_follow_the_form() {
    assert_eq!(Place::BeforeFirstLine.line_count(), 1);
    assert_eq!(Place::AfterLastLine.line_count(), 1);
    assert_eq!(Place::BeforeFirstLine.target(), None);
    assert_eq!(Place::After(lines_target()).line_count(), 3);
    assert_eq!(
        Place::Before(lines_target()).target(),
        Some(&lines_target())
    );
    let located = Target::Line {
        where_text: "x".to_string(),
    };
    assert_eq!(Place::Before(located.clone()).line_count(), 2);
    assert_eq!(Scope::AllLines.line_count(), 1);
    assert_eq!(Scope::Target(located).line_count(), 2);
    assert_eq!(Scope::Target(lines_target()).line_count(), 3);
}

/// Check the lines of a target that starts at index `head` of the print.
fn assert_target_layout(printed: &[&str], head: usize, target: &Target, prefix: &str) {
    let locator = |index: usize| printed[index].trim_start().trim_start_matches(prefix);
    if let Some(offset) = target.where_offset() {
        assert!(locator(head + offset).starts_with("where|"));
    } else if let Target::Region { .. } = target {
        assert!(locator(head + 1).starts_with("from|"));
        assert!(locator(head + 2).starts_with("until|"));
    } else {
        assert!(locator(head + 1).starts_with("first|"));
        assert!(locator(head + 2).starts_with("last|"));
    }
    let next = printed[head + target.line_count()].trim_start();
    for name in ["where|", "first|", "last|", "from|", "until|"] {
        assert!(!next.starts_with(name), "{next}");
    }
}

fn assert_place_layout(printed: &[&str], head: usize, place: &Place, prefix: &str) {
    if let Some(target) = place.target() {
        assert_target_layout(printed, head, target, prefix);
    } else {
        let edge = printed[head];
        assert!(edge.contains(" first line") || edge.contains(" last line"));
    }
}

#[test]
fn line_counts_match_the_printed_layout_of_every_verb() {
    let program = program_of(generated_verbs());
    let text = program.to_string();
    let printed: Vec<&str> = text.lines().collect();
    for statement in &program.statements {
        let top = statement.line - 1;
        assert_eq!(
            printed[top + 1].trim_start().split(' ').next(),
            Some("file")
        );
        match &statement.verb {
            Verb::Replace { target, .. } | Verb::Delete { target, .. } => {
                assert_target_layout(&printed, top + 2, target, "");
            }
            Verb::Insert { place, .. } => {
                assert_place_layout(&printed, top + 2, place, "");
                let next = printed[top + 2 + place.line_count()].trim_start();
                assert!(next.starts_with("with|"), "{next}");
            }
            Verb::Move {
                target, to_place, ..
            } => {
                assert_target_layout(&printed, top + 2, target, "");
                let to_file = top + 2 + target.line_count();
                assert!(printed[to_file].trim_start().starts_with("to file "));
                assert_place_layout(&printed, to_file + 1, to_place, "to ");
                assert_eq!(printed[to_file + 1 + to_place.line_count()], "}");
            }
            Verb::Sub { scope, .. } => {
                if let Scope::Target(target) = scope {
                    assert_target_layout(&printed, top + 2, target, "");
                }
                let find = top + 2 + scope.line_count();
                assert!(printed[find].trim_start().starts_with("find|"));
                assert!(printed[find + 1].trim_start().starts_with("with|"));
                assert!(printed[find + 2].trim_start().starts_with("expect "));
            }
        }
    }
}

/// The headline of the first error.
fn first_message(source: &str) -> String {
    failure_of(source).errors[0].headline.clone()
}

/// The full text of the first error, without the closing notes.
fn first_text(source: &str) -> String {
    failure_of(source).errors[0].to_string()
}

fn ok_delete_with(field: &str) -> String {
    format!("delete {{\n  file a.py\n{field}\n}}\n")
}

#[test]
fn a_version_without_v_gets_the_exact_suggestion() {
    let lines = "  lines 1..2\n  first|a\n  last|b\n";
    let source = format!("delete {{\n  file a.py@2\n{lines}}}\n");
    let expected = [
        "error: a version is `@v` and a number",
        " --> program:2",
        "  |",
        "2 |   file a.py@2",
        "  |            ^^",
        "help: write",
        "  file a.py@v2",
    ]
    .join("\n");
    assert_eq!(first_text(&source), expected);
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py@7\n  to after lines 1..2\n  \
                 to first|a\n  to last|b\n}\n";
    assert_eq!(first_message(moved), "a version is `@v` and a number");
    assert!(first_text(moved).ends_with("help: write\n  to file b.py@v7"));
}

#[test]
fn a_version_without_v_stays_a_path_for_line_and_block_targets() {
    for target in ["line", "block indent"] {
        let source = format!("delete {{\n  file a.py@2\n  {target}\n  where|x\n}}\n");
        let program = parse(&source).unwrap();
        let Verb::Delete { file: parsed, .. } = &program.statements[0].verb else {
            panic!("not a delete");
        };
        assert_eq!(*parsed, file("a.py@2", None));
    }
    let lines = "  lines 1..2\n  first|a\n  last|b\n";
    let plain = format!("delete {{\n  file a.py\n{lines}}}\n");
    rejects(&plain, 2, "  file a.py@vN");
    let word = format!("delete {{\n  file a.py@vx\n{lines}}}\n");
    rejects(&word, 2, "  file a.py@vx@vN");
}

#[test]
fn classifies_top_level_lines_before_the_unknown_verb_message() {
    let fence = (
        "the program has a markdown fence",
        "remove this line; send the program as plain text, with no markdown fence",
    );
    let comment = (
        "the notation has no comments",
        "remove this line; give the reason with `tx exec --intent TEXT`",
    );
    let json = (
        "this is JSON, not a program",
        "write statements such as `delete {`",
    );
    let shell = (
        "this is a shell line, not a statement",
        "send only the program on stdin",
    );
    let stray = (
        "a text line is outside a statement",
        "put this line before the `}` of its statement",
    );
    let cases = [
        ("```text\n", fence),
        (
            "1|delete {\n",
            (
                "a line starts with a line number",
                "remove the `1|` before the text",
            ),
        ),
        (
            "  12|delete {\n",
            (
                "a line starts with a line number",
                "remove the `12|` before the text",
            ),
        ),
        ("# why\n", comment),
        ("// why\n", comment),
        ("-- why\n", comment),
        ("/* why */\n", comment),
        ("[1, 2]\n", json),
        ("{\"ops\": []}\n", json),
        ("tx exec\n", shell),
        ("TX\n", shell),
        ("EOF\n", shell),
        ("Tx peek a.py\n", shell),
        ("with|x\n", stray),
        ("to where|x\n", stray),
        ("Last|x\n", stray),
    ];
    for (source, (headline, help)) in cases {
        assert_eq!(first_message(source), headline, "for {source:?}");
        let text = first_text(source);
        assert!(text.ends_with(&format!("help: {help}")), "{text}");
    }
}

#[test]
fn top_level_classes_keep_valid_and_other_lines_as_before() {
    let unknown = "unknown verb `frobnicate`";
    assert_eq!(first_message("frobnicate {\n  file a\n}\n"), unknown);
    let text = first_text("frobnicate {\n  file a\n}\n");
    assert!(text.contains("^^^^^^^^^^ not a verb"), "{text}");
    assert!(
        text.ends_with("help: write one verb of the notation, then ` {`"),
        "{text}"
    );
    assert_eq!(first_message("DELETE\n"), "a statement header has no `{`");
    assert!(
        first_text("DELETE\n").ends_with("help: write `delete {`, then one field on each line")
    );
    assert_eq!(first_message("A\n"), "unknown verb `a`");
    assert_eq!(first_message("{\n"), "`{` is not on the verb line");
    assert!(first_message("txt\n").starts_with("unknown verb `txt`"));
    assert!(first_message("1 delete {\n").starts_with("unknown verb `1 delete`"));
    assert!(first_message("#!\n").contains("no comments"));
    assert!(parse("DELETE {\n  file a.py\n  line\n  where|x\n}\n").is_err());
    assert!(parse("delete {\n  file a.py\n  line\n  where|x\n}\n").is_ok());
}

#[test]
fn reports_a_whole_statement_on_one_line_with_the_verb_form() {
    let source = "delete { file f.txt line where|bravo }\n";
    let failure = failure_of(source);
    assert_eq!(
        failure.errors[0].headline,
        "a statement has more than one field on its line"
    );
    assert_eq!(
        failure.errors[0].help.as_ref().unwrap().text,
        "write `delete {`, then one field on each line, then `}`"
    );
    assert_eq!(failure.errors[0].form, Help::Form("delete"));
    assert!(
        failure
            .to_string()
            .contains("\n\nnote: the form of delete\n")
    );
    assert!(!failure.to_string().contains("the verbs are"));
    let upper = first_text("Replace { file f.txt }\n");
    assert!(upper.contains("`replace {`"));
    // A header alone, with nothing after the brace, is not a one-line statement.
    assert!(parse("sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n").is_ok());
    assert_eq!(
        first_message("frobnicate { x }\n"),
        "unknown verb `frobnicate`"
    );
}

/// The line must give the headline, and no closing note.
fn assert_verb_message(line: &str, headline: &str) {
    let failure = failure_of(&format!("{line}\n"));
    assert_eq!(failure.errors[0].headline, headline, "for {line}");
    assert_eq!(failure.errors[0].form, Help::None);
}

#[test]
fn names_the_verb_for_a_known_wrong_word() {
    let append = [
        "error: unknown verb `append`",
        " --> program:1",
        "  |",
        "1 | append {",
        "  | ^^^^^^",
        "help: write an insert at the end of the file",
        "insert {",
        "  file PATH",
        "  after last line",
        "  with|TEXT",
        "}",
    ]
    .join("\n");
    assert_eq!(first_text("append {\n"), append);
    assert_verb_message("append", "unknown verb `append`");
    let prepend = first_text("PREPEND {\n");
    assert!(
        prepend.ends_with(
            "help: write an insert at the start of the file\n\
             insert {\n  file PATH\n  before first line\n  with|TEXT\n}"
        ),
        "{prepend}"
    );
    assert_verb_message("add {", "unknown verb `add`");
    assert!(first_text("add {\n").contains("\ninsert {\n  file PATH\n  after last line\n"));
    for (line, word) in [("remove {", "remove"), ("rm", "rm"), ("Del {", "del")] {
        assert_verb_message(line, &format!("unknown verb `{word}`"));
        assert!(first_text(&format!("{line}\n")).ends_with("help: write\ndelete {"));
    }
    for word in ["change", "edit", "update", "set"] {
        assert_verb_message(word, &format!("unknown verb `{word}`"));
        assert!(first_text(&format!("{word}\n")).ends_with("help: write\nreplace {"));
    }
    assert!(first_message("appendix {\n").starts_with("unknown verb `appendix`"));
    let text = first_text("appendix {\n");
    assert!(
        text.ends_with("help: write one verb of the notation, then ` {`"),
        "{text}"
    );
}

#[test]
fn explains_verbs_that_the_notation_lacks() {
    let sub_form = "help: write a sub to change text in files\nsub {\n  file PATH\n  all lines\n  \
                    find|PATTERN\n  with|TEXT\n  expect N\n}";
    for word in ["rename", "substitute"] {
        assert_verb_message(&format!("{word} {{"), &format!("unknown verb `{word}`"));
        let text = first_text(&format!("{word} {{\n"));
        assert!(text.ends_with(sub_form), "{text}");
        let note = "note: the notation cannot rename a file\n";
        assert_eq!(text.contains(note), word == "rename", "{text}");
    }
    for word in ["copy", "create", "new", "write"] {
        let failure = failure_of(&format!("{word}\n"));
        assert_eq!(failure.errors[0].headline, format!("unknown verb `{word}`"));
        assert_eq!(failure.errors[0].form, Help::Verbs);
        let text = first_text(&format!("{word}\n"));
        assert!(
            text.ends_with(&format!("{} no such verb", "^".repeat(word.len()))),
            "{text}"
        );
        let all = failure_of(&format!("{word}\n")).to_string();
        assert!(all.contains(&format!("\n\n{VERBS_NOTE}\n")), "{all}");
    }
}

#[test]
fn names_the_tx_command_for_a_command_word() {
    for word in ["find", "peek", "commit", "undo", "diff", "status"] {
        let headline = format!("`{word}` is a tx command, not a verb of a program");
        assert_verb_message(word, &headline);
        assert_verb_message(&format!("{word} {{"), &headline);
        let (head, tail) = word.split_at(1);
        let upper = format!("{}{tail}", head.to_uppercase());
        assert_verb_message(&upper, &headline);
        let help = format!("help: run `tx {word}` outside the program");
        assert!(first_text(&format!("{upper} {{\n")).ends_with(&help));
    }
}

#[test]
fn rejects_a_comment_inside_a_statement_but_keeps_comment_like_text() {
    for comment in ["# x", "// x", "-- x", "/* x */", "#x"] {
        let source = ok_delete_with(&format!("  {comment}\n  line\n  where|x"));
        rejects(&source, 3, "the notation has no comments");
    }
    let replace =
        "replace {\n  file a.py\n  line\n  where|// x\n  with|# text\n  with|-- more\n}\n";
    assert!(parse(replace).is_ok());
    let hash_path = "delete {\n  file a#b.py\n  line\n  where|x\n}\n";
    assert!(parse(hash_path).is_ok());
    let comment_with_bar = ok_delete_with("  # a|b\n  line\n  where|x");
    rejects(&comment_with_bar, 3, "the notation has no comments");
}

#[test]
fn rejects_a_read_line_number_inside_a_statement() {
    rejects(
        "delete {\n2|  file a.py\n  line\n  where|x\n}\n",
        2,
        "remove the `2|` before the text",
    );
    rejects(
        "delete {\n  file a.py\n  14|  line\n  where|x\n}\n",
        3,
        "remove the `14|` before the text",
    );
    // Digits in a text value are text, and so is a name that is no number.
    let text = "replace {\n  file a.py\n  line\n  where|x\n  with|1|2\n}\n";
    assert!(parse(text).is_ok());
    rejects(
        "delete {\n  file a.py\n  a1|b\n}\n",
        3,
        "`a1|` is not a text line",
    );
}

#[test]
fn rejects_a_comment_after_the_close_brace() {
    for tail in ["# done", "// end", "-- end", "/* end */", "#done"] {
        let source = format!("delete {{\n  file a.py\n  line\n  where|x\n}} {tail}\n");
        rejects(&source, 5, "a `}` line has a comment");
    }
    let source = "delete {\n  file a.py\n  line\n  where|x\n} // a|b\n";
    rejects(source, 5, "a `}` line has a comment");
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n}x\n",
        5,
        "expected `}`\n --> program:5\n  |\n5 | }x",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n} end\n",
        5,
        "expected `}`\n --> program:5\n  |\n5 | } end",
    );
    let text = "replace {\n  file a.py\n  line\n  where|x\n  with|} # y\n}\n";
    assert!(parse(text).is_ok());
}

#[test]
fn rejects_a_to_line_outside_move() {
    let message = "a `to` line outside a move statement";
    for source in [
        "delete {\n  file a.py\n  line\n  where|x\n  to file b.py\n}\n",
        "replace {\n  file a.py\n  line\n  where|x\n  to with|y\n}\n",
        "insert {\n  file a.py\n  after last line\n  to with|y\n}\n",
        "sub {\n  file a.py\n  all lines\n  to find|x\n  with|y\n  expect 1\n}\n",
        "delete {\n  file a.py\n  to line\n  to where|x\n}\n",
    ] {
        assert!(first_message(source).contains(message), "for {source}");
    }
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after last line\n}\n";
    assert!(parse(moved).is_ok());
    let wrong = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  after last line\n}\n";
    assert!(!first_message(wrong).contains("outside a move statement"));
}

#[test]
fn rejects_a_block_with_a_line_number() {
    let cases = [
        ("block indent:2", "  block indent\n  where|TEXT"),
        ("block indent 2", "  block indent\n  where|TEXT"),
        ("block brace:10", "  block brace\n  where|TEXT"),
        ("block BRACKET 3", "  block bracket\n  where|TEXT"),
        ("block paren:7", "  block paren\n  where|TEXT"),
        ("block para 1", "  block para\n  where|TEXT"),
    ];
    for (head, lines) in cases {
        let source = ok_delete_with(&format!("  {head}\n  where|x"));
        assert_eq!(first_message(&source), "a block has no line number");
        let text = first_text(&source);
        assert!(text.ends_with(&format!("help: write\n{lines}")), "{text}");
    }
    let expected = [
        "error: a block has no line number",
        " --> program:3",
        "  |",
        "3 |   block indent:2",
        "  |               ^^",
        "help: write",
        "  block indent",
        "  where|TEXT",
    ]
    .join("\n");
    assert_eq!(
        first_text(&ok_delete_with("  block indent:2\n  where|x")),
        expected
    );
    let place = "insert {\n  file a.py\n  after block brace:10\n  where|x\n  with|y\n}\n";
    assert!(first_text(place).ends_with("help: write\n  after block brace\n  where|TEXT"));
    let before = place.replace("after block brace:10", "before block indent 2");
    assert!(first_text(&before).ends_with("help: write\n  before block indent\n  where|TEXT"));
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after block indent 2\n  to where|y\n}\n";
    assert!(first_text(moved).ends_with("help: write\n  to after block indent\n  to where|TEXT"));
}

#[test]
fn keeps_other_block_heads_apart_from_the_line_number_message() {
    let valid = "delete {\n  file a.py\n  block indent\n  where|x\n}\n";
    assert!(parse(valid).is_ok());
    // A number after an unknown kind, or a word after a valid kind, is not a line number.
    let unknown = ok_delete_with("  block func 2\n  where|x");
    assert!(first_message(&unknown).starts_with("expected "));
    let word = ok_delete_with("  block indent two\n  where|x");
    assert!(first_message(&word).starts_with("expected "));
    let empty = ok_delete_with("  block indent:\n  where|x");
    assert!(first_message(&empty).starts_with("unknown block kind `indent:`"));
    let letters = ok_delete_with("  block indent:x\n  where|x");
    assert!(first_message(&letters).starts_with("unknown block kind `indent:x`"));
}

#[test]
fn rejects_a_block_without_a_kind() {
    let headline = "a block has no kind";
    let help = "help: write one of `block indent`, `block brace`, `block bracket`, \
                `block paren` or `block para`";
    let delete = ok_delete_with("  block\n  where|x");
    let after = "insert {\n  file a.py\n  after block\n  where|x\n  with|y\n}\n";
    let before = after.replace("after", "before");
    let sub = "sub {\n  file a.py\n  block\n  where|x\n  find|a\n  with|b\n  expect 1\n}\n";
    for source in [delete.as_str(), after, before.as_str(), sub] {
        assert_eq!(first_message(source), headline);
        assert!(first_text(source).ends_with(help), "{source}");
    }
}

#[test]
fn explains_an_unknown_block_kind() {
    let note = "note: `indent` takes the lines below that have more indentation, and `brace` \
                takes a `{ }` pair\n";
    for kind in ["function", "class", "def"] {
        let source = ok_delete_with(&format!("  block {kind}\n  where|x"));
        assert_eq!(
            first_message(&source),
            format!("unknown block kind `{kind}`")
        );
        let text = first_text(&source);
        assert!(text.contains(note), "{text}");
        assert!(text.contains(" not a block kind\n"), "{text}");
        assert!(
            text.ends_with(
                "help: write one of indent, brace, bracket, paren or para after `block`"
            ),
            "{text}"
        );
    }
    let valid = ok_delete_with("  block para\n  where|x");
    assert!(parse(&valid).is_ok());
}

#[test]
fn rejects_a_quoted_path() {
    let cases = [
        ("file \"f.txt\"", "  file f.txt"),
        ("file 'f.txt'", "  file f.txt"),
        ("file \"f.txt", "  file f.txt"),
        ("file f.txt'", "  file f.txt"),
        ("file \"f.txt@v2\"", "  file f.txt@v2"),
        ("file \"f.txt\"@v2", "  file f.txt@v2"),
    ];
    for (field, line) in cases {
        let source = format!("delete {{\n  {field}\n  line\n  where|x\n}}\n");
        assert_eq!(
            first_message(&source),
            "a path has no quotes",
            "for {field}"
        );
        let help = format!("help: write\n{line}");
        assert!(first_text(&source).ends_with(&help), "for {field}");
    }
    let moved =
        "move {\n  file a.py\n  line\n  where|x\n  to file \"b.py\"\n  to after last line\n}\n";
    assert!(first_text(moved).ends_with("help: write\n  to file b.py"));
    let sub = "sub {\n  file a.py \"b.py\"\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n";
    assert!(first_text(sub).ends_with("help: write\n  file a.py b.py"));
}

#[test]
fn keeps_paths_with_quote_characters_inside_or_other_marks() {
    for path in [
        "a#b.py",
        "packages/@scope/lib/index.ts",
        "it's.txt",
        "a\"b.txt",
        "-x.py",
    ] {
        let source = format!("delete {{\n  file {path}\n  line\n  where|x\n}}\n");
        assert!(parse(&source).is_ok(), "for {path}");
    }
    let moved =
        "move {\n  file a.py\n  line\n  where|x\n  to file b#c.py\n  to after last line\n}\n";
    assert!(parse(moved).is_ok());
}

#[test]
fn explains_several_words_after_file() {
    for source in [
        "delete {\n  file a.py b.py\n  line\n  where|x\n}\n",
        "delete {\n  file my file.py\n  line\n  where|x\n}\n",
        "delete {\n  file \"my file.py\"\n  line\n  where|x\n}\n",
        "replace {\n  file a.py b.py\n  line\n  where|x\n  with|y\n}\n",
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py c.py\n  to after last line\n}\n",
    ] {
        assert_eq!(
            first_message(source),
            "a file line has more than one path",
            "for {source}"
        );
        let text = first_text(source);
        assert!(
            text.contains("note: a path cannot contain a space\n"),
            "{text}"
        );
        assert!(
            text.contains(" only `sub` with `all lines` takes several paths\n"),
            "{text}"
        );
        assert!(
            text.ends_with("help: write one statement for each path"),
            "{text}"
        );
    }
    let sub = "sub {\n  file a.py b.py\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n";
    assert!(parse(sub).is_ok());
}

fn note_of(source: &str) -> bool {
    failure_of(source).layout_note
}

const NOTE: &str = "note: also write exactly two spaces before each field line";

#[test]
fn adds_the_layout_note_to_a_parse_error_with_bad_indent() {
    let one_space = "delete {\n file a.py\n  block function\n  where|x\n}\n";
    assert!(note_of(one_space));
    let text = failure_of(one_space).to_string();
    assert!(text.starts_with("error: unknown block kind `function`\n --> program:3\n"));
    assert_eq!(count(&text, NOTE), 1);
    let (errors, notes) = text.split_once(&format!("\n\n{NOTE}\n\n")).unwrap();
    assert!(errors.ends_with("after `block`"), "{errors}");
    assert!(notes.starts_with("note: the form of delete\n"), "{notes}");
    let tab = "delete {\n\tfile a.py\n\tblock function\n\twhere|x\n}\n";
    assert!(note_of(tab));
    let three = "delete {\n   file a.py\n  block function\n  where|x\n}\n";
    assert!(note_of(three));
    let flush = "delete {\nfile a.py\n  block function\n  where|x\n}\n";
    assert!(note_of(flush));
    let late = "delete {\n  file a.py\n  line\n  where|x\n}\n\n\
                delete {\n    file a.py\n    block function\n    where|x\n}\n";
    assert!(note_of(late));
}

#[test]
fn adds_no_layout_note_when_the_indent_is_right() {
    assert!(!note_of(BAD_BLOCK));
    assert!(!failure_of(BAD_BLOCK).to_string().contains("also write"));
    let spaces_in_text = "replace {\n  file a.py\n  line\n  where|x\n  with|    y\n  oops\n}\n";
    assert!(!note_of(spaces_in_text));
    let blank_text = "replace {\n  file a.py\n  line\n  where|x\n  with|\n  oops\n}\n";
    assert!(!note_of(blank_text));
    let outside =
        "oops\n  indented stray\ndelete {\n  file a.py\n  block function\n  where|x\n}\n  stray\n";
    assert!(!note_of(outside));
    assert!(!note_of("frobnicate\n"));
}

#[test]
fn a_layout_only_failure_has_no_layout_note() {
    let source = "delete {\n file a.py\n line\n where|x\n}\n";
    let failure = failure_of(source);
    assert!(!failure.layout_note);
    assert!(!failure.to_string().contains("also write"));
    assert_eq!(failure.errors[0].form, Help::None);
}

#[test]
fn the_layout_note_skips_lines_that_have_their_own_message() {
    let numbered = "1|delete {\n2|  file a.py\n3|  line\n4|  where|x\n5|}\n";
    assert!(!note_of(numbered));
    let comment = "delete {\n  file a.py\n# why\n  line\n  where|x\n}\n";
    assert!(!note_of(comment));
    let after_close = "delete {\n  file a.py\n  line\n  where|x\n} # done\n";
    assert!(!note_of(after_close));
}

#[test]
fn the_layout_note_skips_a_line_that_has_the_error() {
    let end = "delete {\n  file a.py\n  line\n  where|x\nend\n";
    let failure = failure_of(end);
    assert!(!failure.layout_note);
    assert!(!failure.to_string().contains("also write"));
    let other = "delete {\n file a.py\n  line\n  where|x\nend\n";
    assert!(note_of(other));
    let unindented_field = "delete {\n  file a.py\nblock function\n  where|x\n}\n";
    assert!(!note_of(unindented_field));
    let two = "delete {\n  file a.py\nblock function\n where|x\n}\n";
    assert!(note_of(two));
}

#[test]
fn rejects_a_lone_brace_with_the_verb_line_hint() {
    let headline = "`{` is not on the verb line";
    assert_eq!(first_message("{\n"), headline);
    assert_eq!(first_message("  {\n"), headline);
    assert!(
        first_text("{\n").ends_with("help: write the verb and `{` on one line, as in `delete {`")
    );
    let split = failure_of("delete\n{\n  file a.py\n  line\n  where|x\n}\n");
    assert_eq!(split.errors.len(), 1);
    assert_eq!(split.errors[0].line, 1);
    assert_eq!(split.errors[0].headline, "a statement header has no `{`");
    assert!(
        split.errors[0]
            .to_string()
            .contains("help: write `delete {`, then one field")
    );
    assert!(first_message("{}\n").contains("this is JSON"));
}

#[test]
fn an_empty_line_number_gets_the_two_numbers_message() {
    let lines = |range: &str| {
        format!("delete {{\n  file a.py@v1\n  lines {range}\n  first|a\n  last|b\n}}\n")
    };
    let expected = [
        "error: `lines 2..` is not a span of two numbers",
        " --> program:3",
        "  |",
        "3 |   lines 2..",
        "  |         ^^^ expected `N..N`",
        "help: write `lines N..N`",
    ]
    .join("\n");
    assert_eq!(first_text(&lines("2..")), expected);
    assert_eq!(
        first_message(&lines("..3")),
        "`lines ..3` is not a span of two numbers"
    );
    assert!(first_message(&lines("..")).contains("`lines ..`"));
    assert!(first_message(&lines("x..3")).contains("first line number must be a whole number"));
    assert!(first_message(&lines("0..3")).contains("above 0"));
    assert!(first_message(&lines("2..x")).contains("last line number must be a whole number"));
    assert!(parse(&lines("2..3")).is_ok());
}

#[test]
fn rejects_a_second_file_line_in_any_position() {
    let one = "help: write one statement for each file";
    let moved = "help: write\n  to file b.py";
    let sub = "help: write all paths on the first `file` line, as in `file a.py b.py`";
    let cases = [
        (
            "delete {\n  file a.py\n  file b.py\n  line\n  where|x\n}\n",
            one,
        ),
        (
            "delete {\n  file a.py\n  line\n  where|x\n  file b.py\n}\n",
            one,
        ),
        (
            "replace {\n  file a.py\n  line\n  where|x\n  file b.py\n  with|y\n}\n",
            one,
        ),
        (
            "insert {\n  file a.py\n  file b.py\n  after last line\n  with|y\n}\n",
            one,
        ),
        (
            "move {\n  file a.py\n  line\n  where|x\n  file b.py\n  to after last line\n}\n",
            moved,
        ),
        (
            "move {\n  file a.py\n  file b.py\n  line\n  where|x\n}\n",
            moved,
        ),
        (
            "sub {\n  file a.py\n  file b.py\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n",
            sub,
        ),
        (
            "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n  file b.py\n  expect 1\n}\n",
            sub,
        ),
    ];
    for (source, help) in cases {
        assert_eq!(
            first_message(source),
            "a statement has a second `file` line",
            "for {source}"
        );
        assert!(first_text(source).ends_with(help), "for {source}");
    }
    let to_file =
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after last line\n}\n";
    assert!(parse(to_file).is_ok());
    let wrong = "delete {\n  file a.py\n  line\n  where|x\n  to file b.py\n}\n";
    assert!(first_message(wrong).contains("outside a move statement"));
    let text = "replace {\n  file a.py\n  line\n  where|x\n  with|file b.py\n}\n";
    assert!(parse(text).is_ok());
}

#[test]
fn rejects_a_to_file_line_with_no_path() {
    let source = "move {\n  file a.py\n  line\n  where|x\n  to file\n  to after last line\n}\n";
    assert_eq!(first_message(source), "a file line has no path");
    assert_eq!(failure_of(source).errors[0].line, 5);
    assert!(first_text(source).ends_with("help: write\n  to file PATH"));
}

#[test]
fn rejects_a_path_named_twice() {
    for second in ["b.txt", "b.txt@v1"] {
        let source = format!(
            "sub {{\n  file b.txt {second}\n  all lines\n  find|b\n  with|c\n  expect 2\n}}\n"
        );
        let error = &failure_of(&source).errors[0];
        assert_eq!(error.headline, "path named twice");
        assert_eq!(error.line, 2);
        assert_eq!(error.span, Some((13, second.chars().count())));
    }
    let sub = "sub {\n  file a.txt b.txt\n  all lines\n  find|b\n  with|c\n  expect 2\n}\n";
    assert!(parse(sub).is_ok());
}

// The renderer.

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
    let marked = Diagnostic::new(1, "bad").at("x").with_source(source);
    assert_eq!(marked.span, Some((4, 1)));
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
fn no_line_of_any_reply_ends_with_a_space() {
    let sources = [
        "frobnicate\n",
        "delete {\n  file a.py\n  where|\n}\n",
        "delete {\n  file a.py\n  line\n  where|x\n}\n\n\nextra\n",
        "delete {\n  file a.py \n  line\n  where|x\n}\n",
        "replace {\n  file a.py\n\n  line\n}\n",
        "append {\n}\n",
        "# why\n",
        "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n  expect 0\n}\n",
        "delete {\n  file a.py\n  block\n  where|x\n}\n",
        "\u{fc} {\n}\n",
    ];
    for source in sources {
        let text = failure_of(source).to_string();
        for line in text.split('\n') {
            assert_eq!(line, line.trim_end(), "trailing space in {text}");
        }
        assert!(!text.ends_with('\n'));
    }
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
    assert_eq!(count(&text, "program rejected"), 1);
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
        .help_lines(["  block indent", "delete {", "    four"]);
    let text = rendered(diagnostic, "x\n");
    let tail = "note: a note\n  two spaces\nnone\n\ttab\nhelp: write\n  block indent\ndelete {\n    four\n";
    assert!(text.contains(tail), "{text}");
}

#[test]
fn the_form_note_needs_a_diagnostic_without_help_lines() {
    let with_lines = "delete {\n  file: a.py\n  line\n  where|x\n}\n";
    let text = failure_of(with_lines).to_string();
    assert_eq!(count(&text, "note: the form of"), 0, "{text}");
    let without_lines = "delete {\n  file a.py\n  block function\n  where|x\n}\n";
    assert_eq!(
        count(
            &failure_of(without_lines).to_string(),
            "note: the form of delete\n"
        ),
        1
    );
    let both = format!("{with_lines}\n{without_lines}");
    assert_eq!(
        count(&failure_of(&both).to_string(), "note: the form of delete\n"),
        1
    );
    let other_verb = format!("{with_lines}\n{BAD_SUB}");
    let text = failure_of(&other_verb).to_string();
    assert_eq!(count(&text, "note: the form of delete\n"), 0, "{text}");
    assert_eq!(count(&text, "note: the form of sub\n"), 1, "{text}");
}

#[test]
fn the_verbs_note_needs_a_diagnostic_without_help_lines() {
    let text = failure_of("append {\n}\n").to_string();
    assert_eq!(count(&text, "the verbs are"), 0, "{text}");
    let text = failure_of("frobnicate {\n}\n").to_string();
    assert_eq!(count(&text, VERBS_NOTE), 1, "{text}");
}

fn assert_reply(source: &str, expected: &[&str]) {
    assert_eq!(failure_of(source).to_string(), expected.join("\n"));
}

#[test]
fn a_block_with_a_line_number_gets_the_exact_reply() {
    assert_reply(
        "delete {\n  file f.txt\n  block indent 2\n  where|x\n}\n",
        &[
            "error: a block has no line number",
            " --> program:3",
            "  |",
            "3 |   block indent 2",
            "  |                ^",
            "help: write",
            "  block indent",
            "  where|TEXT",
            "",
            "error: program rejected with 1 error; nothing staged",
        ],
    );
}

#[test]
fn a_version_on_a_wrong_file_form_gets_the_exact_reply() {
    assert_reply(
        "delete {\n  file f.txt@v2\n  line\n  where|x\n}\n",
        &[
            "error: a version is valid only with `lines N..N`",
            " --> program:2",
            "  |",
            "2 |   file f.txt@v2",
            "  |             ^^^",
            "help: write",
            "  file f.txt",
            "",
            "error: program rejected with 1 error; nothing staged",
        ],
    );
}

#[test]
fn quoted_text_gets_the_exact_reply() {
    assert_reply(
        "delete {\n  file f.txt\n  line\n  where \"x\"\n}\n",
        &[
            "error: text has no quotes",
            " --> program:4",
            "  |",
            "4 |   where \"x\"",
            "  |         ^^^",
            "help: write",
            "  where|x",
            "",
            "error: program rejected with 1 error; nothing staged",
        ],
    );
}

#[test]
fn an_unknown_verb_gets_the_exact_reply_with_the_verbs_note() {
    assert_reply(
        "frobnicate {\n}\n",
        &[
            "error: unknown verb `frobnicate`",
            " --> program:1",
            "  |",
            "1 | frobnicate {",
            "  | ^^^^^^^^^^ not a verb",
            "help: write one verb of the notation, then ` {`",
            "",
            "note: the verbs are replace, delete, insert, move, and sub; tx exec --help prints the notation",
            "",
            "error: program rejected with 1 error; nothing staged",
        ],
    );
}

#[test]
fn append_gets_the_exact_reply_with_the_insert_to_send() {
    assert_reply(
        "append {\n  file f.txt\n}\n",
        &[
            "error: unknown verb `append`",
            " --> program:1",
            "  |",
            "1 | append {",
            "  | ^^^^^^",
            "help: write an insert at the end of the file",
            "insert {",
            "  file PATH",
            "  after last line",
            "  with|TEXT",
            "}",
            "",
            "error: program rejected with 1 error; nothing staged",
        ],
    );
}

#[test]
fn a_layout_failure_gets_the_exact_reply_without_a_closing_note() {
    assert_reply(
        "delete {\n    file f.txt\n  line\n  where|x\n}\n",
        &[
            "error: the layout is not canonical",
            " --> program:2",
            "  |",
            "2 |     file f.txt",
            "  | ^^^^^^^^^^^^^^ write `  file f.txt`",
            "help: tx read your program as the program below; send it",
            "delete {",
            "  file f.txt",
            "  line",
            "  where|x",
            "}",
            "",
            "error: program rejected with 1 error; nothing staged",
        ],
    );
}

const BOM_PROGRAM: &str = "delete {\n  file a.py\n  line\n  where|x\n}\n";

#[test]
fn a_leading_byte_order_mark_is_dropped() {
    let program = parse(&format!("\u{feff}{BOM_PROGRAM}")).unwrap();
    assert_eq!(program.to_string(), BOM_PROGRAM);
}

#[test]
fn a_second_or_inner_byte_order_mark_is_kept() {
    rejects(&format!("\u{feff}\u{feff}{BOM_PROGRAM}"), 1, "unknown verb");
    let inner = BOM_PROGRAM.replace("where|x", "where|x\u{feff}");
    assert_eq!(parse(&inner).unwrap().to_string(), inner);
}

#[test]
fn a_trailing_space_gets_its_own_layout_label() {
    let source = "delete {\n  file a.txt \n  line\n  where|x\n}\n";
    rejects(source, 2, "remove the spaces at the end of this line");
}

#[test]
fn another_layout_error_keeps_the_write_label() {
    let source = "delete {\n    file a.txt\n  line\n  where|x\n}\n";
    rejects(source, 2, "write `  file a.txt`");
}

#[test]
fn region_parses_from_then_until() {
    let source = "delete {\n  file a.md\n  region\n  from|## Old\n  until|## Next\n}\n";
    assert_eq!(
        only_verb(source),
        Verb::Delete {
            file: file("a.md", None),
            target: Target::Region {
                from: "## Old".to_string(),
                until: "## Next".to_string(),
            },
        }
    );
    assert_eq!(parse(source).unwrap().to_string(), source);
}

#[test]
fn region_rejects_a_wrong_form() {
    let region = |body: &str| format!("delete {{\n  file a.md\n  region\n{body}}}\n");
    rejects(&region("  until|b\n  from|a\n"), 4, "from|");
    rejects(&region("  from|a\n"), 5, "until|");
    rejects(
        &region("  from|\n  until|b\n"),
        4,
        "text after `from|` is empty",
    );
    rejects(&region("  where|a\n"), 4, "from|");
    let versioned = "delete {\n  file a.md@v1\n  region\n  from|a\n  until|b\n}\n";
    rejects(versioned, 2, "a version is valid only with `lines N..N`");
}

#[test]
fn an_unknown_target_names_region() {
    rejects("delete {\n  file a.md\n  section\n}\n", 3, "`region`");
}
