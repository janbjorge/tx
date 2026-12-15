use crate::{BlockKind, FileRef, Place, Program, Scope, Statement, Target, Verb, print_pipe};

fn file(path: &str) -> FileRef {
    FileRef {
        path: path.to_string(),
        version: None,
    }
}

fn one(verb: Verb) -> Program {
    Program {
        statements: vec![Statement { line: 1, verb }],
    }
}

fn lines(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_string()).collect()
}

fn line_target(text: &str) -> Target {
    Target::Line {
        where_text: text.to_string(),
    }
}

#[test]
fn replace_with_empty_and_space_only_lines() {
    let program = one(Verb::Replace {
        files: vec![file("a.py")],
        target: Target::Block {
            kind: BlockKind::Indent,
            where_text: "def f(".to_string(),
        },
        with: lines(&["def f():", "", " ", "    return 1"]),
    });
    assert_eq!(
        print_pipe(&program),
        "replace\n  file\n    | a.py\n  target\n    | block indent\n  where\n    | def f(\n  with\n    | def f():\n    |\n    |  \n    |     return 1\nend\n"
    );
}

#[test]
fn delete_region() {
    let program = one(Verb::Delete {
        files: vec![file("a.rs"), file("b.rs")],
        target: Target::Region {
            from: "// begin".to_string(),
            until: "// end".to_string(),
        },
    });
    assert_eq!(
        print_pipe(&program),
        "delete\n  file\n    | a.rs\n    | b.rs\n  target\n    | region\n  from\n    | // begin\n  until\n    | // end\nend\n"
    );
}

#[test]
fn insert_after_lines_with_empty_anchor() {
    let program = one(Verb::Insert {
        files: vec![FileRef {
            path: "n.md".to_string(),
            version: Some(2),
        }],
        place: Place::After(Target::Lines {
            start: 12,
            end: 15,
            first: Some("## Summary".to_string()),
            last: Some(String::new()),
        }),
        with: lines(&["x"]),
    });
    assert_eq!(
        print_pipe(&program),
        "insert\n  file\n    | n.md@v2\n  place\n    | after lines 12..15\n  first\n    | ## Summary\n  last\n    |\n  with\n    | x\nend\n"
    );
}

#[test]
fn insert_edges_and_place_of_one_line() {
    let bare = Target::Lines {
        start: 7,
        end: 7,
        first: None,
        last: None,
    };
    for (place, text) in [
        (Place::BeforeFirstLine, "before first line"),
        (Place::AfterLastLine, "after last line"),
        (Place::Before(bare), "before lines 7..7"),
    ] {
        let program = one(Verb::Insert {
            files: vec![file("a")],
            place,
            with: lines(&["x"]),
        });
        assert_eq!(
            print_pipe(&program),
            format!("insert\n  file\n    | a\n  place\n    | {text}\n  with\n    | x\nend\n")
        );
    }
}

#[test]
fn move_then_sub_with_blank_line_between() {
    let program = Program {
        statements: vec![
            Statement {
                line: 1,
                verb: Verb::Move {
                    files: vec![file("p.py")],
                    target: Target::Block {
                        kind: BlockKind::Indent,
                        where_text: "def g(".to_string(),
                    },
                    to_file: file("q.py"),
                    to_place: Place::AfterLastLine,
                },
            },
            Statement {
                line: 9,
                verb: Verb::Sub {
                    files: vec![file("p.py")],
                    scope: Scope::AllLines,
                    find: "^(a)$".to_string(),
                    with: "$1, g".to_string(),
                    expect: 1,
                },
            },
        ],
    };
    assert_eq!(
        print_pipe(&program),
        "move\n  file\n    | p.py\n  target\n    | block indent\n  where\n    | def g(\n  to\n    | q.py\n  place\n    | after last line\n\nsub\n  file\n    | p.py\n  target\n    | all lines\n  find\n    | ^(a)$\n  with\n    | $1, g\n  expect\n    | 1\nend\n"
    );
}

#[test]
fn sub_matching_line_and_scoped_target() {
    let matching = one(Verb::Sub {
        files: vec![file("a")],
        scope: Scope::MatchingLine,
        find: "x".to_string(),
        with: "y".to_string(),
        expect: 2,
    });
    assert!(print_pipe(&matching).contains("  target\n    | line\n  find\n"));
    let scoped = one(Verb::Sub {
        files: vec![file("a")],
        scope: Scope::Target(line_target("fn main")),
        find: "x".to_string(),
        with: "y".to_string(),
        expect: 1,
    });
    assert!(print_pipe(&scoped).contains("  target\n    | line\n  where\n    | fn main\n  find\n"));
}

#[test]
fn create_prints_hostile_text_as_is() {
    let program = one(Verb::Create {
        files: vec![file("new.txt")],
        with: lines(&[
            "| pipe", "}", "end", "with", "replace", "  where", "a | b", "tail ", "\ttab",
        ]),
    });
    assert_eq!(
        print_pipe(&program),
        "create\n  file\n    | new.txt\n  with\n    | | pipe\n    | }\n    | end\n    | with\n    | replace\n    |   where\n    | a | b\n    | tail \n    | \ttab\nend\n"
    );
}
