use crate::{
    BlockKind, FileRef, Help, ParseError, ParseFailure, Place, Program, Scope, Statement, Target,
    Verb, parse, reference,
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
    assert!(
        error.message.contains(fragment),
        "message `{}` lacks `{fragment}`",
        error.message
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
fn error_display_names_the_line() {
    let error = ParseError {
        line: 4,
        message: "bad".to_string(),
        help: Help::None,
    };
    assert_eq!(error.to_string(), "line 4: bad");
}

#[test]
fn rejects_empty_program() {
    rejects("", 1, "empty program");
    rejects("\n", 1, "empty program");
}

#[test]
fn rejects_unknown_verb_and_stray_lines() {
    rejects(
        "frobnicate {\n  file a\n}\n",
        1,
        "unknown verb `frobnicate`",
    );
    rejects("delete a.py\n", 1, "a statement starts with `delete {`");
    rejects("}\n", 1, "`}` closes no statement");
    rejects("with|x\n", 1, "`with|x` is outside a statement");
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
    rejects("replace {\n  file: a.py\n}\n", 2, "write `file a.py`");
    rejects("replace {\n  file = a.py\n}\n", 2, "write `file a.py`");
    let sub = "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n  expect = 1\n}\n";
    rejects(sub, 6, "write `expect 1`");
    rejects(
        &sub.replace("expect = 1", "expect: 1"),
        6,
        "write `expect 1`",
    );
}

#[test]
fn rejects_quotes_and_missing_bar() {
    let head = "insert {\n  file a.py\n  after last line\n";
    rejects(
        &format!("{head}  with \"text\"\n}}\n"),
        4,
        "write `with|text`; text has no quotes",
    );
    rejects(
        &format!("{head}  with \"a|b\"\n}}\n"),
        4,
        "text has no quotes",
    );
    rejects(
        &format!("{head}  with text\n}}\n"),
        4,
        "needs a `|` before its text",
    );
    rejects(
        &format!("{head}  with\n}}\n"),
        4,
        "needs a `|` before its text",
    );
}

#[test]
fn rejects_unknown_and_misplaced_field_lines() {
    rejects(
        "delete {\n  file a.py\n  colour red\n}\n",
        3,
        "expected `lines N..N`, `line` or `block KIND`",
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
        "delete has no with| line",
    );
    rejects(
        "delete {\n  file a.py\n  to line\n  to where|x\n}\n",
        3,
        "`to` lines are valid only in move; remove this line",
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
    rejects(
        &format!("{head}  where exact|x\n}}\n"),
        4,
        "write `where|text`",
    );
    rejects(&format!("{head}  where regex|x\n}}\n"), 4, "no mode word");
    let sub = "sub {\n  file a.py\n  all lines\n  find regex|x\n  with|y\n  expect 1\n}\n";
    rejects(sub, 4, "write `find|text`");
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n  file x|y\n}\n",
        5,
        "a statement has one `file` line",
    );
}

#[test]
fn rejects_nested_statement_and_missing_close() {
    rejects(
        "delete {\n  file a.py\n  delete {\n}\n",
        3,
        "a statement cannot contain a statement",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n",
        1,
        "delete statement has no closing `}`",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n\nreplace {\n  file b.py\n}\n",
        5,
        "delete statement has no closing `}`; write `}` before this empty line",
    );
    rejects(
        "replace {\n  file a.py\n  line\n  where|x\n  with|y\n\n  with|z\n}\n",
        6,
        "write `}` to close replace, or `with|` for an empty text line",
    );
    rejects(
        "delete {\n  file a.py\n\n  line\n  where|x\n}\n",
        3,
        "empty line inside a statement; remove it",
    );
}

#[test]
fn rejects_sub_without_expect() {
    let source = "sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n}\n";
    rejects(
        source,
        6,
        "sub has no expect; write expect and the number of substitutions",
    );
}

#[test]
fn rejects_expect_outside_sub() {
    let source = "delete {\n  file a.py\n  line\n  where|x\n  expect 1\n}\n";
    rejects(source, 5, "expect is valid only in sub");
    let source = "replace {\n  file a.py\n  line\n  where|x\n  with|y\n  expect 1\n}\n";
    rejects(source, 6, "expect is valid only in sub");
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
        "exactly one with| line",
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
    rejects(&lines("3..2"), 3, "must not be above the second");
    rejects(&lines("1.."), 3, "write `lines A..B`");
    rejects(&lines("-1..2"), 3, "whole number");
    rejects(&lines("1"), 3, "write `lines A..B`");
    rejects(&lines("99999999999999999999999..1"), 3, "whole number");
    let version = |text: &str| {
        format!("delete {{\n  file a.py@{text}\n  lines 1..2\n  first|a\n  last|b\n}}\n")
    };
    rejects(&version("v0"), 2, "above 0");
    rejects(&version("v01"), 2, "no leading zero");
    rejects(
        &version("3"),
        2,
        "a version is `@v` and a number; write `a.py@v3`",
    );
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
        "text after `where|` must not be empty",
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
    rejects("delete {\n  file\n}\n", 2, "file needs a path");
    rejects(
        "delete {\n  file a.py b.py\n  line\n  where|x\n}\n",
        2,
        "file takes one path",
    );
    let scoped = "sub {\n  file a.py b.py\n  line\n  where|x\n  find|x\n  with|y\n  expect 1\n}\n";
    rejects(scoped, 2, "only with `all lines`");
    rejects(
        "delete {\n  file @v1\n  line\n  where|x\n}\n",
        2,
        "path must not be empty",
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
    rejects(&source("@v3"), 2, "a path must not be empty");
}

#[test]
fn rejects_missing_with_lines() {
    rejects(
        "replace {\n  file a.py\n  line\n  where|x\n}\n",
        5,
        "replace needs one or more with| lines",
    );
    rejects(
        "insert {\n  file a.py\n  after last line\n}\n",
        4,
        "insert needs one or more with| lines",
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
        "file takes one path, and a path cannot contain a space",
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
    assert_eq!(failure.errors[0].help, Help::None);
    let Some((_, program)) = failure.errors[0].message.split_once('\n') else {
        panic!("no program in `{}`", failure.errors[0].message);
    };
    format!("{program}\n")
}

#[test]
fn layout_error_has_the_exact_message_and_no_help_block() {
    let source = "replace {\n  file f.txt\n    line\n  where|bravo\n  with|x\n}\n";
    let expected = "line 3: the layout is not canonical. tx read your program as the program \
        below. It has two spaces before each field, lowercase words, single spaces, and one \
        empty line between statements. Send it:\nreplace {\n  file f.txt\n  line\n  \
        where|bravo\n  with|x\n}";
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
            if failure.errors[0].help == Help::None {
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
    assert_eq!(failure.errors[0].help, Help::Form("delete"));
    assert_eq!(failure.errors[1].help, Help::Form("sub"));
    assert_eq!(failure.errors[2].help, Help::Form("replace"));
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
    assert_eq!(failure.errors[0].help, Help::Verbs);
    let failure = failure_of("\n\n");
    assert_eq!(failure.errors.len(), 1);
    assert_eq!(failure.errors[0].line, 1);
}

#[test]
fn display_lists_errors_then_forms_then_parts() {
    let source = format!("{BAD_BLOCK}\n{BAD_SUB}");
    let text = failure_of(&source).to_string();
    let (errors, help) = text.split_once("\n\n").unwrap();
    assert_eq!(
        errors,
        "line 3: unknown block kind `function`; write indent, brace, bracket, paren or para. \
         `indent` takes the lines below that have more indentation, and `brace` takes a `{ }` pair\n\
         line 9: expected `all lines`, `lines N..N`, `line` or `block KIND`, found `find|x`"
    );
    assert!(!text.ends_with('\n'));
    let delete_form = text.find("The form of delete:\n  delete {\n    file PATH\n    TARGET\n  }");
    let sub_form = text.find("The form of sub:\n  sub {\n    file PATH\n    SCOPE\n");
    let scope = text.find("\n\nSCOPE is one of:\n");
    let target = text.find("\n\nTARGET is one of:\n");
    let order = [delete_form, sub_form, scope, target];
    assert!(order.iter().all(Option::is_some), "{help}");
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{help}");
    assert_eq!(count(&text, "PLACE is one of:"), 0);
    assert_eq!(count(&text, "SCOPE is one of:"), 1);
    assert_eq!(count(&text, "TARGET is one of:"), 1);
    assert_eq!(count(&text, "Verbs:"), 0);
    assert_eq!(count(&text, "The form of"), 2);
}

#[test]
fn display_shows_each_form_once_and_in_order_of_first_error() {
    let source = format!("{BAD_SUB}\n{BAD_BLOCK}\n{BAD_SUB}");
    let text = failure_of(&source).to_string();
    assert_eq!(count(&text, "The form of sub:"), 1);
    assert_eq!(count(&text, "The form of delete:"), 1);
    assert!(text.find("The form of sub:") < text.find("The form of delete:"));
    assert_eq!(count(&text, "TARGET is one of:"), 1);
}

#[test]
fn display_shows_the_place_definition_for_insert_and_move() {
    let insert = "insert {\n  file a.py\n  at end\n  with|x\n}\n";
    let text = failure_of(insert).to_string();
    assert_eq!(count(&text, "The form of insert:"), 1);
    assert_eq!(count(&text, "PLACE is one of:"), 1);
    assert_eq!(count(&text, "TARGET is one of:"), 1);
    assert_eq!(count(&text, "SCOPE is one of:"), 0);
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to end\n}\n";
    let text = failure_of(moved).to_string();
    assert!(text.contains("The form of move:\n  move {\n    file PATH\n    TARGET\n"));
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

#[test]
fn display_has_a_verbs_hint_when_no_verb_is_known() {
    let hint = "Verbs: replace, delete, insert, move, sub. Run tx exec --help for the notation.";
    for source in ["peek {\n  file a.py\n}\n", "}\n", "", "delete {\r\n}\r\n"] {
        let text = failure_of(source).to_string();
        assert!(text.ends_with(&format!("\n\n{hint}")), "{text}");
        assert_eq!(count(&text, "The form of"), 0);
        assert_eq!(count(&text, "is one of:"), 0);
    }
}

#[test]
fn display_has_one_verbs_hint_for_several_unknown_verbs() {
    let text = failure_of("peek {\n}\n\nread {\n}\n").to_string();
    assert_eq!(count(&text, "Verbs:"), 1);
    assert!(text.starts_with("line 1: `peek` is a tx command"));
}

#[test]
fn display_mixes_forms_and_the_verbs_hint() {
    let source = format!("peek {{\n}}\n\n{BAD_BLOCK}");
    let text = failure_of(&source).to_string();
    assert_eq!(count(&text, "The form of delete:"), 1);
    assert_eq!(count(&text, "Verbs:"), 1);
    assert!(text.ends_with("for the notation."));
}

#[test]
fn display_of_a_known_verb_header_without_brace_shows_its_form() {
    let text = failure_of("delete a.py\n").to_string();
    assert!(text.contains("The form of delete:"), "{text}");
    assert_eq!(count(&text, "Verbs:"), 0);
}

#[test]
fn layout_error_has_no_help_block() {
    let text = parse("Delete {\n  file a.py\n  line\n  where|x\n}\n")
        .unwrap_err()
        .to_string();
    assert!(text.ends_with("  where|x\n}"), "{text}");
    for part in ["The form of", "is one of:", "Verbs:"] {
        assert_eq!(count(&text, part), 0, "{text}");
    }
}

#[test]
fn tolerant_errors_come_before_the_layout_check() {
    // The layout is also bad, but the parse error is the one to fix.
    let source = "Delete {\n file a.py\n block function\n where|x\n}\n";
    let failure = failure_of(source);
    assert_eq!(failure.errors.len(), 1);
    assert!(failure.errors[0].message.contains("unknown block kind"));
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
    let glued = "write `line` and `where|bravo` on two lines; each field has its own line";
    rejects(&format!("{head}  line where|bravo\n}}\n"), 3, glued);
    let after = "insert {\n  file a.py\n  after line where|x\n  with|y\n}\n";
    rejects(
        after,
        3,
        "write `after line` and `where|x` on two lines; each field has its own line",
    );
    rejects(
        &format!("{head}  block indent where|def f(\n}}\n"),
        3,
        "write `block indent` and `where|def f(` on two lines; each field has its own line",
    );
    let lines = "delete {\n  file a.py@v1\n  lines 1..2 first|a\n  last|b\n}\n";
    rejects(lines, 3, "write `lines 1..2` and `first|a` on two lines");
    let sub = "sub {\n  file a.py\n  all lines find|x\n  with|y\n  expect 1\n}\n";
    rejects(sub, 3, "write `all lines` and `find|x` on two lines");
    let with = "insert {\n  file a.py\n  after last line with|x\n}\n";
    rejects(with, 3, "write `after last line` and `with|x` on two lines");
}

#[test]
fn rejects_field_and_text_on_one_line_in_a_move_destination() {
    let source =
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after line where|y\n}\n";
    rejects(
        source,
        6,
        "write `to after line` and `to where|y` on two lines; each field has its own line",
    );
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
    rejects(
        &place("after line 2"),
        3,
        "a place has no line number; write `after line`, then `where|TEXT` on the next line, \
         or `after lines 2..2`, then `first|TEXT` and `last|TEXT`",
    );
    rejects(
        &place("before line 10"),
        3,
        "write `before line`, then `where|TEXT` on the next line, or `before lines 10..10`, \
         then `first|TEXT` and `last|TEXT`",
    );
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after line 4\n}\n";
    rejects(moved, 6, "write `to after line`, then `to where|TEXT`");
    rejects(&place("after line x"), 3, "expected `before TARGET`");
    rejects(&place("after line"), 4, "expected `where|text`");
}

#[test]
fn rejects_a_line_number_in_a_target() {
    let wanted = "write `lines 5..5`, then `first|TEXT` and `last|TEXT`, or `line`, then \
                  `where|TEXT`";
    rejects("replace {\n  file a.py\n  line 5\n  with|x\n}\n", 3, wanted);
    rejects("delete {\n  file a.py\n  line 5\n}\n", 3, wanted);
    let scope = "sub {\n  file a.py\n  line 5\n  find|x\n  with|y\n  expect 1\n}\n";
    rejects(scope, 3, wanted);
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
    let lines_hint = "; `lines N..N` needs `first|TEXT` and `last|TEXT` from the first and the \
                      last line of the span";
    let source = "delete {\n  file a.py@v1\n  lines 2..3\n  where|x\n}\n";
    rejects(source, 4, "expected `first|text`, found `where|x`");
    rejects(source, 4, lines_hint);
    let source = "delete {\n  file a.py@v1\n  lines 2..3\n}\n";
    rejects(source, 4, lines_hint);
    let where_hint = "; `where|TEXT` names the text that the line contains";
    let source = "delete {\n  file a.py\n  line\n  first|x\n}\n";
    rejects(source, 4, "expected `where|text`, found `first|x`");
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
    assert!(!failure.errors[0].message.contains("names the text"));
    let source = "delete {\n  file a.py\n  line\n\n}\n";
    let failure = failure_of(source);
    assert!(!failure.errors[0].message.contains("names the text"));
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
        "a statement starts with `delete {`",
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
    } else {
        assert!(locator(head + 1).starts_with("first|"));
        assert!(locator(head + 2).starts_with("last|"));
    }
    let next = printed[head + target.line_count()].trim_start();
    assert!(
        !next.starts_with("where|") && !next.starts_with("first|") && !next.starts_with("last|")
    );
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

fn first_message(source: &str) -> String {
    failure_of(source).errors[0].message.clone()
}

fn ok_delete_with(field: &str) -> String {
    format!("delete {{\n  file a.py\n{field}\n}}\n")
}

#[test]
fn a_version_without_v_gets_the_exact_suggestion() {
    let lines = "  lines 1..2\n  first|a\n  last|b\n";
    let source = format!("delete {{\n  file a.py@2\n{lines}}}\n");
    assert_eq!(
        first_message(&source),
        "a version is `@v` and a number; write `a.py@v2`"
    );
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py@7\n  to after lines 1..2\n  \
                 to first|a\n  to last|b\n}\n";
    assert_eq!(
        first_message(moved),
        "a version is `@v` and a number; write `b.py@v7`"
    );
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
    rejects(&plain, 2, "write `a.py@vN` with the version from your read");
    let word = format!("delete {{\n  file a.py@vx\n{lines}}}\n");
    rejects(&word, 2, "write `a.py@vx@vN`");
}

#[test]
fn classifies_top_level_lines_before_the_unknown_verb_message() {
    let cases = [
        (
            "```text\n",
            "remove this ``` line; send the program as plain text, with no markdown fence",
        ),
        (
            "1|delete {\n",
            "remove the `1|` line numbers; they come from a read and are not part of a program",
        ),
        (
            "  12|delete {\n",
            "remove the `12|` line numbers; they come from a read and are not part of a program",
        ),
        ("# why\n", COMMENT_MESSAGE),
        ("// why\n", COMMENT_MESSAGE),
        ("-- why\n", COMMENT_MESSAGE),
        ("/* why */\n", COMMENT_MESSAGE),
        ("[1, 2]\n", JSON_MESSAGE),
        ("{\"ops\": []}\n", JSON_MESSAGE),
        ("tx exec\n", SHELL_MESSAGE),
        ("TX\n", SHELL_MESSAGE),
        ("EOF\n", SHELL_MESSAGE),
        ("Tx peek a.py\n", SHELL_MESSAGE),
        (
            "with|x\n",
            "`with|x` is outside a statement; put it before the `}` of its statement",
        ),
        (
            "to where|x\n",
            "`to where|x` is outside a statement; put it before the `}` of its statement",
        ),
        (
            "Last|x\n",
            "`Last|x` is outside a statement; put it before the `}` of its statement",
        ),
    ];
    for (source, message) in cases {
        assert_eq!(first_message(source), message, "for {source:?}");
    }
}

const COMMENT_MESSAGE: &str = "the notation has no comments; remove this line and give the reason with `tx exec --intent TEXT`";
const JSON_MESSAGE: &str =
    "this is JSON, not a program; write statements such as `delete {`. JSON ops go to `tx batch`";
const SHELL_MESSAGE: &str = "this is a shell line, not a statement; send only the program on stdin";

#[test]
fn top_level_classes_keep_valid_and_other_lines_as_before() {
    let unknown =
        "unknown verb `frobnicate`; write replace, delete, insert, move, or sub, then ` {`";
    assert_eq!(first_message("frobnicate {\n  file a\n}\n"), unknown);
    assert_eq!(
        first_message("DELETE\n"),
        "a statement starts with `delete {`, then one field on each line"
    );
    assert_eq!(
        first_message("A\n"),
        "unknown verb `a`; write replace, delete, insert, move, or sub, then ` {`"
    );
    assert!(first_message("{\n").starts_with("`{` goes on the verb line"));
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
        failure.errors[0].message,
        "write each field on its own line: `delete {`, then one field on each line, then `}`"
    );
    assert_eq!(failure.errors[0].help, Help::Form("delete"));
    assert!(failure.to_string().contains("The form of delete:"));
    assert!(!failure.to_string().contains("Verbs:"));
    let upper = first_message("Replace { file f.txt }\n");
    assert!(upper.contains("`replace {`"));
    // A header alone, with nothing after the brace, is not a one-line statement.
    assert!(parse("sub {\n  file a.py\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n").is_ok());
    assert_eq!(
        first_message("frobnicate { x }\n").split(';').next(),
        Some("unknown verb `frobnicate`")
    );
}

fn assert_verb_message(line: &str, message: &str) {
    let failure = failure_of(&format!("{line}\n"));
    assert_eq!(failure.errors[0].message, message, "for {line}");
    assert_eq!(failure.errors[0].help, Help::Verbs);
    assert!(failure.to_string().contains("Verbs: replace, delete"));
}

#[test]
fn names_the_verb_for_a_known_wrong_word() {
    let append = "unknown verb `append`; write `insert {` with the place `after last line`";
    assert_verb_message("append", append);
    assert_verb_message("append {", append);
    let prepend = "unknown verb `prepend`; write `insert {` with the place `before first line`";
    assert_verb_message("PREPEND {", prepend);
    assert_verb_message("add {", "unknown verb `add`; write `insert {`");
    for (line, word) in [("remove {", "remove"), ("rm", "rm"), ("Del {", "del")] {
        assert_verb_message(line, &format!("unknown verb `{word}`; write `delete {{`"));
    }
    for word in ["change", "edit", "update", "set"] {
        assert_verb_message(word, &format!("unknown verb `{word}`; write `replace {{`"));
    }
    assert!(first_message("appendix {\n").starts_with("unknown verb `appendix`; write replace"));
}

#[test]
fn explains_verbs_that_the_notation_lacks() {
    for word in ["rename", "substitute"] {
        assert_verb_message(
            &format!("{word} {{"),
            &format!(
                "unknown verb `{word}`; write `sub {{` to change text in files. \
                 The notation cannot rename a file"
            ),
        );
    }
    for word in ["copy", "create", "new", "write"] {
        assert_verb_message(
            word,
            &format!(
                "unknown verb `{word}`; the notation has no such verb. \
                 The verbs are replace, delete, insert, move, and sub"
            ),
        );
    }
}

#[test]
fn names_the_tx_command_for_a_command_word() {
    for word in ["find", "peek", "commit", "undo", "diff", "status"] {
        let message = format!("`{word}` is a tx command, not a verb of a program; run `tx {word}`");
        assert_verb_message(word, &message);
        assert_verb_message(&format!("{word} {{"), &message);
        let (head, tail) = word.split_at(1);
        assert_verb_message(&format!("{}{tail}", head.to_uppercase()), &message);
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
        "remove the `2|` line numbers; they come from a read and are not part of a program",
    );
    rejects(
        "delete {\n  file a.py\n  14|  line\n  where|x\n}\n",
        3,
        "remove the `14|` line numbers",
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
        rejects(
            &source,
            5,
            "write `}` alone on its line; the notation has no comments",
        );
    }
    let source = "delete {\n  file a.py\n  line\n  where|x\n} // a|b\n";
    rejects(source, 5, "write `}` alone on its line");
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n}x\n",
        5,
        "expected `}`, found `}x`",
    );
    rejects(
        "delete {\n  file a.py\n  line\n  where|x\n} end\n",
        5,
        "expected `}`, found `} end`",
    );
    let text = "replace {\n  file a.py\n  line\n  where|x\n  with|} # y\n}\n";
    assert!(parse(text).is_ok());
}

#[test]
fn rejects_a_to_line_outside_move() {
    let message = "`to` lines are valid only in move; remove this line";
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
    assert!(!first_message(wrong).contains("valid only in move"));
}

#[test]
fn rejects_a_block_with_a_line_number() {
    let cases = [
        ("block indent:2", "write `block indent`, then `where|TEXT`"),
        ("block indent 2", "write `block indent`, then `where|TEXT`"),
        ("block brace:10", "write `block brace`, then `where|TEXT`"),
        (
            "block BRACKET 3",
            "write `block bracket`, then `where|TEXT`",
        ),
        ("block paren:7", "write `block paren`, then `where|TEXT`"),
        ("block para 1", "write `block para`, then `where|TEXT`"),
    ];
    for (head, fragment) in cases {
        let source = ok_delete_with(&format!("  {head}\n  where|x"));
        let message = first_message(&source);
        assert!(
            message.starts_with("a block has no line number; "),
            "{message}"
        );
        assert!(message.contains(fragment), "{message}");
    }
    let place = "insert {\n  file a.py\n  after block brace:10\n  where|x\n  with|y\n}\n";
    assert_eq!(
        first_message(place),
        "a block has no line number; write `after block brace`, then `where|TEXT` on the next line"
    );
    let before = place.replace("after block brace:10", "before block indent 2");
    assert!(first_message(&before).contains("write `before block indent`, then"));
    let moved = "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after block indent 2\n  to where|y\n}\n";
    assert_eq!(
        first_message(moved),
        "a block has no line number; write `to after block indent`, then `to where|TEXT` on the next line"
    );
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
    let message = "block needs a kind; write `block indent`, `block brace`, `block bracket`, \
                   `block paren` or `block para`";
    assert_eq!(
        first_message(&ok_delete_with("  block\n  where|x")),
        message
    );
    let after = "insert {\n  file a.py\n  after block\n  where|x\n  with|y\n}\n";
    assert_eq!(first_message(after), message);
    let before = after.replace("after", "before");
    assert_eq!(first_message(&before), message);
    let sub = "sub {\n  file a.py\n  block\n  where|x\n  find|a\n  with|b\n  expect 1\n}\n";
    assert_eq!(first_message(sub), message);
}

#[test]
fn explains_an_unknown_block_kind() {
    let tail = ". `indent` takes the lines below that have more indentation, \
                and `brace` takes a `{ }` pair";
    for kind in ["function", "class", "def"] {
        let source = ok_delete_with(&format!("  block {kind}\n  where|x"));
        assert_eq!(
            first_message(&source),
            format!(
                "unknown block kind `{kind}`; write indent, brace, bracket, paren or para{tail}"
            )
        );
    }
    let valid = ok_delete_with("  block para\n  where|x");
    assert!(parse(&valid).is_ok());
}

#[test]
fn rejects_a_quoted_path() {
    let cases = [
        ("file \"f.txt\"", "a path has no quotes; write `file f.txt`"),
        ("file 'f.txt'", "a path has no quotes; write `file f.txt`"),
        ("file \"f.txt", "a path has no quotes; write `file f.txt`"),
        ("file f.txt'", "a path has no quotes; write `file f.txt`"),
        (
            "file \"f.txt@v2\"",
            "a path has no quotes; write `file f.txt@v2`",
        ),
        (
            "file \"f.txt\"@v2",
            "a path has no quotes; write `file f.txt@v2`",
        ),
    ];
    for (field, message) in cases {
        let source = format!("delete {{\n  {field}\n  line\n  where|x\n}}\n");
        assert_eq!(first_message(&source), message, "for {field}");
    }
    let moved =
        "move {\n  file a.py\n  line\n  where|x\n  to file \"b.py\"\n  to after last line\n}\n";
    assert_eq!(
        first_message(moved),
        "a path has no quotes; write `to file b.py`"
    );
    let sub = "sub {\n  file a.py \"b.py\"\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n";
    assert_eq!(
        first_message(sub),
        "a path has no quotes; write `file a.py b.py`"
    );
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
    let message = "file takes one path, and a path cannot contain a space; several paths are \
                   valid only in sub with `all lines`";
    for source in [
        "delete {\n  file a.py b.py\n  line\n  where|x\n}\n",
        "delete {\n  file my file.py\n  line\n  where|x\n}\n",
        "delete {\n  file \"my file.py\"\n  line\n  where|x\n}\n",
        "replace {\n  file a.py b.py\n  line\n  where|x\n  with|y\n}\n",
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py c.py\n  to after last line\n}\n",
    ] {
        assert_eq!(first_message(source), message, "for {source}");
    }
    let sub = "sub {\n  file a.py b.py\n  all lines\n  find|x\n  with|y\n  expect 1\n}\n";
    assert!(parse(sub).is_ok());
}

fn note_of(source: &str) -> bool {
    failure_of(source).layout_note
}

const NOTE: &str = "\nAlso write exactly two spaces before each field line.";

#[test]
fn adds_the_layout_note_to_a_parse_error_with_bad_indent() {
    let one_space = "delete {\n file a.py\n  block function\n  where|x\n}\n";
    assert!(note_of(one_space));
    let text = failure_of(one_space).to_string();
    let first_error = text.lines().next().unwrap();
    assert!(first_error.starts_with("line 3: unknown block kind"));
    let (errors, help) = text.split_once("\n\n").unwrap();
    assert!(errors.ends_with(NOTE.trim_start()), "{errors}");
    assert!(help.starts_with("The form of delete:"));
    assert_eq!(count(&text, "Also write exactly"), 1);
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
    assert!(!failure_of(BAD_BLOCK).to_string().contains("Also write"));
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
    assert!(!failure.to_string().contains("Also write"));
    assert_eq!(failure.errors[0].help, Help::None);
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
    assert!(!failure.to_string().contains("Also write"));
    let other = "delete {\n file a.py\n  line\n  where|x\nend\n";
    assert!(note_of(other));
    let unindented_field = "delete {\n  file a.py\nblock function\n  where|x\n}\n";
    assert!(!note_of(unindented_field));
    let two = "delete {\n  file a.py\nblock function\n where|x\n}\n";
    assert!(note_of(two));
}

#[test]
fn rejects_a_lone_brace_with_the_verb_line_hint() {
    let message = "`{` goes on the verb line; write `VERB {`, for example `delete {`";
    assert_eq!(first_message("{\n"), message);
    assert_eq!(first_message("  {\n"), message);
    let split = failure_of("delete\n{\n  file a.py\n  line\n  where|x\n}\n");
    assert_eq!(split.errors.len(), 1);
    assert_eq!(split.errors[0].line, 1);
    assert!(
        split.errors[0]
            .message
            .contains("a statement starts with `delete {`")
    );
    assert!(first_message("{}\n").contains("this is JSON"));
}

#[test]
fn an_empty_line_number_gets_the_two_numbers_message() {
    let lines = |range: &str| {
        format!("delete {{\n  file a.py@v1\n  lines {range}\n  first|a\n  last|b\n}}\n")
    };
    assert_eq!(
        first_message(&lines("2..")),
        "write `lines A..B` with two numbers; found `lines 2..`"
    );
    assert_eq!(
        first_message(&lines("..3")),
        "write `lines A..B` with two numbers; found `lines ..3`"
    );
    assert!(first_message(&lines("..")).contains("found `lines ..`"));
    assert!(first_message(&lines("x..3")).contains("first line number must be a whole number"));
    assert!(first_message(&lines("0..3")).contains("above 0"));
    assert!(first_message(&lines("2..x")).contains("last line number must be a whole number"));
    assert!(parse(&lines("2..3")).is_ok());
}

#[test]
fn rejects_a_second_file_line_in_any_position() {
    let one = "a statement has one `file` line; write one statement for each file";
    let moved = "a statement has one `file` line; the destination of a move is `to file PATH`";
    let sub =
        "a statement has one `file` line; write the paths on that line, as in `file a.py b.py`";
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
    for (source, message) in cases {
        assert_eq!(first_message(source), message, "for {source}");
    }
    let to_file =
        "move {\n  file a.py\n  line\n  where|x\n  to file b.py\n  to after last line\n}\n";
    assert!(parse(to_file).is_ok());
    let wrong = "delete {\n  file a.py\n  line\n  where|x\n  to file b.py\n}\n";
    assert!(first_message(wrong).contains("valid only in move"));
    let text = "replace {\n  file a.py\n  line\n  where|x\n  with|file b.py\n}\n";
    assert!(parse(text).is_ok());
}
