//! Property tests for the reader and the printer.

mod coverage;

use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::parse::{QUOTES, SINGLE_QUOTES, backslash_group};
use super::print::{block_fits, line_fits};
use super::{Arg, Call, Lines, Place, Program, Target, Verb, parse, print_calls};

// Pieces that are structure in a program and text in a block.
const WORDS: [&str; 14] = [
    "\"\"\"",
    "\"\"\",",
    "'''",
    "''',",
    "old=r\"\"\"",
    "new=r'''",
    "replace(",
    "stage()",
    ")",
    "\\",
    "\\\"\"\"",
    "#",
    "$1 ${a}",
    "{ }",
];

fn raw_text() -> BoxedStrategy<String> {
    prop_oneof![
        3 => "[\\PC\t]{0,12}",
        2 => "[a-z0-9 \"'\\\\(),=\té日🙂]{0,12}",
        3 => select(WORDS.to_vec()).prop_map(String::from),
        1 => (" {0,4}", select(WORDS.to_vec()), "[a-z ,)\"']{0,3}")
            .prop_map(|(lead, word, tail)| format!("{lead}{word}{tail}")),
    ]
    .boxed()
}

fn lines() -> impl Strategy<Value = Lines> {
    prop::collection::vec(raw_text(), 1..5).prop_filter("a block can write it", |lines| {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        block_fits(&lines, QUOTES) || block_fits(&lines, SINGLE_QUOTES)
    })
}

fn one_line() -> impl Strategy<Value = String> {
    raw_text().prop_filter("a one-line string can write it", |text| {
        line_fits(text, QUOTES) || line_fits(text, SINGLE_QUOTES)
    })
}

fn zero<T>(value: T) -> Arg<T> {
    Arg { line: 0, value }
}

fn path() -> impl Strategy<Value = Arg<String>> {
    "[a-z0-9_./é -]{1,8}".prop_map(zero)
}

fn block() -> impl Strategy<Value = Arg<Lines>> {
    lines().prop_map(zero)
}

fn target() -> impl Strategy<Value = Target> {
    let end = lines().prop_filter("end has code", |lines| {
        lines.iter().any(|line| !line.trim().is_empty())
    });
    prop_oneof![
        block().prop_map(Target::Old),
        (block(), end.prop_map(zero)).prop_map(|(start, end)| Target::Span { start, end }),
    ]
}

fn place() -> impl Strategy<Value = Place> {
    prop_oneof![
        block().prop_map(Place::Before),
        block().prop_map(Place::After),
        Just(Place::Top),
        Just(Place::Bottom),
    ]
}

fn replace_matches() -> impl Strategy<Value = Verb> {
    let files = prop::collection::btree_set("[a-z0-9_./é -]{1,8}", 1..4);
    let find = one_line().prop_filter("find has text", |text| !text.is_empty());
    let new = one_line().prop_filter("no backslash group", |text| backslash_group(text).is_none());
    (files, find, new).prop_map(|(files, find, new)| Verb::ReplaceMatches {
        files: files.into_iter().map(zero).collect(),
        find: zero(find),
        new: zero(new),
    })
}

fn verb() -> impl Strategy<Value = Verb> {
    prop_oneof![
        (path(), target(), block()).prop_map(|(file, target, new)| Verb::Replace {
            file,
            target,
            new
        }),
        (path(), target()).prop_map(|(file, target)| Verb::Delete { file, target }),
        (path(), place(), block()).prop_map(|(file, place, new)| Verb::Insert { file, place, new }),
        (path(), target(), prop::option::of(path()), place())
            .prop_filter("to is another path", |(file, _, to, _)| to.as_ref()
                != Some(file))
            .prop_map(|(file, target, to, place)| Verb::Move {
                file,
                target,
                to,
                place
            }),
        replace_matches(),
        (path(), block()).prop_map(|(file, new)| Verb::Create { file, new }),
        path().prop_map(|file| Verb::DeleteFile { file }),
        (path(), path()).prop_map(|(file, to)| Verb::RenameFile { file, to }),
    ]
}

fn program() -> impl Strategy<Value = Program> {
    prop::collection::vec(verb(), 1..4).prop_map(|verbs| Program {
        calls: verbs
            .into_iter()
            .map(|verb| Call { line: 0, verb })
            .collect(),
    })
}

fn clear<T>(argument: &mut Arg<T>) {
    argument.line = 0;
}

fn clear_target(target: &mut Target) {
    match target {
        Target::Old(old) => clear(old),
        Target::Span { start, end } => {
            clear(start);
            clear(end);
        }
    }
}

fn clear_place(place: &mut Place) {
    if let Place::Before(lines) | Place::After(lines) = place {
        clear(lines);
    }
}

/// The program with each line number as 0.
fn unnumbered(mut program: Program) -> Program {
    for call in &mut program.calls {
        call.line = 0;
        match &mut call.verb {
            Verb::Replace { file, target, new } => {
                clear(file);
                clear_target(target);
                clear(new);
            }
            Verb::Delete { file, target } => {
                clear(file);
                clear_target(target);
            }
            Verb::Insert { file, place, new } => {
                clear(file);
                clear_place(place);
                clear(new);
            }
            Verb::Move {
                file,
                target,
                to,
                place,
            } => {
                clear(file);
                clear_target(target);
                if let Some(to) = to {
                    clear(to);
                }
                clear_place(place);
            }
            Verb::ReplaceMatches { files, find, new } => {
                for file in files {
                    clear(file);
                }
                clear(find);
                clear(new);
            }
            Verb::Create { file, new } => {
                clear(file);
                clear(new);
            }
            Verb::DeleteFile { file } => clear(file),
            Verb::RenameFile { file, to } => {
                clear(file);
                clear(to);
            }
        }
    }
    program
}

/// A printed program with one line dropped or doubled.
fn mutated_program() -> impl Strategy<Value = String> {
    (program(), any::<Index>(), any::<bool>()).prop_map(|(program, pick, double)| {
        let text = print_calls(&program);
        let mut lines: Vec<&str> = text.split('\n').collect();
        let at = pick.index(lines.len());
        if double {
            lines.insert(at, lines[at]);
        } else {
            lines.remove(at);
        }
        lines.join("\n")
    })
}

fn source_text() -> impl Strategy<Value = String> {
    prop_oneof![
        "[\\PC\n\r\t]{0,80}",
        "(replace|delete|stage|file|files|find|old|new|at|=|\\(|\\)|\\[|\\]|,|r|\"|\"\"\"|'''|#|x|[ \n]){0,40}",
        mutated_program(),
    ]
}

proptest! {
    // The filters drop text that no block can hold. The default limit on
    // drops stops a run with a million cases.
    #![proptest_config(ProptestConfig {
        max_local_rejects: u32::MAX,
        ..ProptestConfig::default()
    })]

    #[test]
    fn round_trip(program in program()) {
        let text = print_calls(&program);
        match parse(&text) {
            Ok(again) => prop_assert_eq!(unnumbered(again), program),
            Err(error) => prop_assert!(false, "{error}\n{text}"),
        }
    }

    /// A program has no end mark: a prefix fails, or it is the first whole
    /// calls of the program and nothing else.
    #[test]
    fn prefix_fails_or_holds_whole_calls(program in program()) {
        let text = print_calls(&program);
        for (cut, _) in text.char_indices() {
            if let Ok(short) = parse(&text[..cut]) {
                let printed = print_calls(&short);
                prop_assert_eq!(printed.trim_end(), text[..cut].trim_end());
            }
        }
    }

    #[test]
    fn never_panics(source in source_text()) {
        if let Err(error) = parse(&source) {
            let count = source.split('\n').count();
            prop_assert!((1..=count).contains(&error.line), "line {} of {count}", error.line);
            prop_assert!(!error.to_string().is_empty());
        }
    }
}
