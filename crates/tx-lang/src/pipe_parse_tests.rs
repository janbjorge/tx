use crate::{BlockKind, FileRef, Place, Program, Scope, Target, Verb, parse, print_pipe};

fn ok(source: &str) -> Program {
    parse(source).unwrap_or_else(|error| panic!("{error}"))
}

fn err(source: &str) -> String {
    match parse(source) {
        Ok(program) => panic!("parsed, but should fail: {program:?}"),
        Err(error) => error.to_string(),
    }
}

fn file(path: &str) -> FileRef {
    FileRef {
        path: path.to_string(),
        version: None,
    }
}

fn texts(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_string()).collect()
}

fn verbs(program: &Program) -> Vec<Verb> {
    program
        .statements
        .iter()
        .map(|statement| statement.verb.clone())
        .collect()
}

fn line_target(text: &str) -> Target {
    Target::Line {
        where_text: text.to_string(),
    }
}

const REPLACE: &str = "replace\n  file\n    | a.rs\n  target\n    | line\n  where\n    | fn x\n  with\n    | y\nend\n";

#[test]
fn replace_reads_its_fields() {
    let program = ok(REPLACE);
    assert_eq!(program.statements.len(), 1);
    assert_eq!(program.statements[0].line, 1);
    assert_eq!(
        program.statements[0].verb,
        Verb::Replace {
            files: vec![file("a.rs")],
            target: line_target("fn x"),
            with: texts(&["y"]),
        }
    );
}

#[test]
fn delete_reads_a_region() {
    let program =
        ok("delete\n file\n  | a\n target\n  | region\n from\n  | begin\n until\n  | stop\nend\n");
    assert_eq!(
        verbs(&program),
        vec![Verb::Delete {
            files: vec![file("a")],
            target: Target::Region {
                from: "begin".to_string(),
                until: "stop".to_string(),
            },
        }]
    );
}

#[test]
fn insert_reads_a_place_of_one_line_and_the_edges() {
    let program = ok(
        "insert\nfile\n| a\nplace\n| after lines 10..10\nwith\n| x\n\ninsert\nfile\n| a\nplace\n| before first line\nwith\n| x\n\ninsert\nfile\n| a\nplace\n| after last line\nwith\n| x\nend\n",
    );
    let places: Vec<Place> = verbs(&program)
        .into_iter()
        .map(|verb| match verb {
            Verb::Insert { place, .. } => place,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        places,
        vec![
            Place::After(Target::Lines {
                start: 10,
                end: 10,
                first: None,
                last: None,
            }),
            Place::BeforeFirstLine,
            Place::AfterLastLine,
        ]
    );
}

#[test]
fn move_takes_the_where_of_both_sides_by_position() {
    let program = ok(
        "move\n  file\n    | p.py\n  target\n    | block indent\n  where\n    | def a(\n  to\n    | q.py\n  place\n    | after line\n  where\n    | def b(\nend\n",
    );
    assert_eq!(
        verbs(&program),
        vec![Verb::Move {
            files: vec![file("p.py")],
            target: Target::Block {
                kind: BlockKind::Indent,
                where_text: "def a(".to_string(),
            },
            to_file: file("q.py"),
            to_place: Place::After(line_target("def b(")),
        }]
    );
}

#[test]
fn move_needs_to() {
    let text = err(
        "move\n  file\n    | p.py\n  target\n    | line\n  where\n    | x\n  place\n    | after last line\nend\n",
    );
    assert!(text.contains("expected `to`"), "{text}");
}

#[test]
fn sub_reads_scope_find_with_and_expect() {
    let program = ok(
        "sub\n  file\n    | a.rs\n    | b.rs\n  target\n    | all lines\n  find\n    | old\n  with\n    | new\n  expect\n    | 4\nend\n",
    );
    assert_eq!(
        verbs(&program),
        vec![Verb::Sub {
            files: vec![file("a.rs"), file("b.rs")],
            scope: Scope::AllLines,
            find: "old".to_string(),
            with: "new".to_string(),
            expect: 4,
        }]
    );
}

#[test]
fn create_reads_lines() {
    let program = ok("create\n  file\n    | n.txt\n  with\n    | one\n    |\n    | three\nend\n");
    assert_eq!(
        verbs(&program),
        vec![Verb::Create {
            files: vec![file("n.txt")],
            with: texts(&["one", "", "three"]),
        }]
    );
}

#[test]
fn a_span_keeps_an_empty_last_line_text() {
    let program = ok(
        "replace\n  file\n    | notes.md@v2\n  target\n    | lines 12..15\n  first\n    | ## Summary\n  last\n    |\n  with\n    | ## Overview\nend\n",
    );
    let Verb::Replace { target, files, .. } = &program.statements[0].verb else {
        panic!("not a replace");
    };
    assert_eq!(files[0].version, Some(2));
    assert_eq!(
        target,
        &Target::Lines {
            start: 12,
            end: 15,
            first: Some("## Summary".to_string()),
            last: Some(String::new()),
        }
    );
}

fn with_lines(body: &str) -> Vec<String> {
    let source = format!("create\n  file\n    | n\n  with\n{body}end\n");
    match ok(&source).statements.remove(0).verb {
        Verb::Create { with, .. } => with,
        other => panic!("{other:?}"),
    }
}

#[test]
fn empty_line_is_a_bar_with_or_without_a_space() {
    assert_eq!(with_lines("    |\n    | x\n"), texts(&["", "x"]));
    assert_eq!(with_lines("    | \n    | x\n"), texts(&["", "x"]));
}

#[test]
fn a_bar_with_two_spaces_is_one_space() {
    assert_eq!(with_lines("    |  \n    | x\n"), texts(&[" ", "x"]));
}

#[test]
fn text_is_exact() {
    let body = "    | }\n    | | pipe\n    |   indented\n    | tail \n    | \ttab\n    | end\n    | with\n";
    assert_eq!(
        with_lines(body),
        texts(&["}", "| pipe", "  indented", "tail ", "\ttab", "end", "with"])
    );
}

#[test]
fn bar_without_a_space_is_an_error() {
    let text = err("create\n  file\n    | n\n  with\n    |x\nend\n");
    assert!(text.contains("error: expected a space after '|'"), "{text}");
    assert!(text.contains("help: write '| x'"), "{text}");
    assert!(text.contains("--> program:5"), "{text}");
}

#[test]
fn blank_line_inside_a_field_is_an_error() {
    let text = err("create\n  file\n    | n\n  with\n    | a\n\n    | b\nend\n");
    assert!(text.contains("error: blank line inside 'with'"), "{text}");
    assert!(text.contains("help: write '|' for an empty line"), "{text}");
    assert!(text.contains("--> program:6"), "{text}");
    let text = err("create\n  file\n\n    | n\n  with\n    | a\nend\n");
    assert!(text.contains("blank line inside 'file'"), "{text}");
}

#[test]
fn blank_lines_between_fields_and_statements_are_layout() {
    let spaced = "\n\nreplace\n\n  file\n    | a.rs\n\n  target\n    | line\n\n  where\n    | fn x\n\n  with\n    | y\n\n\nend\n\n\n";
    let program = ok(spaced);
    assert_eq!(verbs(&program), verbs(&ok(REPLACE)));
    assert_eq!(program.statements[0].line, 3);
}

#[test]
fn a_blank_line_may_hold_spaces_and_tabs() {
    let program = ok(
        "replace\n  file\n    | a.rs\n \t \n  target\n    | line\n  where\n    | fn x\n  with\n    | y\nend\n",
    );
    assert_eq!(verbs(&program), verbs(&ok(REPLACE)));
}

#[test]
fn indent_is_layout() {
    let flat = "replace\nfile\n| a.rs\ntarget\n| line\nwhere\n| fn x\nwith\n| y\nend\n";
    let tabs = "\treplace\n\t\tfile\n\t\t\t| a.rs\n\t\ttarget\n\t\t\t| line\n\t\twhere\n\t\t\t| fn x\n\t\twith\n\t\t\t| y\n\tend\n";
    assert_eq!(verbs(&ok(flat)), verbs(&ok(REPLACE)));
    assert_eq!(verbs(&ok(tabs)), verbs(&ok(REPLACE)));
}

#[test]
fn trailing_spaces_after_names_are_layout() {
    let text = "replace  \n  file \t\n    | a.rs\n  target \n    | line\n  where  \n    | fn x\n  with\t\n    | y\nend  \n";
    assert_eq!(verbs(&ok(text)), verbs(&ok(REPLACE)));
}

#[test]
fn text_after_a_name_is_an_error() {
    let text = err(
        "replace\n  file\n    | a.rs\n  target\n    | block brace\n  where fn timeout(\n  with\n    | y\nend\n",
    );
    assert!(
        text.contains("error: a field name stands alone on its line"),
        "{text}"
    );
    assert!(
        text.contains("help: write 'where' and then '| fn timeout('"),
        "{text}"
    );
    assert!(text.contains("--> program:6"), "{text}");
    let text = err("create\n  file\n    | a\n  with | x\nend\n");
    assert!(
        text.contains("a field name stands alone on its line"),
        "{text}"
    );
    let text = err("create x\n  file\n    | a\n  with\n    | x\nend\n");
    assert!(text.contains("a verb stands alone on its line"), "{text}");
}

#[test]
fn field_without_a_text_line_is_an_error() {
    let text = err("delete\n  file\n  target\n    | line\n  where\n    | x\nend\n");
    assert!(
        text.contains("error: expected a '| ' line after 'file'"),
        "{text}"
    );
    assert!(text.contains("--> program:2"), "{text}");
    let text = err("create\n  file\n    | a\n  with\nend\n");
    assert!(text.contains("expected a '| ' line after 'with'"), "{text}");
}

#[test]
fn field_line_counts() {
    let text = err(
        "replace\n  file\n    | a\n  target\n    | line\n  where\n    | x\n    | y\n  with\n    | z\nend\n",
    );
    assert!(text.contains("error: 'where' takes one line"), "{text}");
    assert!(text.contains("--> program:8"), "{text}");
    let text = err(
        "delete\n  file\n    | a\n  target\n    | line\n    | block brace\n  where\n    | x\nend\n",
    );
    assert!(text.contains("error: 'target' takes one line"), "{text}");
    let text = err(
        "sub\n  file\n    | a\n  target\n    | all lines\n  find\n    | x\n  with\n    | y\n    | z\n  expect\n    | 1\nend\n",
    );
    assert!(text.contains("second line of `with`"), "{text}");
    let text = err(
        "sub\n  file\n    | a\n  target\n    | all lines\n  find\n    | x\n  with\n    | y\n  expect\n    | 1\n    | 2\nend\n",
    );
    assert!(text.contains("'expect' takes one line"), "{text}");
    let text = err("create\n  file\n    | a\n    | b\n  with\n    | y\nend\n");
    assert!(text.contains("more than one file"), "{text}");
    let text = err(
        "move\n  file\n    | a\n    | b\n  target\n    | line\n  where\n    | x\n  to\n    | c\n  place\n    | after last line\nend\n",
    );
    assert!(text.contains("more than one source file"), "{text}");
    let text = err(
        "move\n  file\n    | a\n  target\n    | line\n  where\n    | x\n  to\n    | c\n    | d\n  place\n    | after last line\nend\n",
    );
    assert!(text.contains("more than one destination file"), "{text}");
    let program = ok(
        "replace\n  file\n    | a\n    | b\n  target\n    | line\n  where\n    | x\n  with\n    | y\n    | z\nend\n",
    );
    let Verb::Replace { files, with, .. } = &program.statements[0].verb else {
        panic!("not a replace");
    };
    assert_eq!((files.len(), with.len()), (2, 2));
}

#[test]
fn empty_search_text_is_an_error() {
    let text = err("delete\n  file\n    | a\n  target\n    | line\n  where\n    |\nend\n");
    assert!(text.contains("error: 'where' is empty"), "{text}");
    assert!(text.contains("--> program:6"), "{text}");
    let text = err(
        "delete\n  file\n    | a\n  target\n    | region\n  from\n    | \n  until\n    | x\nend\n",
    );
    assert!(text.contains("'from' is empty"), "{text}");
    let text = err(
        "delete\n  file\n    | a\n  target\n    | region\n  from\n    | x\n  until\n    |\nend\n",
    );
    assert!(text.contains("'until' is empty"), "{text}");
    let text = err(
        "sub\n  file\n    | a\n  target\n    | all lines\n  find\n    |\n  with\n    | y\n  expect\n    | 1\nend\n",
    );
    assert!(text.contains("'find' is empty"), "{text}");
}

#[test]
fn empty_first_and_last_are_text_of_an_empty_line() {
    let program = ok(
        "delete\n  file\n    | a@v1\n  target\n    | lines 3..4\n  first\n    |\n  last\n    |\nend\n",
    );
    let Verb::Delete { target, .. } = &program.statements[0].verb else {
        panic!("not a delete");
    };
    assert_eq!(
        target,
        &Target::Lines {
            start: 3,
            end: 4,
            first: Some(String::new()),
            last: Some(String::new()),
        }
    );
}

#[test]
fn no_end_line_is_an_error() {
    let text = err("create\n  file\n    | a\n  with\n    | x\n");
    assert!(
        text.contains("error: the program has no 'end' line"),
        "{text}"
    );
    assert!(
        text.contains("note: the program may be cut off; nothing is staged"),
        "{text}"
    );
    assert!(text.contains("--> program:5"), "{text}");
    let text = err("create\n  file\n    | a\n  with\n    | x\nend");
    assert!(text.contains("'end' line has no line end"), "{text}");
}

#[test]
fn text_after_end_is_an_error() {
    let text = err("create\n  file\n    | a\n  with\n    | x\nend\nreplace\n");
    assert!(text.contains("text after the 'end' line"), "{text}");
    assert!(text.contains("--> program:7"), "{text}");
    ok("create\n  file\n    | a\n  with\n    | x\nend\n\n \t\n");
}

#[test]
fn line_of_no_known_kind_is_an_error() {
    let text = err("create\n  file\n    | a\n  bogus\n    | x\nend\n");
    assert!(
        text.contains("error: expected a verb, a field name, a '|' line, or 'end'"),
        "{text}"
    );
    assert!(text.contains("--> program:4"), "{text}");
    let text = err("REPLACE\n");
    assert!(text.contains("write 'replace' in lowercase"), "{text}");
    let text = err("create\n  File\n    | a\nend\n");
    assert!(text.contains("write 'file' in lowercase"), "{text}");
}

#[test]
fn carriage_return_is_an_error() {
    let text = err("create\r\n  file\r\n    | a\r\n  with\r\n    | x\r\nend\r\n");
    assert!(text.contains("carriage return found"), "{text}");
    assert!(text.contains("--> program:1"), "{text}");
}

#[test]
fn a_leading_byte_order_mark_is_dropped() {
    let marked = format!("\u{feff}{REPLACE}");
    assert_eq!(verbs(&ok(&marked)), verbs(&ok(REPLACE)));
}

#[test]
fn old_brace_form_is_an_error_with_the_statement_in_pipe_notation() {
    let text = err(
        "replace {\n  file { a.rs }\n  target { line }\n  where { x }\n  with {\n    y\n     z\n  }\n}\n",
    );
    assert!(text.contains("error: tx exec has no braces"), "{text}");
    let help = "help: write\nreplace\n  file\n    | a.rs\n  target\n    | line\n  where\n    | x\n  with\n    | y\n    |  z\n";
    assert!(text.contains(help), "{text}");
    assert!(
        text.contains("error: program rejected with 1 error"),
        "{text}"
    );
}

#[test]
fn old_brace_move_flattens_its_to_block() {
    let text = err(
        "move {\n  file { p.py }\n  target { line }\n  where { a }\n  to {\n    file { q.py }\n    place { after last line }\n  }\n}\n",
    );
    let help = "help: write\nmove\n  file\n    | p.py\n  target\n    | line\n  where\n    | a\n  to\n    | q.py\n  place\n    | after last line\n";
    assert!(text.contains(help), "{text}");
}

#[test]
fn stray_brace_lines_and_one_line_statements_are_brace_errors() {
    let text = err("delete\n  file\n    | a\n  target { line }\n  where\n    | x\nend\n");
    assert!(text.contains("tx exec has no braces"), "{text}");
    let text = err("delete { file { a } target { line } where { x } }\n");
    assert!(text.contains("tx exec has no braces"), "{text}");
    let text = err("}\n");
    assert!(text.contains("tx exec has no braces"), "{text}");
}

#[test]
fn a_bar_without_a_field_or_a_statement_is_an_error() {
    let text = err("| x\nend\n");
    assert!(text.contains("outside a statement"), "{text}");
    let text = err("create\n| x\nend\n");
    assert!(text.contains("has no field name above it"), "{text}");
    let text = err("end\n");
    assert!(text.contains("the program is empty"), "{text}");
    let text = err("\n \n");
    assert!(text.contains("the program is empty"), "{text}");
}

#[test]
fn one_error_for_each_bad_statement() {
    let text = err(
        "delete\n  file\n    | a\n  target\n    | line\n  where\n    |\n\ncreate\n  file\n    | b\n  with\n\nend\n",
    );
    assert!(text.contains("'where' is empty"), "{text}");
    assert!(text.contains("expected a '| ' line after 'with'"), "{text}");
    assert!(text.contains("program rejected with 2 errors"), "{text}");
}

#[test]
fn fields_out_of_order_and_missing_fields_keep_their_errors() {
    let text = err(
        "replace\n  file\n    | a\n  with\n    | y\n  target\n    | line\n  where\n    | x\nend\n",
    );
    assert!(text.contains("expected `target`"), "{text}");
    let text = err("replace\n  file\n    | a\n  target\n    | line\n  where\n    | x\nend\n");
    assert!(
        text.contains("replace statement has no `with` field"),
        "{text}"
    );
    assert!(text.contains("--> program:8"), "{text}");
    let text = err("frobnicate\n  file\n    | a\nend\n");
    assert!(text.contains("expected a verb, a field name"), "{text}");
}

fn hostile() -> Program {
    let mut program = ok(REPLACE);
    program.statements.push(crate::Statement {
        line: 11,
        verb: Verb::Create {
            files: vec![file("new.txt")],
            with: texts(&[
                "| pipe",
                "}",
                "end",
                "with",
                "replace",
                "  where",
                "a | b",
                "tail ",
                "\ttab",
                "",
                " ",
                "  ",
                "end of text",
                "}",
            ]),
        },
    });
    program.statements.push(crate::Statement {
        line: 30,
        verb: Verb::Move {
            files: vec![file("p.py")],
            target: Target::Block {
                kind: BlockKind::Brace,
                where_text: "fn a(".to_string(),
            },
            to_file: file("q.py"),
            to_place: Place::Before(line_target("fn b(")),
        },
    });
    program
}

#[test]
fn print_then_parse_gives_the_same_program() {
    let program = hostile();
    let printed = print_pipe(&program);
    let again = ok(&printed);
    assert_eq!(verbs(&again), verbs(&program));
    assert_eq!(print_pipe(&again), printed);
    assert_eq!(program.to_string(), printed);
}

#[test]
fn printed_statement_lines_are_the_lines_of_the_input() {
    let printed = print_pipe(&hostile());
    let again = ok(&printed);
    assert_eq!(again.statements[0].line, 1);
    assert_eq!(printed.lines().nth(10), Some("create"));
    assert_eq!(again.statements[1].line, 11);
}

#[test]
fn every_proper_prefix_of_a_printed_program_fails() {
    let printed = print_pipe(&hostile());
    for cut in 0..printed.len() {
        if printed.is_char_boundary(cut) {
            assert!(
                parse(&printed[..cut]).is_err(),
                "prefix of {cut} bytes parsed"
            );
        }
    }
}

#[test]
fn reindenting_and_spacing_give_the_same_program() {
    let printed = print_pipe(&hostile());
    let mut spaced = String::new();
    for line in printed.lines() {
        if line.trim_start().starts_with('|') {
            spaced.push_str("\t\t");
            spaced.push_str(line.trim_start());
        } else {
            spaced.push_str("  \n   ");
            spaced.push_str(line);
        }
        spaced.push('\n');
    }
    assert_eq!(verbs(&ok(&spaced)), verbs(&hostile()));
}
