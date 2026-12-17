use crate::ast::{Help, ParseFailure};
use crate::{
    BlockKind, Diagnostic, FileRef, Place, Program, Scope, Statement, Target, Verb, parse,
    reference, render_rejection,
};

const EXAMPLE_MOVE_AND_FIX: &str = "\
move
  file
    | pipeline.py
  target
    | block indent
  where
    | def parse_kv_pairs(
  to
    | parsers.py
  place
    | after last line

sub
  file
    | pipeline.py
  target
    | all lines
  find
    | ^(from parsers import .*)$
  with
    | $1, parse_kv_pairs
  expect
    | 1
end
";

const EXAMPLE_MORE: &str = "\
replace
  file
    | pricing.py@v1
  target
    | lines 147..149
  first
    | taxed =
  last
    | return discounted
  with
    |         clamped_discount = min(max(discount_pct, 0.0), 100.0)
    |         discounted = subtotal * (1.0 - clamped_discount / 100.0)
    |
    |         return round(total, 2)

delete
  file
    | legacy.py
  target
    | block indent
  where
    | def _old_helper(

insert
  file
    | parsers.py
  place
    | after line
  where
    | import csv
  with
    | import json

sub
  file
    | normalize.py
    | catalog.py
    | routes.py
  target
    | all lines
  find
    | \\bnormalize_slug\\b
  with
    | canonicalize_slug
  expect
    | 7

sub
  file
    | client.py
  target
    | block indent
  where
    | def fetch_user(
  find
    | timeout=5
  with
    | timeout=15
  expect
    | 1
end
";

const ALL_VERBS: &str = "\
replace
  file
    | a.py@v1
  target
    | lines 1..2
  first
    | x
  last
    | y
  with
    | z

delete
  file
    | a.py
  target
    | block brace
  where
    | fn main

insert
  file
    | a.py
  place
    | after line
  where
    | import os
  with
    | import sys

move
  file
    | a.py@v2
  target
    | lines 3..4
  first
    | p
  last
    | q
  to
    | b.py
  place
    | before block para
  where
    | hello

sub
  file
    | a.py
    | b.py
  target
    | all lines
  find
    | a|b
  with
    | $1
  expect
    | 2
end
";

const GOOD: &str = "delete\nfile\n| a.py\ntarget\n| line\nwhere\n| x\n";
const BAD_BLOCK: &str = "delete\nfile\n| a.py\ntarget\n| block function\nwhere\n| x\n";
const BAD_SUB: &str = "sub\nfile\n| a.py\nfind\n| x\nwith\n| y\nexpect\n| 1\n";
const BAD_REPLACE: &str = "replace\nfile\n| a.py\ntarget\n| line\nwhere\n| x\n";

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

fn failure_of(source: &str) -> ParseFailure {
    let Err(failure) = parse(source) else {
        panic!("accepted a program that must fail:\n{source}");
    };
    failure
}

fn first_text(source: &str) -> String {
    failure_of(source).errors[0].to_string()
}

fn count(text: &str, part: &str) -> usize {
    text.matches(part).count()
}

fn only_verb(source: &str) -> Verb {
    let program = parse(source).unwrap_or_else(|failure| panic!("{failure}\n{source}"));
    assert_eq!(program.statements.len(), 1);
    program.statements[0].verb.clone()
}

fn verbs_of(program: &Program) -> Vec<Verb> {
    program
        .statements
        .iter()
        .map(|statement| statement.verb.clone())
        .collect()
}

/// Parse, print, and parse again: the verbs must survive.
fn round_trips(source: &str) -> Program {
    let program = parse(source).unwrap_or_else(|failure| panic!("{failure}\n{source}"));
    let again = parse(&program.to_string()).unwrap();
    assert_eq!(verbs_of(&again), verbs_of(&program), "{source}");
    program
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
        first: Some("a | b".to_string()),
        last: Some("} \"c\" $1 \\ ".to_string()),
    }
}

fn all_targets() -> Vec<Target> {
    let mut targets = vec![
        lines_target(),
        Target::Line {
            where_text: " lead and trail".to_string(),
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
            where_text: "x { y ".to_string(),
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

fn sub_verb(files: Vec<FileRef>, scope: Scope) -> Verb {
    Verb::Sub {
        files,
        scope,
        find: "(a|b)\\s*$".to_string(),
        with: "$1$$ \"q\"".to_string(),
        expect: 12,
    }
}

fn generated_verbs() -> Vec<Verb> {
    let with = vec![
        "one".to_string(),
        String::new(),
        "  two | }".to_string(),
        " ".to_string(),
        "end".to_string(),
    ];
    let mut verbs = Vec::new();
    for target in all_targets() {
        let needs = matches!(target, Target::Lines { .. });
        verbs.push(Verb::Replace {
            files: vec![versioned("a.py", needs)],
            target: target.clone(),
            with: with.clone(),
        });
        verbs.push(Verb::Delete {
            files: vec![versioned("a.py", needs)],
            target: target.clone(),
        });
        for place in all_places() {
            verbs.push(Verb::Move {
                files: vec![versioned("a.py", needs)],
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
            files: vec![versioned("a.py", place_needs_version(&place))],
            place,
            with: with.clone(),
        });
    }
    verbs.push(Verb::Create {
        files: vec![file("n.txt", None)],
        with,
    });
    verbs.push(sub_verb(vec![file("a.py", None)], Scope::AllLines));
    verbs.push(sub_verb(
        vec![file("a.py", None), file("b.py", None), file("c.py", None)],
        Scope::AllLines,
    ));
    verbs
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
    let headers = printed
        .lines()
        .enumerate()
        .filter(|(_, text)| {
            matches!(
                *text,
                "replace" | "delete" | "insert" | "move" | "sub" | "create"
            )
        })
        .map(|(index, _)| index + 1);
    for (statement, header) in program.statements.iter_mut().zip(headers) {
        statement.line = header;
    }
    program
}

#[test]
fn parses_replace_with_lines_target() {
    let verb = only_verb(
        "replace\nfile\n| a.py@v3\ntarget\n| lines 5..5\nfirst\n| f\nlast\n| l\nwith\n| one\n|\nend\n",
    );
    assert_eq!(
        verb,
        Verb::Replace {
            files: vec![file("a.py", Some(3))],
            target: Target::Lines {
                start: 5,
                end: 5,
                first: Some("f".to_string()),
                last: Some("l".to_string()),
            },
            with: vec!["one".to_string(), String::new()],
        }
    );
}

#[test]
fn parses_delete_line_and_block_targets() {
    let verb = only_verb("delete\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nend\n");
    assert_eq!(
        verb,
        Verb::Delete {
            files: vec![file("a.py", None)],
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
        let source = format!("delete\nfile\n| a.py\ntarget\n| block {word}\nwhere\n| x\nend\n");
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
fn a_place_of_one_line_may_leave_out_first_and_last() {
    let source = "insert\nfile\n| a.py@v1\nplace\n| after lines 7..7\nwith\n| x\nend\n";
    let Verb::Insert { place, .. } = only_verb(source) else {
        panic!("not an insert");
    };
    let bare = Target::Lines {
        start: 7,
        end: 7,
        first: None,
        last: None,
    };
    assert_eq!(place, Place::After(bare));
    round_trips(source);
    // A span of several lines, and a target, still need both anchors.
    let wide = source.replace("7..7", "7..9");
    assert!(first_text(&wide).contains("expected `first`"), "{wide}");
    assert!(parse("delete\nfile\n| a.py@v1\ntarget\n| lines 7..7\nend\n").is_err());
    // A lone anchor is still an error: tx wants both or neither.
    let lone = source.replace("with", "last\n| y\nwith");
    assert!(first_text(&lone).contains("expected `first`"), "{lone}");
}

#[test]
fn parses_move_with_located_and_end_destinations() {
    let verb = only_verb(
        "move\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nto\n| b.py\nplace\n| before line\nwhere\n| y\nend\n",
    );
    assert_eq!(
        verb,
        Verb::Move {
            files: vec![file("a.py", None)],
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
        "move\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nto\n| b.py\nplace\n| after last line\nend\n",
    ) else {
        panic!("not a move");
    };
    assert_eq!(to_place, Place::AfterLastLine);
}

#[test]
fn parses_move_to_lines_destination_with_version() {
    let source = "move\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nto\n| b.py@v2\nplace\n| after lines 1..2\nfirst\n| p\nlast\n| q\nend\n";
    let Verb::Move { to_file, .. } = only_verb(source) else {
        panic!("not a move");
    };
    assert_eq!(to_file, file("b.py", Some(2)));
    round_trips(source);
}

#[test]
fn parses_create_with_the_lines_of_a_new_file() {
    let source = "create\nfile\n| src/new.py\nwith\n| import os\n|\n| print(os.sep)\nend\n";
    assert_eq!(
        only_verb(source),
        Verb::Create {
            files: vec![file("src/new.py", None)],
            with: vec![
                "import os".to_string(),
                String::new(),
                "print(os.sep)".to_string()
            ],
        }
    );
    round_trips(source);
}

#[test]
fn rejects_a_create_with_a_version_no_text_or_a_target() {
    rejects(
        "create\nfile\n| a.py@v1\nwith\n| x\nend\n",
        3,
        "a create names a new file, so it has no version",
    );
    rejects(
        "create\nfile\n| a.py\nend\n",
        4,
        "create statement has no `with` field",
    );
    rejects(
        "create\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nwith\n| y\nend\n",
        4,
        "`target` is not a field of a create statement",
    );
}

#[test]
fn parses_sub_with_all_lines_and_many_files() {
    let verb = only_verb(
        "sub\nfile\n| a.py\n| b.py\n| c.py\ntarget\n| all lines\nfind\n| x\nwith\n| y\nexpect\n| 3\nend\n",
    );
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
        ("target\n| line\nwhere\n| w\n", None),
        ("target\n| block para\nwhere\n| w\n", None),
        ("target\n| lines 1..9\nfirst\n| a\nlast\n| b\n", Some(1)),
    ];
    for (scope_text, version) in scopes {
        let path = version.map_or("a.py".to_string(), |number| format!("a.py@v{number}"));
        let source =
            format!("sub\nfile\n| {path}\n{scope_text}find\n| x\nwith\n|\nexpect\n| 1\nend\n");
        let Verb::Sub { scope, with, .. } = only_verb(&source) else {
            panic!("not a sub");
        };
        assert!(matches!(scope, Scope::Target(_)));
        assert_eq!(with, "");
    }
}

#[test]
fn parses_sub_line_without_where_as_the_line_that_find_matches() {
    let verb =
        only_verb("sub\nfile\n| a.py\ntarget\n| line\nfind\n| ^x$\nwith\n| y\nexpect\n| 1\nend\n");
    assert_eq!(
        verb,
        Verb::Sub {
            files: vec![file("a.py", None)],
            scope: Scope::MatchingLine,
            find: "^x$".to_string(),
            with: "y".to_string(),
            expect: 1,
        }
    );
}

#[test]
fn rejects_sub_line_without_where_when_find_does_not_follow() {
    rejects(
        "sub\nfile\n| a.py\ntarget\n| line\nwith\n| y\nfind\n| x\nexpect\n| 1\nend\n",
        6,
        "expected `where`",
    );
}

#[test]
fn parses_sub_span_of_one_line_without_first_and_last() {
    let verb = only_verb(
        "sub\nfile\n| a.py@v2\ntarget\n| lines 7..7\nfind\n| x\nwith\n| y\nexpect\n| 1\nend\n",
    );
    let Verb::Sub { scope, .. } = verb else {
        panic!("not a sub");
    };
    assert_eq!(
        scope,
        Scope::Target(Target::Lines {
            start: 7,
            end: 7,
            first: None,
            last: None,
        })
    );
    let wide =
        "sub\nfile\n| a.py@v2\ntarget\n| lines 7..8\nfind\n| x\nwith\n| y\nexpect\n| 1\nend\n";
    assert!(first_text(wide).contains("expected `first`"), "{wide}");
}

#[test]
fn keeps_special_characters_in_text_exactly() {
    let text = "  a | b } \"q\" 'r' $1 ${name} $$ \\n \\\\ {  ";
    let source =
        format!("replace\nfile\n| a.py\ntarget\n| line\nwhere\n| {text}\nwith\n| {text}\nend\n");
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
fn records_statement_lines() {
    let program = parse(ALL_VERBS).unwrap();
    let lines: Vec<usize> = program
        .statements
        .iter()
        .map(|statement| statement.line)
        .collect();
    assert_eq!(lines, vec![1, 13, 21, 31, 47]);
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
fn rejects_a_field_value_that_is_not_a_text_line() {
    let head = "insert\nfile\n| a.py\nplace\n| after last line\n";
    for value in ["with \"text\"", "with text", "with: x", "with = x"] {
        let text = first_text(&format!("{head}{value}\nend\n"));
        assert!(
            text.contains("a field name stands alone on its line")
                || text.contains("expected a verb, a field name"),
            "{value}: {text}"
        );
    }
}

#[test]
fn rejects_unknown_and_misplaced_fields() {
    rejects(
        "delete\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nwith\n| y\nend\n",
        8,
        "`with` is not a field of a delete statement",
    );
    rejects(
        "delete\nfile\n| a.py\nto\n| b.py\nend\n",
        4,
        "`to` is not a field of a delete statement",
    );
    rejects(
        "delete\ntarget\n| line\nfile\n| a.py\nend\n",
        2,
        "expected `file`",
    );
    rejects(
        "delete\nfile\n| a.py\ntarget\n| line\nfirst\n| x\nend\n",
        6,
        "expected `where`",
    );
    rejects(
        "delete\nfile\n| a.py\ntarget\n| block func\nwhere\n| x\nend\n",
        4,
        "unknown block kind `func`",
    );
    rejects(
        "delete\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nwhere\n| y\nend\n",
        8,
        "`where` is given twice",
    );
    rejects(
        "insert\nfile\n| a.py\nplace\n| before last line\nwith\n| x\nend\n",
        4,
        "expected `before TARGET`",
    );
}

#[test]
fn rejects_sub_problems_with_expect() {
    let head = "sub\nfile\n| a.py\ntarget\n| all lines\nfind\n| x\nwith\n| y\n";
    rejects(
        &format!("{head}end\n"),
        10,
        "sub statement has no `expect` field",
    );
    rejects(
        &format!("{head}expect\n| any\nend\n"),
        10,
        "`expect any` is not in v0",
    );
    rejects(
        &format!("{head}with\n| z\nexpect\n| 1\nend\n"),
        10,
        "`with` is given twice",
    );
    rejects(
        "sub\nfile\n| a.py\ntarget\n| all lines\nexpect\n| 1\nend\n",
        6,
        "expected `find`",
    );
    let source = "delete\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nexpect\n| 1\nend\n";
    rejects(source, 8, "`expect` is not a field of a delete statement");
}

#[test]
fn accepts_a_version_on_any_target_and_none_on_a_numbered_span() {
    let lines = "target\n| lines 1..2\nfirst\n| a\nlast\n| b\n";
    for source in [
        format!("replace\nfile\n| a.py\n{lines}with\n| x\nend\n"),
        format!("delete\nfile\n| a.py\n{lines}end\n"),
        "insert\nfile\n| a.py\nplace\n| before lines 1..2\nfirst\n| a\nlast\n| b\nwith\n| x\nend\n"
            .to_string(),
        "move\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nto\n| b.py\nplace\n| after lines 1..2\nfirst\n| a\nlast\n| b\nend\n"
            .to_string(),
        "sub\nfile\n| a.py\ntarget\n| lines 1..2\nfirst\n| a\nlast\n| b\nfind\n| x\nwith\n| y\nexpect\n| 1\nend\n"
            .to_string(),
        "delete\nfile\n| a.py@v1\ntarget\n| line\nwhere\n| x\nend\n".to_string(),
        "move\nfile\n| a.py@v1\ntarget\n| line\nwhere\n| x\nto\n| b.py@v1\nplace\n| after last line\nend\n"
            .to_string(),
        "delete\nfile\n| a.md@v1\ntarget\n| region\nfrom\n| a\nuntil\n| b\nend\n".to_string(),
    ] {
        round_trips(&source);
    }
    rejects(
        &format!("delete\nfile\n| a.py@3\n{lines}end\n"),
        3,
        "a version is `@v` and a number",
    );
}

#[test]
fn rejects_bad_numbers() {
    let lines = |range: &str| {
        format!("delete\nfile\n| a.py@v1\ntarget\n| lines {range}\nfirst\n| a\nlast\n| b\nend\n")
    };
    rejects(&lines("0..2"), 4, "above 0");
    rejects(&lines("01..2"), 4, "no leading zero");
    rejects(
        &lines("3..2"),
        4,
        "the first line number is above the second",
    );
    rejects(&lines("1.."), 4, "is not a span of two numbers");
    rejects(&lines("-1..2"), 4, "whole number");
    rejects(&lines("1"), 4, "is not a span of two numbers");
    rejects(&lines("99999999999999999999999..1"), 4, "whole number");
    let version = |text: &str| {
        format!("delete\nfile\n| a.py@{text}\ntarget\n| lines 1..2\nfirst\n| a\nlast\n| b\nend\n")
    };
    rejects(&version("v0"), 3, "above 0");
    rejects(&version("v01"), 3, "no leading zero");
    rejects(&version("3"), 3, "a version is `@v` and a number");
    let sub = |count: &str| {
        format!(
            "sub\nfile\n| a.py\ntarget\n| all lines\nfind\n| x\nwith\n| y\nexpect\n| {count}\nend\n"
        )
    };
    rejects(&sub("0"), 10, "above 0");
    rejects(&sub("01"), 10, "no leading zero");
    rejects(&sub("-2"), 10, "whole number");
    assert!(parse(&sub("10")).is_ok());
}

#[test]
fn rejects_an_empty_path() {
    rejects(
        "delete\nfile\n| @v1\ntarget\n| line\nwhere\n| x\nend\n",
        3,
        "a path is empty",
    );
}

#[test]
fn keeps_at_signs_in_paths() {
    let scoped = "packages/@scope/lib/index.ts";
    let Verb::Delete { files: parsed, .. } = only_verb(&format!(
        "delete\nfile\n| {scoped}\ntarget\n| line\nwhere\n| x\nend\n"
    )) else {
        panic!("not a delete");
    };
    assert_eq!(parsed, vec![file(scoped, None)]);
    let source = format!(
        "replace\nfile\n| {scoped}@v3\ntarget\n| lines 1..2\nfirst\n| a\nlast\n| b\nwith\n| z\nend\n"
    );
    let program = parse(&source).unwrap();
    let Verb::Replace { files: parsed, .. } = &program.statements[0].verb else {
        panic!("not a replace");
    };
    assert_eq!(*parsed, vec![file(scoped, Some(3))]);
    assert_eq!(parse(&program.to_string()), Ok(program));
}

#[test]
fn a_path_can_hold_a_space() {
    let Verb::Delete { files, .. } =
        only_verb("delete\nfile\n| my dir/a b.py\ntarget\n| line\nwhere\n| x\nend\n")
    else {
        panic!("not a delete");
    };
    assert_eq!(files, vec![file("my dir/a b.py", None)]);
}

#[test]
fn reports_one_error_for_each_statement() {
    let source = format!("{BAD_BLOCK}\n{GOOD}\n{BAD_SUB}\nend\n");
    assert_eq!(failure_of(&source).errors.len(), 2);
    let source = format!("{BAD_BLOCK}\n{BAD_SUB}\n{BAD_REPLACE}end\n");
    let failure = failure_of(&source);
    let second = count(BAD_BLOCK, "\n") + 2;
    let third = second + count(BAD_SUB, "\n") + 1;
    let lines: Vec<usize> = failure.errors.iter().map(|error| error.line).collect();
    assert_eq!(lines.len(), 3, "{failure}");
    assert!(lines[0] < second, "{lines:?}");
    assert!((second..third).contains(&lines[1]), "{lines:?}");
    assert!(lines[2] >= third, "{lines:?}");
    assert_eq!(failure.errors[0].form, Help::Form("delete"));
    assert_eq!(failure.errors[1].form, Help::Form("sub"));
    assert_eq!(failure.errors[2].form, Help::Form("replace"));
}

#[test]
fn good_statements_alone_have_no_failure() {
    assert!(parse(&format!("{GOOD}end\n")).is_ok());
}

#[test]
fn the_form_note_shows_each_failed_verb_once() {
    let text = failure_of(&format!("{BAD_BLOCK}\n{BAD_BLOCK}\nend\n")).to_string();
    assert_eq!(count(&text, "note: the form of delete\n"), 1, "{text}");
    let text = failure_of(&format!("{GOOD}\n{BAD_SUB}end\n")).to_string();
    assert_eq!(count(&text, "note: the form of delete\n"), 0, "{text}");
    assert_eq!(count(&text, "note: the form of sub\n"), 1, "{text}");
}

#[test]
fn the_verbs_note_comes_with_an_unknown_verb() {
    let text = failure_of("frobnicate\nend\n").to_string();
    assert_eq!(count(&text, "the verbs are"), 1, "{text}");
}

// The reference.

fn examples_of(text: &str) -> Vec<String> {
    let mut examples = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line == "  TX" {
            if let Some(example) = current.take() {
                examples.push(example);
            }
            continue;
        }
        if let Some(example) = &mut current {
            example.push_str(line.strip_prefix("  ").unwrap_or(line));
            example.push('\n');
            continue;
        }
        if line.starts_with("  tx exec ") && line.ends_with("<<'TX'") {
            current = Some(String::new());
        }
    }
    assert!(current.is_none(), "unterminated example in reference");
    examples
}

#[test]
fn the_example_in_the_reference_parses() {
    let examples = examples_of(&reference());
    assert_eq!(examples.len(), 2);
    let counts = [2, 1];
    for (example, expected_statements) in examples.iter().zip(counts) {
        let program = parse(example).unwrap();
        assert_eq!(program.statements.len(), expected_statements);
        assert_eq!(program.to_string(), *example);
    }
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
    for verb in ["replace", "delete", "insert", "move", "sub", "create"] {
        assert!(text.contains(&format!("\n{verb}: ")), "no entry for {verb}");
        assert!(
            text.contains(&format!("\n  {verb}\n    file\n")),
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
    assert!(!text.contains('{') || !text.contains("file {"));
}

#[test]
fn the_reference_teaches_the_span_requirements() {
    let text = reference();
    assert!(
        text.contains("PATH@vN"),
        "span form says the file needs @vN"
    );
    assert!(
        text.contains("required: the first line"),
        "span form says first is required\n{text}"
    );
    assert!(
        text.contains("required: the last line"),
        "span form says last is required\n{text}"
    );
}

#[test]
fn the_reference_teaches_that_sub_with_is_one_line() {
    let text = reference();
    let at = text.find("\nsub: ").expect("sub entry");
    let end = text[at..].find("\n\n").map_or(text.len(), |off| at + off);
    assert!(text[at..end].contains("with is one line"), "{text}");
}

#[test]
fn the_reference_teaches_that_one_line_fields_take_one_line() {
    let text = reference();
    assert_eq!(text.matches("takes one line").count(), 2, "{text}");
}

type Alternative = (Vec<String>, bool);

type TargetHead = (&'static str, Vec<(&'static str, &'static str)>, bool);

/// A target head, the fields that follow it, and whether it needs a version.
fn target_heads() -> Vec<TargetHead> {
    let mut heads = vec![
        ("line", vec![("where", "x")], false),
        ("lines 2..3", vec![("first", "a"), ("last", "b")], true),
    ];
    for kind in [
        "block indent",
        "block brace",
        "block bracket",
        "block paren",
        "block para",
    ] {
        heads.push((kind, vec![("where", "x")], false));
    }
    heads
}

fn field_block(name: &str, head: &str, extras: &[(&str, &str)]) -> Vec<String> {
    let mut lines = vec![format!("  {name}"), format!("    | {head}")];
    for (field, text) in extras {
        lines.push(format!("  {field}"));
        lines.push(format!("    | {text}"));
    }
    lines
}

fn target_alternatives() -> Vec<Alternative> {
    let mut targets = Vec::new();
    for (head, extras, versioned) in target_heads() {
        targets.push((field_block("target", head, &extras), versioned));
    }
    targets
}

fn place_alternatives() -> Vec<Alternative> {
    let mut places = Vec::new();
    for fixed in ["before first line", "after last line"] {
        places.push((field_block("place", fixed, &[]), false));
    }
    for word in ["before", "after"] {
        for (head, extras, versioned) in target_heads() {
            let head = format!("{word} {head}");
            places.push((field_block("place", &head, &extras), versioned));
        }
    }
    places
}

fn scope_alternatives() -> Vec<Alternative> {
    let mut scopes = vec![(field_block("target", "all lines", &[]), false)];
    scopes.extend(target_alternatives());
    scopes
}

fn path_for(versioned: bool) -> &'static str {
    if versioned { "a.py@v1" } else { "a.py" }
}

/// Fill the placeholders of a form with sample values. Each alternative
/// is a list of lines and says whether it needs a versioned path.
struct Fill {
    target: Alternative,
    place: Alternative,
    scope: Alternative,
}

fn fill_form(form: &str, fill: &Fill) -> String {
    let lines: Vec<&str> = form.lines().collect();
    let mut program = String::new();
    for (index, line) in lines.iter().enumerate() {
        let before = index.checked_sub(1).map_or("", |at| lines[at].trim());
        let after = lines.get(index + 1).map_or("", |next| next.trim());
        let versioned = match after {
            "TARGET" => fill.target.1,
            "PLACE" => fill.place.1,
            "SCOPE" => fill.scope.1,
            _ => false,
        };
        let replacement: Vec<String> = match line.trim() {
            "| PATH" if before == "to" => vec![format!("    | b/{}", path_for(versioned))],
            "| PATH" => vec![format!("    | {}", path_for(versioned))],
            "TARGET" => fill.target.0.clone(),
            "PLACE" => fill.place.0.clone(),
            "SCOPE" => fill.scope.0.clone(),
            "| TEXT" => vec!["    | x".to_string()],
            "| PATTERN" => vec!["    | a.c".to_string()],
            "| N" => vec!["    | 1".to_string()],
            _ => vec![(*line).to_string()],
        };
        for text in replacement {
            program.push_str(&text);
            program.push('\n');
        }
    }
    program.push_str("end\n");
    program
}

fn unused() -> Alternative {
    (vec!["UNUSED".to_string()], false)
}

#[test]
fn every_form_with_every_alternative_parses() {
    let mut parsed = 0;
    for entry in &crate::reference::VERB_TABLE {
        let uses = |part: &str| entry.parts.contains(&part);
        let targets = if uses("TARGET") {
            target_alternatives()
        } else {
            vec![unused()]
        };
        let places = if uses("PLACE") {
            place_alternatives()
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
        target: (field_block("target", "after last line", &[]), false),
        place: unused(),
        scope: unused(),
    };
    assert!(parse(&fill_form(delete.form, &fill)).is_err());
    let insert = crate::reference::verb_entry("insert").unwrap();
    let fill = Fill {
        target: unused(),
        place: (field_block("place", "line", &[("where", "x")]), false),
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
                if line.trim() == part {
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
fn a_place_gives_its_target() {
    assert_eq!(Place::BeforeFirstLine.target(), None);
    assert_eq!(
        Place::Before(lines_target()).target(),
        Some(&lines_target())
    );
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
        "delete\nfile\n| a.py\nwhere\n|\nend\n",
        "delete\nfile\n| a.py\ntarget\n| line\nwhere\n| x\nend\n\n\nextra\n",
        "replace\nfile\n| a.py\n\ntarget\n| line\nend\n",
        "append\nend\n",
        "# why\n",
        "sub\nfile\n| a.py\ntarget\n| all lines\nfind\n| x\nwith\n| y\nexpect\n| 0\nend\n",
        "delete\nfile\n| a.py\ntarget\n| block\nwhere\n| x\nend\n",
        "\u{fc}\nend\n",
        "create\nfile\n| a\nwith\n| x\n|x\nend\n",
        "create\nfile\n| a\nwith\n| x\n",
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
fn a_long_program_line_is_clipped_in_the_reply() {
    let wrap = |value: &str| {
        format!("replace\nfile\n| a.txt\ntarget\n| line\nwhere\n| x\n| {value}\nwith\n| y\nend\n")
    };
    for filler in ["x", "\u{65e5}"] {
        let text = render_rejection(&failure_of(&wrap(&filler.repeat(5000))).errors);
        for row in text.lines() {
            assert!(row.chars().count() <= 300, "{} chars", row.chars().count());
        }
        assert!(text.contains("..."), "{text}");
    }
    let short = render_rejection(&failure_of(&wrap("short")).errors);
    assert!(short.contains("8 | | short"), "{short}");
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
