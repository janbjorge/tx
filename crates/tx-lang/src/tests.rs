//! The reader and the printer, with programs that pass and programs that
//! each rule refuses.

use super::parse::parse;
use super::{Arg, Call, Program, Target, Verb, block_lines, line_argument, reference};
use crate::diagnostic::Diagnostic;

const TRIPLE: &str = "\"\"\"";
const SINGLE: &str = "'''";
/// Each call form. `pattern` is the form of `replace` with `files`.
const VERBS: [&str; 8] = [
    "replace",
    "delete",
    "insert",
    "move",
    "pattern",
    "create",
    "delete_file",
    "rename_file",
];
const FORMS: &str =
    "write replace(file, old, new) for whole lines, or replace(file, find, new) for a pattern";

fn block(name: &str, lines: &[&str]) -> String {
    format!("    {name}=r{TRIPLE}\n{}\n{TRIPLE},\n", lines.join("\n"))
}

fn one(name: &str, text: &str) -> String {
    format!("    {name}=r{TRIPLE}{text}{TRIPLE},\n")
}

fn call(verb: &str, arguments: &[String]) -> String {
    let verb = if verb == "pattern" { "replace" } else { verb };
    format!("{verb}(\n{})\n", arguments.concat())
}

/// Each argument of each verb, in its one order.
fn arguments(verb: &str) -> Vec<(&'static str, String)> {
    let file = ("file", "    file=\"a.py\",\n".to_string());
    let old = ("old", block("old", &["x = 1"]));
    let new = ("new", block("new", &["x = 2"]));
    let to = ("to", "    to=\"b.py\",\n".to_string());
    let after = ("after", block("after", &["import os"]));
    match verb {
        "replace" => vec![file, old, new],
        "delete" => vec![file, old],
        "delete_file" => vec![file],
        "insert" => vec![file, after, new],
        "move" => vec![file, old, to, after],
        "rename_file" => vec![file, to],
        "pattern" => vec![
            ("files", "    files=[\"a.py\"],\n".to_string()),
            ("find", one("find", "x")),
            ("new", one("new", "y")),
        ],
        _ => vec![file, new],
    }
}

fn valid(verb: &str) -> String {
    let parts: Vec<String> = arguments(verb).into_iter().map(|(_, text)| text).collect();
    call(verb, &parts)
}

fn verbs(source: &str) -> Vec<Verb> {
    let program = parse(source).unwrap_or_else(|error| panic!("{error}\n{source}"));
    program.calls.into_iter().map(|call| call.verb).collect()
}

#[track_caller]
fn refused(source: &str, want: &str) -> Diagnostic {
    let Err(error) = parse(source) else {
        panic!("parsed:\n{source}");
    };
    let text = error.to_string();
    assert!(text.contains(want), "no `{want}` in:\n{text}\n{source}");
    error
}

fn arg<T>(line: usize, value: T) -> Arg<T> {
    Arg { line, value }
}

fn lines(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

/// The lines of `new` of a `create` with this block body.
fn created(body: &str) -> Vec<String> {
    let source = format!("create(file=\"a\", new=r{TRIPLE}\n{body}\n{TRIPLE},)\n");
    let Verb::Create { new, .. } = verbs(&source).remove(0) else {
        panic!("not a create");
    };
    new.value
}

#[test]
fn each_call_form_parses() {
    for verb in VERBS {
        assert_eq!(verbs(&valid(verb)).len(), 1, "{verb}");
    }
    let file = "    file=\"a.py\",\n".to_string();
    let span = [block("start", &["a"]), block("end", &["b"])].concat();
    for place in [
        block("before", &["c"]),
        "    at=\"top\",\n".into(),
        "    at=\"bottom\",\n".into(),
    ] {
        let parts = [file.clone(), span.clone(), place.clone()];
        verbs(&call("move", &parts));
        verbs(&call(
            "insert",
            &[file.clone(), place, block("new", &["n"])],
        ));
    }
    verbs(&call("delete", &[file.clone(), span.clone()]));
    verbs(&call("replace", &[file, span, block("new", &["n"])]));
}

#[test]
fn a_program_has_lines_for_each_call_and_argument() {
    let source = [valid("delete"), valid("pattern")].concat().clone();
    let program = parse(&source).unwrap();
    let delete = Call {
        line: 1,
        verb: Verb::Delete {
            file: arg(2, "a.py".to_string()),
            target: Target::Old(arg(3, lines(&["x = 1"]))),
        },
    };
    let pattern = Call {
        line: 7,
        verb: Verb::ReplaceMatches {
            files: vec![arg(8, "a.py".to_string())],
            find: arg(9, "x".to_string()),
            new: arg(10, "y".to_string()),
        },
    };
    assert_eq!(
        program,
        Program {
            calls: vec![delete, pattern]
        }
    );
    let listed = "replace(files=[\n\"a\",\n\"b\"], find=r\"\"\"x\"\"\", new=r\"\"\"\"\"\")";
    let Verb::ReplaceMatches { files, new, .. } = verbs(listed).remove(0) else {
        panic!("not a pattern replace");
    };
    assert_eq!(
        files,
        vec![arg(2, "a".to_string()), arg(3, "b".to_string())]
    );
    assert_eq!(new.value, "");
}

#[test]
fn a_pattern_replace_names_one_file_as_file_or_in_a_list() {
    let tail = "find=r\"\"\"x\"\"\", new=r\"\"\"y\"\"\")";
    let one = verbs(&format!("replace(file=\"a\", {tail}"));
    assert_eq!(one, verbs(&format!("replace(files=[\"a\"], {tail}")));
    let printed = parse(&format!("replace(files=[\"a\"], {tail}"))
        .unwrap()
        .to_string();
    assert!(printed.contains("    file=\"a\",\n    find="), "{printed}");
}

#[test]
fn layout_between_tokens_does_not_count() {
    let tight = format!("\u{feff}delete(file=\"a\",old=r{TRIPLE}\nx\n{TRIPLE},)");
    let loose =
        format!("\n delete (\n\tfile = \"a\" ,\n old =\n r{TRIPLE} \t\nx\n{TRIPLE},\n )\n\n");
    let strip = |source: &str| match verbs(source).remove(0) {
        Verb::Delete {
            file,
            target: Target::Old(old),
        } => (file.value, old.value),
        other => panic!("{other:?}"),
    };
    assert_eq!(strip(&tight), strip(&loose));
}

#[test]
fn a_missing_argument_is_refused() {
    for verb in VERBS {
        let all = arguments(verb);
        for skip in 0..all.len() {
            let (name, _) = all[skip];
            if name == "to" {
                continue;
            }
            let mut parts: Vec<String> = all.iter().map(|(_, text)| text.clone()).collect();
            parts.remove(skip);
            let error = refused(&call(verb, &parts), "argument");
            assert!(error.help.is_some(), "{verb} without {name}");
        }
        refused(&call(verb, &[]), "has no argument");
    }
    let start = [arguments("delete")[0].1.clone(), block("start", &["a"])];
    refused(&call("delete", &start), "delete has no argument end");
    // A forgotten old must not delete the file.
    let bare = refused(&call("delete", &start[..1]), "delete has no argument old");
    let text = bare.to_string();
    assert!(text.contains("write delete_file(file)"), "{text}");
}

#[test]
fn an_unknown_or_doubled_argument_is_refused() {
    for verb in VERBS {
        let all = arguments(verb);
        let parts: Vec<String> = all.iter().map(|(_, text)| text.clone()).collect();
        let mut unknown = parts.clone();
        unknown.push("    expect=1,\n".to_string());
        refused(&call(verb, &unknown), "has no argument expect here");
        for (at, (name, text)) in all.iter().enumerate() {
            let mut doubled = parts.clone();
            doubled.insert(at, text.clone());
            refused(
                &call(verb, &doubled),
                &format!("has no argument {name} here"),
            );
        }
    }
}

#[test]
fn an_argument_out_of_order_is_refused() {
    for verb in VERBS {
        let parts: Vec<String> = arguments(verb).into_iter().map(|(_, text)| text).collect();
        for at in 1..parts.len() {
            let mut swapped = parts.clone();
            swapped.swap(at - 1, at);
            refused(&call(verb, &swapped), "argument");
        }
    }
}

#[test]
fn syntax_refusals() {
    let replace = valid("replace");
    let file = "file=\"a\"";
    let cases = [
        (String::new(), "the program has no edit"),
        (" \n\n".to_string(), "the program has no edit"),
        (replace.clone() + "stage()\n", "`stage` is not a call of tx"),
        (format!("# hi\n{}", replace.clone()), "no comments"),
        (format!("delete({file}, # x\n)"), "no comments"),
        ("x = 1\n".to_string(), "`x` is not a call of tx"),
        ("= 1\n".to_string(), "expected a call, found `= 1`"),
        (
            "delete(\"a.py\")\n".to_string(),
            "every argument of delete has a name",
        ),
        (
            "delete(file)\n".to_string(),
            "every argument of delete has a name",
        ),
        ("delete".to_string(), "expected `(`"),
        (format!("delete({file} old=1)"), "expected `,` or `)`"),
        (
            format!("delete({file}, old=\"x\")"),
            "old takes a raw block",
        ),
        (
            format!("delete({file}, old={TRIPLE}\nx\n{TRIPLE},)"),
            "old takes a raw block",
        ),
        (
            format!("delete({file}, old=r{TRIPLE}x{TRIPLE},)"),
            "stand on their own lines",
        ),
        (
            format!("delete({file}, old=r{TRIPLE}\n{TRIPLE},)"),
            "old is empty",
        ),
    ];
    for (source, want) in cases {
        refused(&source, want);
    }
    refused(&replace.replace('\n', "\r\n"), "carriage return");
    refused(&replace.replace("a.py", "b.py@v12"), "write \"b.py\"");
    let same = [
        arguments("move")[0].1.clone(),
        block("old", &["x"]),
        "to=\"a.py\",".into(),
    ];
    let same = [same.concat(), block("before", &["y"])];
    refused(&call("move", &same), "to is the same path as file");
}

#[test]
fn argument_value_refusals() {
    let file = "file=\"a\"";
    let cases = [
        ("delete(file=a)".to_string(), "file takes a plain string"),
        ("delete(file='a')".to_string(), "file takes a plain string"),
        (
            "delete(file=\"a\\b\")".to_string(),
            "file takes a plain string",
        ),
        (
            "delete(file=\"a\n\")".to_string(),
            "file takes a plain string",
        ),
        (
            format!("delete(file={TRIPLE}a{TRIPLE})"),
            "file takes a plain string",
        ),
        ("delete(file=\"\")".to_string(), "file is empty"),
        (
            "delete(file=\"a.py@v1\")".to_string(),
            "file is a plain path, with no version",
        ),
        ("replace(files=\"a\")".to_string(), "files takes a list"),
        ("replace(files=[])".to_string(), "files has no path"),
        ("replace(files=[\"a\" \"b\"])".to_string(), "expected `]`"),
        (
            "replace(files=[\"a\", \"a\"])".to_string(),
            "files names a twice",
        ),
        ("replace(files=[\"a@v2\"])".to_string(), "with no version"),
        (
            format!("insert({file}, at=\"end\")"),
            "at is \"top\" or \"bottom\"",
        ),
        (
            "replace(files=[\"a\"], find=\"x\")".to_string(),
            "find takes a raw block",
        ),
        (
            format!("replace(files=[\"a\"], find=r{TRIPLE}{TRIPLE},)"),
            "find is one line",
        ),
        (
            format!("replace(files=[\"a\"], find=r{TRIPLE}\nx\n{TRIPLE},)"),
            "find is one line",
        ),
        (
            format!("replace(files=[\"a\"], find=r{TRIPLE}x{TRIPLE}, new=r{TRIPLE}\\1z{TRIPLE})"),
            "write $1 in",
        ),
        (
            format!(
                "replace(files=[\"a\"], find=r{TRIPLE}x{TRIPLE}, new=r{TRIPLE}\\g<n>z{TRIPLE})"
            ),
            "write ${n} in",
        ),
    ];
    for (source, want) in cases {
        refused(&source, want);
    }
}

#[test]
fn a_body_that_is_refused() {
    let file = "    file=\"a\",\n".to_string();
    let create = |body: &[&str]| call("create", &[file.clone(), block("new", body)]).clone();
    refused(&create(&["\\\"\\\"\\\"doc"]), "holds an escaped");
    refused(&create(&["x = \\\"\"\""]), "holds an escaped");
    refused(
        &create(&["x = 1", "    old=r\"\"\""]),
        "line 5 opens the next block",
    );
    let empty = format!("create(file=\"a\", new=r{TRIPLE}\n{TRIPLE},)\n");
    let error = refused(&empty, "new is empty").to_string();
    assert!(error.contains("use delete(file, old)"), "{error}");
    let span = [
        file.clone(),
        block("start", &["a"]),
        block("end", &["", "  "]),
    ];
    refused(&call("delete", &span), "only blank lines");
    // An escape in other quotes is code.
    let other = format!("create(file=\"a\", new=r{SINGLE}\n\\\"\"\"\n{SINGLE},)");
    verbs(&other);
}

#[test]
fn a_stage_line_is_refused_with_its_line() {
    let source = valid("delete") + "stage()\n";
    let error = refused(&source, "`stage` is not a call of tx");
    assert_eq!(error.line, 7);
    assert_eq!(
        error.help.unwrap().text,
        "remove the line; tx exec stages the program"
    );
}

#[test]
fn closing_line_refusals() {
    let delete = |tail: &str| format!("delete(file=\"a\", old=r{TRIPLE}\nx\n{tail}\n)\n");
    refused(&delete(&format!("    {TRIPLE},")), "start at column 1");
    refused(&delete(TRIPLE), "write a comma after the closing quotes");
    refused(
        &delete(&format!("{TRIPLE})")),
        "write a comma after the closing quotes",
    );
    refused(&delete("y"), "the block of old has no closing line");
    refused(&delete(&format!("{SINGLE},")), "has no closing line");
}

#[test]
fn the_help_for_files_is_accepted() {
    for value in [
        "['a.txt']",
        "'a.txt'",
        "\"a\"",
        "[]",
        "[a]",
        "[\"\"]",
        "[\"a\" \"b\"]",
    ] {
        let rest = [one("find", "x"), one("new", "y")].concat();
        let source = format!("replace(files={value},\n{rest})\n").clone();
        let help = refused(&source, "files").help.unwrap().text;
        assert_eq!(help, "write files=[\"PATH\"]", "{value}");
        let fixed = help.strip_prefix("write ").unwrap();
        verbs(&format!("replace({fixed},\n{rest})\n"));
    }
    let help_of = |value: &str| {
        let rest = [one("find", "x"), one("new", "y")].concat();
        let source = format!("replace(files={value},\n{rest})\n").clone();
        refused(&source, "files").help.unwrap().text
    };
    assert_eq!(help_of("[\"a@v1\"]"), "write \"a\"");
    assert_eq!(help_of("[\"a\", \"a\"]"), "write each path once");
}

#[test]
fn the_help_for_a_missing_end_is_accepted() {
    let file = "    file=\"a.py\",\n".to_string();
    let after = block("after", &["y"]);
    let new = block("new", &["n"]);
    for (verb, tail) in [
        ("replace", &new),
        ("delete", &String::new()),
        ("move", &after),
    ] {
        let start = [file.clone(), block("start", &["a"])].concat();
        for rest in [tail.clone(), String::new()] {
            let source = call(verb, &[start.clone(), rest]).clone();
            let error = refused(&source, &format!("{verb} has no argument end"));
            let text = error.to_string();
            assert!(text.contains("old, or start and end"), "{text}");
            let end = error.help.unwrap().lines.join("\n") + "\n";
            verbs(&call(verb, &[start.clone(), end, tail.clone()]));
        }
    }
}

#[test]
fn the_help_for_an_open_block_is_accepted() {
    let bodies: [&[&str]; 4] = [
        &["def f():", "    \"\"\"Doc.", "    \"\"\""],
        &["x = \"\"\"", "text", "\"\"\""],
        &["x = 1"],
        &["    \"\"\","],
    ];
    for body in bodies {
        let head = format!("create(file=\"a\", new=r{TRIPLE}\n{}\n", body.join("\n"));
        let tail = ")\n";
        let error = refused(&format!("{head}{tail}"), "has no closing line");
        let closing = error.help.unwrap().lines.remove(0);
        assert_eq!(closing, format!("{TRIPLE},"));
        let Verb::Create { new, .. } = verbs(&format!("{head}{closing}\n{tail}")).remove(0) else {
            panic!("not a create");
        };
        assert_eq!(new.value, body);
    }
}

#[test]
fn a_long_program_reads_in_linear_time() {
    let big = "x = 1\n".repeat(400_000);
    let create = format!("create(file=\"big\", new=r{TRIPLE}\n{big}{TRIPLE},)\n");
    let calls = valid("delete").repeat(5_000);
    let paths: Vec<String> = (0..20_000).map(|path| format!("\"{path}\"")).collect();
    let pattern = format!(
        "replace(files=[{}], find=r{TRIPLE}x{TRIPLE}, new=r{TRIPLE}y{TRIPLE})\n",
        paths.join(",")
    );
    let program = parse(&[create, calls, pattern].concat()).unwrap();
    assert_eq!(program.calls.len(), 5_002);
    // Below the 400,002 lines of `create`, each `delete` takes 6 lines.
    assert_eq!(program.calls[5_001].line, 400_003 + 5_000 * 6);
}

#[test]
fn a_lost_closing_line_never_takes_in_the_next_call() {
    let closing = format!("{TRIPLE},\n)");
    let mut checked = 0;
    for first in VERBS.into_iter().filter(|verb| *verb != "pattern") {
        let whole = valid(first);
        let Some(head) = whole.strip_suffix(&format!("{closing}\n")) else {
            continue;
        };
        for second in VERBS {
            let next = valid(second);
            // The closing quotes forgotten, or written with no comma.
            for lost in [format!("{head})\n"), format!("{head}{TRIPLE}\n)\n")] {
                refused(&[lost.as_str(), &next].concat(), "");
                // The next call with its code on the line of the quotes.
                let inline = next.replace(&format!("r{TRIPLE}\n"), &format!("r{TRIPLE}"));
                refused(&[lost.as_str(), &inline].concat(), "");
                let spaced = next.replace("=r", " = r");
                refused(&[lost.as_str(), &spaced].concat(), "");
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 5 * 8 * 2);
}

#[test]
fn arguments_of_the_two_replace_forms_do_not_mix() {
    let file = arguments("replace")[0].1.clone();
    let old = block("old", &["x"]);
    let new = block("new", &["y"]);
    let files = arguments("pattern")[0].1.clone();
    let find = one("find", "x");
    let with = one("new", "y");
    for parts in [
        vec![&file, &find],
        vec![&files, &old, &new],
        vec![&files, &find, &with, &old],
        vec![&file, &files, &find, &with],
        vec![&file, &old, &find, &new],
        vec![&find, &with],
        vec![&files, &with],
    ] {
        let parts: Vec<String> = parts.into_iter().cloned().collect();
        let source = call("replace", &parts).clone();
        let help = refused(&source, "replace has no argument").help.unwrap();
        assert_eq!(help.text, FORMS, "{source}");
    }
    // A call that names no pattern also hears of `start` and `end`.
    let help = refused(&call("replace", &[file]), "argument old")
        .help
        .unwrap();
    assert_eq!(help.text, format!("{FORMS}; write old, or start and end"));
}

#[test]
fn sub_is_not_a_call() {
    let source = valid("pattern").replacen("replace(", "sub(", 1).clone();
    let error = refused(&source, "`sub` is not a call of tx");
    let help = error.help.unwrap().text;
    assert_eq!(
        help,
        "the calls are replace, delete, insert, move, create, delete_file and rename_file"
    );
}

#[test]
fn code_in_a_block_does_not_change_the_form() {
    let code = ["files=[\"a\"]", "find=1", "    find = x"];
    let parts = [
        arguments("replace")[0].1.clone(),
        block("old", &code),
        block("new", &code),
    ];
    let Verb::Replace { new, .. } = verbs(&call("replace", &parts)).remove(0) else {
        panic!("not a line replace");
    };
    assert_eq!(new.value, code);
}

#[test]
fn both_replace_forms_print_and_parse_back() {
    let source = [valid("replace"), valid("pattern")].concat().clone();
    let program = parse(&source).unwrap();
    let printed = program.to_string();
    let again = parse(&printed).unwrap();
    assert_eq!(again.to_string(), printed);
    assert!(
        matches!(again.calls[0].verb, Verb::Replace { .. }),
        "{printed}"
    );
    assert!(
        matches!(again.calls[1].verb, Verb::ReplaceMatches { .. }),
        "{printed}"
    );
}

#[test]
fn a_block_holds_other_quotes_as_code() {
    let body = format!(
        "{TRIPLE}doc\n{TRIPLE}\nx = {TRIPLE}a{TRIPLE}, {SINGLE}b{SINGLE}\n    {TRIPLE},\nf(a\n{TRIPLE})"
    );
    assert_eq!(created(&body), body.split('\n').collect::<Vec<_>>());
    // Source code with such a line is not a lost closing line.
    assert_eq!(created("new = r\"\"\"x"), ["new = r\"\"\"x"]);
}

#[test]
fn text_is_exact() {
    for body in [
        "\tx\t",
        "x   ",
        "x \\",
        "é 日 🙂",
        "{ } } $1 ${a} \\1",
        "\nx\n",
        "",
        "  ",
        "stage()",
        ")\nstage()",
    ] {
        assert_eq!(
            created(body),
            body.split('\n').collect::<Vec<_>>(),
            "{body:?}"
        );
    }
}

#[test]
fn a_path_holds_at_signs_and_spaces() {
    for path in [
        "packages/@scope/lib/index.ts",
        "a@v",
        "a@1",
        "my dir/a b.py",
    ] {
        let source = format!("create(file=\"{path}\", new=r{TRIPLE}\nx\n{TRIPLE},)");
        let Verb::Create { file, .. } = verbs(&source).remove(0) else {
            panic!("not a create");
        };
        assert_eq!(file.value, path);
    }
}

#[test]
fn the_reference_has_a_plain_layout() {
    let text = reference();
    assert!(text.ends_with("5 I/O failure.\n"));
    assert!(!text.ends_with("\n\n"));
    assert!(!text.contains('\u{2014}'));
    for line in text.lines() {
        assert_eq!(line, line.trim_end(), "trailing space in `{line}`");
    }
}

#[test]
fn a_one_line_text_can_end_in_a_quote() {
    for text in ["\"2\"", "a\"", "\"", "\"\"\"x", "a) b,", "\\", "x\"\"\" y"] {
        let argument = line_argument("new", text);
        let source = format!("replace(files=[\"a\"], find=r{TRIPLE}x{TRIPLE},\n{argument}\n)\n");
        let Verb::ReplaceMatches { new, .. } = verbs(&source).remove(0) else {
            panic!("not a pattern replace");
        };
        assert_eq!(new.value, text, "{source}");
    }
}

#[test]
fn the_printer_takes_other_quotes_only_when_it_must() {
    assert_eq!(
        block_lines("new", &["a"]),
        [
            format!("    new=r{TRIPLE}"),
            "a".into(),
            format!("{TRIPLE},")
        ]
    );
    assert_eq!(
        line_argument("find", "a"),
        format!("    find=r{TRIPLE}a{TRIPLE},")
    );
    assert!(line_argument("find", "a\"\"\", b").starts_with("    find=r'''"));
    for body in [vec!["\"\"\", x"], vec!["old=r\"\"\""], vec!["\\\"\"\""]] {
        assert_eq!(
            block_lines("new", &body)[0],
            format!("    new=r{SINGLE}"),
            "{body:?}"
        );
    }
}

#[test]
fn a_diagnostic_names_the_line_and_the_form() {
    let source = call("delete", &["    old=1,\n".to_string()]).clone();
    let error = refused(&source, "delete has no argument old here");
    assert_eq!(error.line, 2);
    assert_eq!(error.snippet.as_deref(), Some("    old=1,"));
    assert!(error.to_string().contains("delete(file, old), named"));
    assert_eq!(parse("delete(\n").unwrap_err().line, 1);
}

#[test]
fn the_help_examples_parse() {
    let mut count = 0;
    for part in reference().split("<<'TX'\n").skip(1) {
        let (example, _) = part.split_once("\nTX\n").unwrap();
        verbs(example);
        count += 1;
    }
    assert_eq!(count, 1);
    assert!(reference().contains("\n  replace(file, find, new) "));
    for verb in VERBS {
        assert!(
            reference().contains(&format!("\n  {verb}(file")) || verb == "pattern",
            "{verb}"
        );
    }
}
