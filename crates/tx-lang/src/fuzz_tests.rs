//! Property tests for the parser and the canonical printer.
//!
//! The generator builds trees from the grammar of `tx exec --help`. Each
//! restriction on a generated value cites the rule that forces it.

mod coverage;
mod repair;

use proptest::prelude::*;
use proptest::sample::{Index, select};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::lines::FIELD_NAMES;
use crate::{
    BlockKind, FileRef, Place, Program, Scope, Statement, Target, Verb, parse, render_rejection,
};

const BYTE_ORDER_MARK: char = '\u{feff}';

// A value never holds a line end: the notation reads one value line per
// program line, and the parser rejects a carriage return.
fn raw_text() -> BoxedStrategy<String> {
    prop_oneof![
        3 => "[a-z0-9 {}\t$é日🙂]{0,12}",
        // A value that starts with a field name and a brace needs a block.
        2 => (select(FIELD_NAMES.to_vec()), " {0,2}", "[a-z }]{0,4}")
            .prop_map(|(name, lead, tail)| format!("{lead}{name} {{{tail}")),
        // A brace, or a space before one, is text: tx does not count braces.
        1 => select(vec!["}", " }", "x }", "last { } }", "{", "{ }"]).prop_map(String::from),
        // A value that ends with a space or a tab needs a block.
        2 => ("[a-z]{1,6}", "[ \t]{1,3}").prop_map(|(word, tail)| format!("{word}{tail}")),
        // A leading space is part of the value.
        2 => (" {1,4}", "[a-z]{1,6}").prop_map(|(lead, word)| format!("{lead}{word}")),
    ]
    .boxed()
}

// The locators `where`, `from`, `until` and `find` reject an empty text.
fn text() -> impl Strategy<Value = String> {
    raw_text().prop_map(|text| {
        if text.is_empty() {
            "_".to_string()
        } else {
            text
        }
    })
}

// A path has no quote and no white space at an end, and a `@` would read as a version.
fn files(most: usize) -> impl Strategy<Value = Vec<FileRef>> {
    // A map keeps the paths distinct: the parser rejects a path named twice.
    // A version is a whole number above 0, and every verb but `create` may name one.
    let path = "[a-z0-9_./é-]{1,6}( [a-z0-9_./é-]{1,4})?";
    prop::collection::btree_map(path, prop::option::of(1u64..), 1..=most).prop_map(|paths| {
        let mut files = Vec::new();
        for (path, version) in paths {
            files.push(FileRef { path, version });
        }
        files
    })
}

fn block_kind() -> impl Strategy<Value = BlockKind> {
    select(vec![
        BlockKind::Indent,
        BlockKind::Brace,
        BlockKind::Bracket,
        BlockKind::Paren,
        BlockKind::Para,
    ])
}

fn target() -> BoxedStrategy<Target> {
    prop_oneof![
        // A span is two whole numbers above 0, the lower one first. `first`
        // and `last` may be empty: that stands for a line with no text.
        (1usize..2000, 0usize..50, raw_text(), raw_text()).prop_map(
            |(start, extra, first, last)| Target::Lines {
                start,
                end: start + extra,
                first: Some(first),
                last: Some(last),
            }
        ),
        text().prop_map(|where_text| Target::Line { where_text }),
        (block_kind(), text()).prop_map(|(kind, where_text)| Target::Block { kind, where_text }),
        (text(), text()).prop_map(|(from, until)| Target::Region { from, until }),
    ]
    .boxed()
}

fn place() -> BoxedStrategy<Place> {
    prop_oneof![
        Just(Place::BeforeFirstLine),
        Just(Place::AfterLastLine),
        target().prop_map(Place::Before),
        target().prop_map(Place::After),
        // A place of one line may leave out `first` and `last`.
        (1usize..2000, any::<bool>()).prop_map(|(line, before)| {
            let target = Target::Lines {
                start: line,
                end: line,
                first: None,
                last: None,
            };
            if before {
                Place::Before(target)
            } else {
                Place::After(target)
            }
        }),
    ]
    .boxed()
}

fn scope() -> impl Strategy<Value = Scope> {
    prop_oneof![
        Just(Scope::AllLines),
        Just(Scope::MatchingLine),
        target().prop_map(Scope::Target),
        // A span of one line may leave out `first` and `last`.
        (1usize..2000).prop_map(|line| Scope::Target(Target::Lines {
            start: line,
            end: line,
            first: None,
            last: None,
        })),
    ]
}

// A `with` block holds at least one line: `with { }` is one empty line.
fn with_lines() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(raw_text(), 1..4)
}

// A create of one empty line is an error: tx does not create an empty file.
fn create_lines() -> impl Strategy<Value = Vec<String>> {
    with_lines().prop_map(|lines| {
        if lines == [""] {
            vec!["_".to_string()]
        } else {
            lines
        }
    })
}

fn verb() -> BoxedStrategy<Verb> {
    prop_oneof![
        (files(3), target(), with_lines()).prop_map(|(files, target, with)| Verb::Replace {
            files,
            target,
            with
        }),
        (files(3), target()).prop_map(|(files, target)| Verb::Delete { files, target }),
        (files(3), place(), with_lines()).prop_map(|(files, place, with)| Verb::Insert {
            files,
            place,
            with,
            as_written: false,
        }),
        // A move takes one source path and one destination path.
        (files(1), target(), files(1), place()).prop_map(
            |(files, target, mut to_files, to_place)| Verb::Move {
                files,
                target,
                to_file: to_files.remove(0),
                to_place,
            }
        ),
        // The `with` of a sub is one line, and `expect` is a whole number above 0.
        (files(3), scope(), text(), raw_text(), 1usize..).prop_map(
            |(files, scope, find, with, expect)| Verb::Sub {
                files,
                scope,
                find,
                with,
                expect,
            }
        ),
        // A create takes one path, and the path has no version.
        (files(1), create_lines()).prop_map(|(mut files, with)| {
            files[0].version = None;
            Verb::Create { files, with }
        }),
    ]
    .boxed()
}

// `Statement::line` is the line of the opening `VERB {`: each statement
// before it takes its printed lines and one empty line.
fn program() -> impl Strategy<Value = Program> {
    prop::collection::vec(verb(), 1..4).prop_map(|verbs| {
        let mut statements = Vec::new();
        let mut line = 1;
        for verb in verbs {
            let statement = Statement { line, verb };
            let alone = Program {
                statements: vec![statement],
            };
            line += alone.to_string().matches('\n').count() + 1;
            statements.extend(alone.statements);
        }
        Program { statements }
    })
}

#[derive(Debug, Clone)]
enum Mutation {
    DropLine(Index),
    DuplicateLine(Index),
    Reindent {
        line: Index,
        add: bool,
    },
    InsertChar {
        line: Index,
        column: Index,
        ch: char,
    },
}

fn mutation() -> impl Strategy<Value = Mutation> {
    prop_oneof![
        any::<Index>().prop_map(Mutation::DropLine),
        any::<Index>().prop_map(Mutation::DuplicateLine),
        (any::<Index>(), any::<bool>()).prop_map(|(line, add)| Mutation::Reindent { line, add }),
        (
            any::<Index>(),
            any::<Index>(),
            select(vec!['{', '}', ' ', '\t', 'x'])
        )
            .prop_map(|(line, column, ch)| Mutation::InsertChar { line, column, ch }),
    ]
}

fn mutate(text: &str, mutations: &[Mutation]) -> String {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    for mutation in mutations {
        match mutation {
            Mutation::DropLine(line) => {
                // Keep one line, so that every other mutation has a line to pick.
                if lines.len() > 1 {
                    lines.remove(line.index(lines.len()));
                }
            }
            Mutation::DuplicateLine(line) => {
                let at = line.index(lines.len());
                let copy = lines[at].clone();
                lines.insert(at, copy);
            }
            Mutation::Reindent { line, add } => {
                let at = line.index(lines.len());
                let target = &mut lines[at];
                if *add {
                    target.insert(0, ' ');
                } else if target.starts_with(' ') {
                    target.remove(0);
                }
            }
            Mutation::InsertChar { line, column, ch } => {
                let at = line.index(lines.len());
                let target = &mut lines[at];
                let mut offsets: Vec<usize> = target.char_indices().map(|(at, _)| at).collect();
                offsets.push(target.len());
                target.insert(offsets[column.index(offsets.len())], *ch);
            }
        }
    }
    lines.join("\n")
}

/// A canonical print with up to two small text mutations.
fn mutated_program() -> impl Strategy<Value = String> {
    (program(), prop::collection::vec(mutation(), 0..=2))
        .prop_map(|(program, mutations)| mutate(&program.to_string(), &mutations))
}

/// Arbitrary text, a soup of grammar words, and near-valid programs, one of
/// them behind a byte order mark.
fn source_text() -> impl Strategy<Value = String> {
    prop_oneof![
        2 => "[\\PC\n]{0,80}",
        2 => "(replace|file|with|line|where|[ {}\n]){0,30}",
        4 => mutated_program(),
        1 => mutated_program().prop_map(|text| format!("{BYTE_ORDER_MARK}{text}")),
    ]
}

fn verbs(program: &Program) -> Vec<&Verb> {
    let mut verbs = Vec::new();
    for statement in &program.statements {
        verbs.push(&statement.verb);
    }
    verbs
}

#[test]
fn short_space_line_in_block_reads_as_empty() {
    let source = [
        "insert {",
        "  file { a }",
        "  place { before first line }",
        "  with {",
        "     ",
        " ",
        "  }",
        "}",
        "",
    ]
    .join("\n");
    let canonical = source.replace("\n \n", "\n\n");
    let program = parse(&source).unwrap();
    assert_eq!(program.to_string(), canonical);
}

#[test]
fn one_line_with_block_prints_inline() {
    let source = "create {\n  file { a }\n  with {\n    x\n  }\n}\n";
    let program = parse(source).unwrap();
    assert_eq!(
        program.to_string(),
        "create {\n  file { a }\n  with { x }\n}\n"
    );
}

proptest! {
    #[test]
    fn tree_round_trip(program in program()) {
        let text = program.to_string();
        prop_assert_eq!(parse(&text), Ok(program));
    }

    /// Not a byte round trip: ADR-0011 allows a one-line with block and blank block lines.
    #[test]
    fn canonical_fixed_point(source in source_text()) {
        let Ok(first) = parse(&source) else {
            return Ok(());
        };
        let printed = first.to_string();
        let Ok(second) = parse(&printed) else {
            return Err(TestCaseError::fail("the canonical print does not parse"));
        };
        prop_assert_eq!(second.to_string(), printed);
        prop_assert_eq!(verbs(&second), verbs(&first));
        prop_assert_eq!(parse(&second.to_string()), Ok(second));
    }

    #[test]
    fn never_panics(source in source_text()) {
        if let Err(failure) = parse(&source) {
            prop_assert!(!failure.to_string().is_empty());
            prop_assert!(!render_rejection(&failure.errors).is_empty());
        }
    }

    #[test]
    fn rejection_shape(source in source_text()) {
        let Err(failure) = parse(&source) else {
            return Ok(());
        };
        prop_assert!(!failure.errors.is_empty());
        // `Diagnostic::line` is 1-based. A final line end opens no line, and
        // the error for an empty program names line 1.
        let body = source.strip_prefix(BYTE_ORDER_MARK).unwrap_or(&source);
        let mut line_count = body.split('\n').count();
        if body.ends_with('\n') {
            line_count -= 1;
        }
        let mut previous = 0;
        for error in &failure.errors {
            prop_assert!(error.line >= previous, "line {} follows line {previous}", error.line);
            prop_assert!(
                (1..=line_count.max(1)).contains(&error.line),
                "line {} is outside the {line_count} lines", error.line
            );
            previous = error.line;
        }
    }
}

#[test]
fn generator_health() {
    let strategy = mutated_program();
    let mut runner = TestRunner::deterministic();
    let total: u32 = 1000;
    let mut parsed: u32 = 0;
    for _ in 0..total {
        let text = strategy.new_tree(&mut runner).unwrap().current();
        if parse(&text).is_ok() {
            parsed += 1;
        }
    }
    let share = f64::from(parsed) / f64::from(total);
    eprintln!("generator_health: {parsed} of {total} mutated programs parse ({share:.3})");
    assert!(
        (0.05..=0.95).contains(&share),
        "parse share {share} is out of range"
    );
}
