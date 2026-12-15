//! Property tests for the parser and the canonical printer.
//!
//! The generator builds trees from the grammar of `tx exec --help`. Each
//! restriction on a generated value cites the rule that forces it.

mod coverage;

use proptest::prelude::*;
use proptest::sample::{Index, select};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::{
    BlockKind, FileRef, Place, Program, Scope, Statement, Target, Verb, parse, render_rejection,
};

const BYTE_ORDER_MARK: char = '\u{feff}';

// Words that are structure on a line of their own and text after a leader.
const WORDS: [&str; 14] = [
    "replace", "delete", "insert", "move", "sub", "create", "file", "target", "where", "with",
    "to", "place", "find", "end",
];

// The lines of a printed program, as text for a nested `tx` program.
const NESTED: [&str; 9] = [
    "replace",
    "  file",
    "    | a.rs",
    "  target",
    "    | line",
    "  where",
    "    | fn x",
    "  with",
    "end",
];

// A value never holds a line end: the notation reads one value line per
// program line, and the parser rejects a carriage return.
fn raw_text() -> BoxedStrategy<String> {
    prop_oneof![
        3 => "[\\PC\t]{0,12}",
        2 => "[a-z0-9 {}|\t$é日🙂]{0,12}",
        // A verb, a field name or `end` is text after the leader.
        2 => select(WORDS.to_vec()).prop_map(String::from),
        2 => (select(WORDS.to_vec()), " {0,2}", "[a-z |{}]{0,4}")
            .prop_map(|(word, lead, tail)| format!("{lead}{word} {tail}")),
        // A bar, a brace and white space are text: the leader is only `| `.
        1 => select(vec!["}", "|", "| x", "||", " ", "  ", "\t", "{ }", "end"])
            .prop_map(String::from),
        2 => ("[a-z]{1,6}", "[ \t]{1,3}").prop_map(|(word, tail)| format!("{word}{tail}")),
        2 => (" {1,4}", "[a-z]{1,6}").prop_map(|(lead, word)| format!("{lead}{word}")),
        // A line of only spaces has one exact form.
        1 => " {1,6}",
        // A nested program is text.
        2 => select(NESTED.to_vec()).prop_map(String::from),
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

// A `with` field holds at least one line: `|` alone is one empty line.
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

// `Statement::line` is the line of the verb: each statement before it takes
// its printed lines, without the final `end`, and one empty line.
fn program() -> impl Strategy<Value = Program> {
    prop::collection::vec(verb(), 1..4).prop_map(|verbs| {
        let mut statements = Vec::new();
        let mut line = 1;
        for verb in verbs {
            let statement = Statement { line, verb };
            let alone = Program {
                statements: vec![statement],
            };
            line += alone.to_string().matches('\n').count();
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
            select(vec!['|', '}', ' ', '\t', 'x', '\n'])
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
        2 => "(replace|file|with|line|where|end|\\||[ \n]){0,30}",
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

/// The lines of a printed program, without the final line end.
fn printed_lines(text: &str) -> Vec<&str> {
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect()
}

/// Spaces and tabs for one line of a layout: indent, trailing white space of a
/// structure line, and the blank lines before it.
type Gap = (String, String, Vec<String>);

fn gaps() -> impl Strategy<Value = Vec<Gap>> {
    prop::collection::vec(
        (
            "[ \t]{0,4}",
            "[ \t]{0,2}",
            prop::collection::vec("[ \t]{0,3}", 0..3),
        ),
        1..8,
    )
}

// Leading white space never counts. A structure line (not a text line) may
// have trailing white space and blank lines before it; a text line may not,
// because its text is exact and a blank line inside a field is an error.
fn relayout(text: &str, gaps: &[Gap]) -> String {
    let mut out = String::new();
    for (at, line) in printed_lines(text).into_iter().enumerate() {
        let (indent, trail, blanks) = &gaps[at % gaps.len()];
        let line = line.trim_start();
        if line.starts_with('|') {
            out.push_str(indent);
            out.push_str(line);
            out.push('\n');
        } else {
            for blank in blanks {
                out.push_str(blank);
                out.push('\n');
            }
            out.push_str(indent);
            out.push_str(line);
            out.push_str(trail);
            out.push('\n');
        }
    }
    out
}

proptest! {
    #[test]
    fn tree_round_trip(program in program()) {
        let text = program.to_string();
        prop_assert_eq!(parse(&text), Ok(program));
    }

    /// A program ends with `end`: a program cut off at a line end fails.
    #[test]
    fn proper_prefix_fails(program in program()) {
        let text = program.to_string();
        let lines = printed_lines(&text);
        for cut in 0..lines.len() {
            let prefix: String = lines[..cut].iter().map(|line| [*line, "\n"].concat()).collect();
            prop_assert!(parse(&prefix).is_err(), "parsed the prefix of {cut} lines:\n{prefix}");
        }
    }

    /// Indent and blank lines between fields and statements are layout.
    #[test]
    fn layout_is_not_meaning(program in program(), gaps in gaps()) {
        let text = relayout(&program.to_string(), &gaps);
        match parse(&text) {
            Ok(again) => prop_assert_eq!(verbs(&again), verbs(&program)),
            Err(failure) => prop_assert!(false, "{failure}\n{text}"),
        }
    }

    /// The leader is a bar and a space: `|x` is an error.
    #[test]
    fn leader_without_space_fails(program in program(), pick in any::<Index>()) {
        let text = program.to_string();
        let lines = printed_lines(&text);
        // A text that starts with a space would read as another text.
        let leaders: Vec<usize> = (0..lines.len())
            .filter(|&at| {
                lines[at]
                    .trim_start()
                    .strip_prefix("| ")
                    .is_some_and(|rest| !rest.is_empty() && !rest.starts_with(' '))
            })
            .collect();
        let at = leaders[pick.index(leaders.len())];
        let broken: String = lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if index == at {
                    format!("{}\n", line.replacen("| ", "|", 1))
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        prop_assert!(parse(&broken).is_err(), "parsed:\n{broken}");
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
