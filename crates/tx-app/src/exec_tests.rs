use super::*;
use crate::store::FileStore;
use crate::test_support::{MemStore, assert_nothing_staged, run, setup, text};
use crate::workspace::TxStatus;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

const WORDS: &str = "alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n";
const FOUR: &str = "alpha\nbravo\ncharlie\ndelta\n";
const SUMMARY_ONE: &str = "error: program rejected with 1 error; nothing staged";

#[track_caller]
fn run_ok(workspace: &mut Workspace<MemStore>, program: &str) -> Response {
    let response = run(workspace, program);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    response
}

#[track_caller]
fn assert_rejected(workspace: &mut Workspace<MemStore>, program: &str, code: i32) -> String {
    let response = run(workspace, program);
    assert_eq!(response.exit_code, code, "{}", response.output);
    assert_nothing_staged(workspace);
    response.output
}

/// The reply that refuses `source` on a fresh workspace of one file.
#[track_caller]
fn refusal(content: &str, source: &str) -> String {
    let (mut workspace, _) = setup(&[("f.txt", content)]);
    assert_rejected(&mut workspace, source, 3)
}

#[track_caller]
fn assert_has(output: &str, fragments: &[&str]) {
    for fragment in fragments {
        assert!(output.contains(fragment), "want {fragment:?} in:\n{output}");
    }
}

/// A reply: the rows, each with a line end.
fn reply(rows: &[&str]) -> String {
    let mut joined = rows.join("\n");
    joined.push('\n');
    joined
}

/// One block argument. A line end in `lines` starts the next line.
fn block(name: &str, lines: &str) -> String {
    format!("    {name}=r\"\"\"\n{lines}\n\"\"\",\n")
}

fn named(name: &str, value: &str) -> String {
    format!("    {name}=\"{value}\",\n")
}

fn call(verb: &str, arguments: &[String]) -> String {
    format!("{verb}(\n{})\n", arguments.concat())
}

fn program(calls: &[String]) -> String {
    calls.concat()
}

fn replace(file: &str, old: &str, new: &str) -> String {
    call(
        "replace",
        &[named("file", file), block("old", old), block("new", new)],
    )
}

fn delete(file: &str, old: &str) -> String {
    call("delete", &[named("file", file), block("old", old)])
}

fn replace_span(file: &str, start: &str, end: &str, new: &str) -> String {
    call(
        "replace",
        &[
            named("file", file),
            block("start", start),
            block("end", end),
            block("new", new),
        ],
    )
}

fn delete_span(file: &str, start: &str, end: &str) -> String {
    call(
        "delete",
        &[
            named("file", file),
            block("start", start),
            block("end", end),
        ],
    )
}

/// `side` is `after` or `before`.
fn insert(file: &str, side: &str, anchor: &str, new: &str) -> String {
    call(
        "insert",
        &[named("file", file), block(side, anchor), block("new", new)],
    )
}

/// `edge` is `top` or `bottom`.
fn insert_at(file: &str, edge: &str, new: &str) -> String {
    call(
        "insert",
        &[named("file", file), named("at", edge), block("new", new)],
    )
}

/// A move inside one file. `place` is the last argument.
fn move_in(file: &str, old: &str, place: String) -> String {
    call("move", &[named("file", file), block("old", old), place])
}

fn move_to(file: &str, old: &str, to: &str, place: String) -> String {
    call(
        "move",
        &[
            named("file", file),
            block("old", old),
            named("to", to),
            place,
        ],
    )
}

fn create(file: &str, new: &str) -> String {
    call("create", &[named("file", file), block("new", new)])
}

fn pattern(files: &str, find: &str, new: &str) -> String {
    let paths: Vec<String> = files.split(' ').map(|path| format!("\"{path}\"")).collect();
    call(
        "replace",
        &[
            format!("    files=[{}],\n", paths.join(", ")),
            format!("    find=r\"\"\"{find}\"\"\",\n"),
            format!("    new=r\"\"\"{new}\"\"\",\n"),
        ],
    )
}

/// A program of one call.
fn one(call: String) -> String {
    program(&[call])
}

// Staging.

#[test]
fn exec_records_program_source_as_script() {
    let (mut workspace, _disk) = setup(&[("f.txt", WORDS)]);
    let source = one(replace("f.txt", "alpha", "ALPHA"));
    run_ok(&mut workspace, &source);
    assert_eq!(workspace.tx_log[0].script, source);
    assert_eq!(workspace.tx_log[0].summary().script, source);
}

#[test]
fn replace_stages_exactly_and_leaves_disk_alone() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    let response = run_ok(
        &mut workspace,
        &one(replace("f.txt", "charlie", "one\\two")),
    );
    assert_eq!(
        response.output,
        "OK tx#1 line 1: replace f.txt@v2 3..3 (+1 -1)\n2|bravo\n3|one\\two\n4|delta\n"
    );
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nbravo\none\\two\ndelta\necho\nfoxtrot\ngolf\nhotel\n"
    );
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], WORDS.as_bytes());
}

#[test]
fn delete_and_insert_stage_exactly() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    run_ok(&mut workspace, &one(delete("f.txt", "delta")));
    run_ok(
        &mut workspace,
        &one(insert("f.txt", "after", "alpha", "  two")),
    );
    run_ok(
        &mut workspace,
        &one(insert("f.txt", "before", "hotel", "x")),
    );
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\n  two\nbravo\ncharlie\necho\nfoxtrot\ngolf\nx\nhotel\n"
    );
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], WORDS.as_bytes());
}

#[test]
fn text_is_staged_exactly_in_old_and_new() {
    let code = "a\n\tb  \n    d = \"\"\"doc\"\"\" '''x'''\nc\n";
    let (mut workspace, _) = setup(&[("f.txt", code)]);
    let new = "\n  x | y } \"q\" $1 \\n {\n    \"\"\"\n    '''\ntrail  ";
    let source = one(replace(
        "f.txt",
        "\tb  \n    d = \"\"\"doc\"\"\" '''x'''",
        new,
    ));
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), format!("a\n{new}\nc\n"));
}

#[test]
fn a_block_of_single_quotes_holds_a_line_that_would_close_the_other() {
    let code = "x = f(\n\"\"\",\n)\n";
    let (mut workspace, _) = setup(&[("f.py", code)]);
    let source = "replace(\n    file=\"f.py\",\n    old=r'''\n\"\"\",\n''',\n    new=r'''\n\"\"\", 1\n''',\n)\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.py"), "x = f(\n\"\"\", 1\n)\n");
}

#[test]
fn crlf_files_keep_their_line_ends() {
    let (mut workspace, _) = setup(&[("f.txt", "a\r\nb\r\nc\r\n")]);
    let source = program(&[
        replace("f.txt", "b", "B\nB2"),
        insert_at("f.txt", "bottom", "d"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "a\r\nB\r\nB2\r\nc\r\nd\r\n");
}

#[test]
fn move_keeps_a_carriage_return_that_is_line_content() {
    let (mut workspace, _) = setup(&[("cr.txt", "a\r\r\nb\r\nc\r\n")]);
    let source = one(call(
        "move",
        &[
            named("file", "cr.txt"),
            block("start", "b"),
            block("end", "c"),
            named("at", "top"),
        ],
    ));
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "cr.txt"), "b\r\nc\r\na\r\r\n");
}

const PIPELINE: &str = "from parsers import parse_csv\nimport os\n\ndef run(path):\n    rows = parse_csv(path)\n    return rows\n\ndef parse_kv_pairs(text):\n    pairs = {}\n    for part in text.split(\",\"):\n        key, value = part.split(\"=\")\n        pairs[key] = value\n    return pairs\n\ndef main():\n    run(\"x\")\n";
const PARSERS: &str = "import csv\n\ndef parse_csv(path):\n    return []\n";

#[test]
fn a_move_to_another_file_and_a_pattern_stage_together() {
    let (mut workspace, disk) = setup(&[("pipeline.py", PIPELINE), ("parsers.py", PARSERS)]);
    let source = program(&[
        call(
            "move",
            &[
                named("file", "pipeline.py"),
                block("start", "def parse_kv_pairs(text):"),
                block("end", "    return pairs"),
                named("to", "parsers.py"),
                named("at", "bottom"),
            ],
        ),
        pattern(
            "pipeline.py",
            "^(from parsers import .*)$",
            "$1, parse_kv_pairs",
        ),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "pipeline.py"),
        "from parsers import parse_csv, parse_kv_pairs\nimport os\n\ndef run(path):\n    rows = parse_csv(path)\n    return rows\n\n\ndef main():\n    run(\"x\")\n"
    );
    assert_eq!(
        text(&workspace, "parsers.py"),
        "import csv\n\ndef parse_csv(path):\n    return []\ndef parse_kv_pairs(text):\n    pairs = {}\n    for part in text.split(\",\"):\n        key, value = part.split(\"=\")\n        pairs[key] = value\n    return pairs\n"
    );
    assert_eq!(
        disk.lock().unwrap()[Path::new("pipeline.py")],
        PIPELINE.as_bytes()
    );
}

// Spans.

#[test]
fn a_span_ends_at_the_first_end_below_start_and_includes_it() {
    let code = "}\nfn a() {\n    x;\n}\nfn b() {\n}\n";
    let (mut workspace, _) = setup(&[("f.rs", code)]);
    run_ok(&mut workspace, &one(delete_span("f.rs", "fn a() {", "}")));
    assert_eq!(text(&workspace, "f.rs"), "}\nfn b() {\n}\n");
}

#[test]
fn end_is_searched_below_the_last_line_of_start() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nx\nb\nx\nc\n")]);
    run_ok(
        &mut workspace,
        &one(replace_span("f.txt", "a\nx", "x", "new")),
    );
    assert_eq!(text(&workspace, "f.txt"), "new\nc\n");
}

#[test]
fn end_above_start_is_refused() {
    let output = refusal(WORDS, &one(delete_span("f.txt", "echo", "bravo")));
    assert_eq!(
        output,
        reply(&[
            "error: `end` is not below `start` in f.txt",
            " --> program:6",
            "  |",
            "6 |     end=r\"\"\"",
            "  |     ^^^^^^^^",
            "note: `start` is lines 5..5",
            "help: write as `end` lines that are below `start`",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_start_or_end_that_is_not_there_is_refused() {
    let output = refusal(WORDS, &one(delete_span("f.txt", "zulu", "hotel")));
    assert_has(&output, &["error: `start` is not in f.txt", "program:3"]);
    let output = refusal(WORDS, &one(delete_span("f.txt", "alpha", "zulu")));
    assert_has(&output, &["error: `end` is not in f.txt", "program:6"]);
    let output = refusal("a\na\nb\n", &one(delete_span("f.txt", "a", "b")));
    assert_has(
        &output,
        &["error: `start` is in 2 places of f.txt: lines 1, 2"],
    );
}

// Locating quoted lines.

#[test]
fn old_in_several_places_lists_the_line_numbers() {
    let output = refusal("one\ntwo\none\n", &one(delete("f.txt", "one")));
    assert_eq!(
        output,
        reply(&[
            "error: `old` is in 2 places of f.txt: lines 1, 3",
            " --> program:3",
            "  |",
            "3 |     old=r\"\"\"",
            "  |     ^^^^^^^^",
            "help: use `replace`: quote a neighbour line in `old` too, and keep that line in `new`",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn the_list_of_places_is_capped() {
    let many = "x\n".repeat(13);
    let output = refusal(&many, &one(insert("f.txt", "after", "x", "y")));
    assert_has(
        &output,
        &[
            "error: `after` is in 13 places of f.txt: lines 1, 2, 3, 4, 5, 6, 7, 8, 9, 10 and 3 more\n",
            "so that it is in one place\n",
        ],
    );
}

#[test]
fn old_with_another_indent_shows_the_lines_of_the_file() {
    let code = "def f():\n    a = 1\n    return a\n";
    let output = refusal(code, &one(delete("f.txt", "a = 1\nreturn a")));
    assert_eq!(
        output,
        reply(&[
            "error: `old` is not in f.txt with this indent",
            " --> program:3",
            "  |",
            "3 |     old=r\"\"\"",
            "  |     ^^^^^^^^",
            "note: line 2 has the same text with other spaces",
            "help: copy the lines as the file has them",
            "    a = 1",
            "    return a",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn the_lines_shown_for_another_indent_are_capped() {
    let code = "  x\n".repeat(30);
    let old = vec!["x"; 30].join("\n");
    let output = refusal(&code, &one(delete("f.txt", &old)));
    assert_eq!(output.matches("\n  x").count(), 10, "{output}");
}

#[test]
fn a_part_of_a_line_shows_the_whole_line() {
    let output = refusal(WORDS, &one(insert("f.txt", "before", "arli", "x")));
    assert_has(
        &output,
        &[
            "error: `before` takes whole lines, and this is a part of line 3 of f.txt\n",
            "help: copy the whole line\ncharlie\n",
        ],
    );
}

#[test]
fn the_closest_place_names_the_first_line_that_differs() {
    let output = refusal(FOUR, &one(delete("f.txt", "bravo\nzulu\ndelta")));
    assert_has(
        &output,
        &[
            "error: `old` is not in f.txt\n",
            "note: it is close to lines 2..4, but line 3 is different\n  file: charlie\n  old: zulu\n",
        ],
    );
    let output = refusal(FOUR, &one(delete("f.txt", "delta\nzulu")));
    assert_has(&output, &["  file: the end of the file\n  old: zulu\n"]);
}

#[test]
fn lines_that_match_nothing_ask_for_a_copy() {
    for content in [WORDS, ""] {
        let output = refusal(content, &one(delete("f.txt", "zulu")));
        assert_has(
            &output,
            &[
                "error: `old` is not in f.txt\n",
                "help: copy whole lines from `tx peek`, without the number and the `|`\n",
            ],
        );
    }
}

#[test]
fn an_error_of_a_move_names_its_file() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let source = one(move_to("f.txt", "zulu", "g.txt", named("at", "top")));
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_has(&output, &["error: `old` is not in f.txt\n", "program:3"]);
    let source = one(move_to("f.txt", "bravo", "g.txt", block("after", "zulu")));
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_has(&output, &["error: `after` is not in g.txt\n", "program:7"]);
}

// Places and moves.

#[test]
fn insert_at_top_and_bottom() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source = program(&[
        insert_at("f.txt", "top", "top\n"),
        insert_at("f.txt", "bottom", "end"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "top\n\na\nb\nend\n");
}

#[test]
fn an_empty_file_takes_top_and_bottom_in_each_order() {
    for order in [["top", "bottom"], ["bottom", "top"]] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let calls = order.map(|edge| insert_at("f.txt", edge, edge));
        let output = run_ok(&mut workspace, &program(&calls)).output;
        assert_eq!(text(&workspace, "f.txt"), "top\nbottom\n", "{order:?}");
        // The report names the real line of each call.
        for (index, edge) in order.iter().enumerate() {
            let line = 1 + index * 7;
            let span = if *edge == "top" { "1..1" } else { "2..2" };
            let expected = format!("line {line}: insert f.txt@v2 {span} (+1)");
            assert!(output.contains(&expected), "{order:?}: {output}");
        }
    }
}

#[test]
fn two_inserts_at_one_edge_of_an_empty_file_are_refused() {
    for edge in ["top", "bottom"] {
        let source = program(&[insert_at("f.txt", edge, "a"), insert_at("f.txt", edge, "b")]);
        let output = refusal("", &source);
        assert_has(&output, &["add lines at the same place"]);
    }
}

#[test]
fn move_across_files_into_an_empty_file() {
    let (mut workspace, _) = setup(&[("a.txt", "one\ntwo\n"), ("b.txt", "")]);
    let source = one(move_to("a.txt", "one", "b.txt", named("at", "top")));
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "a.txt"), "two\n");
    assert_eq!(text(&workspace, "b.txt"), "one\n");
}

#[test]
fn move_with_no_to_goes_up_and_down_in_the_file() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let down = one(move_in("f.txt", "bravo", block("after", "echo")));
    run_ok(&mut workspace, &down);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ncharlie\ndelta\necho\nbravo\nfoxtrot\ngolf\nhotel\n"
    );
    let up = one(move_in("f.txt", "golf", block("before", "alpha")));
    let response = run_ok(&mut workspace, &up);
    assert_has(
        &response.output,
        &["move 1 lines f.txt@v5 -> f.txt@v5 1..1"],
    );
    assert_eq!(
        text(&workspace, "f.txt"),
        "golf\nalpha\ncharlie\ndelta\necho\nbravo\nfoxtrot\nhotel\n"
    );
}

#[test]
fn a_move_into_its_own_source_is_refused() {
    let source = one(move_in(
        "f.txt",
        "bravo\ncharlie\ndelta",
        block("after", "bravo"),
    ));
    let output = refusal(WORDS, &source);
    assert_eq!(
        output,
        reply(&[
            "error: move destination in f.txt before line 3 is inside its own source lines 2..4",
            " --> program:1",
            "  |",
            "1 | move(",
            "  | ^^^^^ this call",
            "help: write a destination outside the lines that the call moves",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_move_to_the_edge_of_its_own_source_changes_nothing() {
    for place in [block("before", "bravo"), block("after", "charlie")] {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        run_ok(
            &mut workspace,
            &one(move_in("f.txt", "bravo\ncharlie", place)),
        );
        assert_eq!(text(&workspace, "f.txt"), WORDS);
    }
}

// Several calls in one program.

#[test]
fn calls_give_one_result_in_every_order() {
    let calls = [
        move_in("f.txt", "alpha", named("at", "bottom")),
        move_in("f.txt", "hotel", named("at", "top")),
        replace("f.txt", "delta", "DELTA"),
    ];
    let expected = "hotel\nbravo\ncharlie\nDELTA\necho\nfoxtrot\ngolf\nalpha\n";
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        let ordered = order.map(|index| calls[index].clone());
        run_ok(&mut workspace, &program(&ordered));
        assert_eq!(text(&workspace, "f.txt"), expected, "order {order:?}");
    }
}

#[test]
fn adjacent_ranges_and_inserts_next_to_them_are_valid() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        replace("f.txt", "alpha", "ALPHA"),
        replace("f.txt", "bravo", "BRAVO"),
        delete("f.txt", "charlie"),
        replace("f.txt", "delta", "DELTA"),
        insert("f.txt", "after", "charlie", "between"),
        insert("f.txt", "before", "alpha", "top"),
        insert("f.txt", "after", "hotel", "bottom"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nALPHA\nBRAVO\nbetween\nDELTA\necho\nfoxtrot\ngolf\nhotel\nbottom\n"
    );
}

#[test]
fn two_calls_on_one_line_are_refused() {
    let source = program(&[replace("f.txt", "bravo", "x"), delete("f.txt", "bravo")]);
    let output = refusal(WORDS, &source);
    assert_eq!(
        output,
        reply(&[
            "error: delete and replace change the same line, f.txt:2",
            "  --> program:10",
            "   |",
            "10 | delete(",
            "   | ^^^^^^^ this call",
            "note: the other call is the replace at program line 1",
            "help: write one call for that line, or change the target of one call",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn two_inserts_at_one_place_are_refused() {
    let source = program(&[
        insert("f.txt", "after", "bravo", "x"),
        insert("f.txt", "before", "charlie", "y"),
    ]);
    let output = refusal(WORDS, &source);
    assert_has(
        &output,
        &[
            "error: insert and insert add lines at the same place, f.txt before line 3\n",
            "note: the other call is the insert at program line 1\n",
        ],
    );
}

#[test]
fn an_insert_inside_a_deleted_span_is_refused() {
    let source = program(&[
        delete_span("f.txt", "bravo", "delta"),
        insert("f.txt", "after", "charlie", "x"),
    ]);
    let output = refusal(WORDS, &source);
    assert_has(
        &output,
        &["error: the place of insert before line 4 of f.txt is inside lines 2..4 of delete\n"],
    );
}

/// Best of three runs of a program that inserts above line 1 and has a
/// A pattern `replace` that changes each of `pairs` separate lines.
fn run_top_insert_with_pattern(pairs: usize) -> std::time::Duration {
    let body = "word\nother\n".repeat(pairs);
    let source = program(&[
        insert("f.txt", "before", "first", "top"),
        pattern("f.txt", "word", "changed"),
    ]);
    let mut best = std::time::Duration::MAX;
    for _ in 0..3 {
        let (mut workspace, _) = setup(&[("f.txt", &format!("first\nother\n{body}"))]);
        let started = std::time::Instant::now();
        run_ok(&mut workspace, &source);
        best = best.min(started.elapsed());
        let lines = text(&workspace, "f.txt");
        assert!(lines.starts_with("top\nfirst\nother\nchanged\nother\n"));
    }
    best
}

#[test]
fn top_insert_with_a_large_pattern_takes_linear_time() {
    let small = run_top_insert_with_pattern(2000);
    let large = run_top_insert_with_pattern(16000);
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(ratio < 12.0, "8x the lines took {ratio:.1}x the time");
}

// Rejected programs.

#[test]
fn parse_error_is_exit_three_and_stages_nothing() {
    let output = refusal(WORDS, "frobnicate()\n");
    assert!(output.starts_with("error: "), "{output}");
    assert_has(
        &output,
        &[" --> program:1\n", "program rejected with 1 error"],
    );
    // A program that is cut inside a block stages nothing.
    let cut = delete("f.txt", "alpha");
    let cut = &cut[..cut.find("alpha").expect("the quoted line")];
    assert_has(&refusal(WORDS, cut), &["has no closing line"]);
    let output = refusal(WORDS, "frobnicate()\n");
    assert!(output.ends_with('\n'));
}

#[test]
fn a_rejection_emits_a_conflict_event_and_records_no_script() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = one(replace("f.txt", "nothing", "x"));
    let (response, events) = workspace.exec(&source, "agent", "x", false);
    assert_eq!(response.exit_code, 3);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Conflict { path, .. } if path == "f.txt"))
    );
    assert!(workspace.tx_log.is_empty());
}

#[test]
fn one_failing_call_stages_nothing_and_changes_no_version() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let source = program(&[
        replace("f.txt", "alpha", "A"),
        delete("f.txt", "zulu"),
        delete("g.txt", "two"),
    ]);
    assert_rejected(&mut workspace, &source, 3);
    assert_eq!(text(&workspace, "f.txt"), FOUR);
    assert_eq!(text(&workspace, "g.txt"), "one\ntwo\n");
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], FOUR.as_bytes());
}

#[test]
fn several_failing_calls_give_one_block_each_and_one_event() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = program(&[
        delete("nope.txt", "x"),
        replace("f.txt", "zulu", "x"),
        pattern("f.txt", "(", "x"),
    ]);
    let (response, events) = workspace.exec(&source, "agent", "three", false);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    let output = &response.output;
    assert_has(
        output,
        &[
            "error: file nope.txt does not exist\n",
            "\nerror: `old` is not in f.txt\n",
            "\nerror: the pattern is not a valid regular expression\n",
            "\n\nerror: program rejected with 3 errors; nothing staged\n",
        ],
    );
    assert_nothing_staged(&workspace);
    // The first failure names no file, so no event goes to a watcher.
    assert!(events.is_empty());
    let source = program(&[delete("f.txt", "zulu"), delete("nope.txt", "x")]);
    let (response, events) = workspace.exec(&source, "agent", "two", false);
    let mut reasons = Vec::new();
    for event in &events {
        if let Event::Conflict { reason, .. } = event {
            reasons.push(reason.as_str());
        }
    }
    assert_eq!(reasons, [response.output.trim_end()]);
}

#[test]
fn the_overlap_check_waits_until_every_call_resolves() {
    let source = program(&[
        replace("f.txt", "bravo", "x"),
        delete("f.txt", "bravo"),
        delete("f.txt", "zulu"),
    ]);
    let output = refusal(FOUR, &source);
    assert!(!output.contains("change the same line"), "{output}");
}

#[test]
fn missing_file_says_it_does_not_exist() {
    let output = refusal(FOUR, &one(delete("nope.txt", "x")));
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            " --> program:2",
            "  |",
            "2 |     file=\"nope.txt\",",
            "  |     ^^^^^^^^^^^^^^^^",
            "note: a path is relative to the workspace root",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_path_that_escapes_the_root_has_its_own_reply() {
    let output = refusal(FOUR, &one(delete("../x.txt", "x")));
    assert_has(
        &output,
        &[
            "error: path '../x.txt' escapes workspace root\n",
            "help: write a path below the workspace root\n",
        ],
    );
}

#[test]
fn a_file_that_cannot_load_has_its_own_reply() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("bin.dat"), vec![0xff, 0xfe, 0x00]);
    let output = assert_rejected(&mut workspace, &one(delete("bin.dat", "x")), 3);
    assert_has(
        &output,
        &[
            "error: file bin.dat cannot be loaded\n",
            "note: bin.dat is not valid UTF-8\n",
        ],
    );
}

#[test]
fn a_path_can_hold_a_space() {
    let (mut workspace, _) = setup(&[("my dir/f.txt", WORDS)]);
    run_ok(&mut workspace, &one(delete("my dir/f.txt", "alpha")));
    assert!(!text(&workspace, "my dir/f.txt").contains("alpha"));
}

#[test]
fn stale_file_keeps_exit_four_at_the_file_line() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    run_ok(&mut workspace, &one(replace("f.txt", "alpha", "A")));
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("f.txt"), b"changed\n".to_vec());
    let response = run(&mut workspace, &one(delete("f.txt", "bravo")));
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_has(
        &response.output,
        &[
            "error: STALE f.txt (modified externally on disk; run `tx reload f.txt`)\n",
            " --> program:2\n",
        ],
    );
    assert_eq!(workspace.tx_log.len(), 1);
}

// Edits of other actors.

const QUERY: &str = "fn query() {\n    let a = 1;\n    let b = 2;\n}\n\nfn other() {}\n";

/// Alice reads the file, then bob runs `bob`.
fn after_bob(bob: String) -> Workspace<MemStore> {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    peek_all(&mut workspace, "alice");
    let (response, _) = workspace.exec(&one(bob), "bob", "change", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    workspace
}

fn peek_all(workspace: &mut Workspace<MemStore>, actor: &str) {
    let (response, _) = workspace.peek("f.rs", None, None, None, actor);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

fn alice(workspace: &mut Workspace<MemStore>, call: String) -> Response {
    workspace.exec(&one(call), "alice", "mine", false).0
}

fn whole_query() -> String {
    replace_span("f.rs", "fn query() {", "}", "fn query() {}")
}

#[test]
fn a_change_of_a_quoted_line_refuses_the_edit() {
    let bob = replace("f.rs", "    let a = 1;", "    let a = 10;");
    let mut workspace = after_bob(bob);
    let response = alice(
        &mut workspace,
        replace("f.rs", "    let a = 1;\n    let b = 2;", "x"),
    );
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_eq!(workspace.tx_log.len(), 1);
    assert!(text(&workspace, "f.rs").contains("let a = 10;"));
}

#[test]
fn a_change_in_the_middle_of_a_span_is_a_conflict() {
    let cases = [
        replace("f.rs", "    let a = 1;", "    let a = 10;"),
        insert("f.rs", "after", "    let a = 1;", "    let c = 3;"),
        delete("f.rs", "    let b = 2;"),
    ];
    for bob in cases {
        let mut workspace = after_bob(bob);
        let before = text(&workspace, "f.rs");
        let response = alice(&mut workspace, whole_query());
        assert_eq!(response.exit_code, 4, "{}", response.output);
        assert_has(
            &response.output,
            &[
                "error: CONFLICT f.rs@v2 (tx#1 bob)",
                "since your last read at v1",
                "note: the lines of the file now\nf.rs@v2",
                "help: read the file with `tx peek f.rs`, then write the call again\n",
            ],
        );
        assert_eq!(text(&workspace, "f.rs"), before);
        assert_eq!(workspace.tx_log.len(), 1);
        // After a new read the edit is a choice, so it goes through.
        peek_all(&mut workspace, "alice");
        assert_eq!(alice(&mut workspace, whole_query()).exit_code, 0);
    }
}

#[test]
fn a_span_without_a_read_checks_from_the_loaded_version() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    let bob = one(replace("f.rs", "    let a = 1;", "    let a = 10;"));
    assert_eq!(workspace.exec(&bob, "bob", "a", false).0.exit_code, 0);
    let response = alice(&mut workspace, whole_query());
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_has(
        &response.output,
        &["(tx#1 bob)", "since the file loaded at v1"],
    );
}

#[test]
fn a_find_hit_counts_as_a_read() {
    let mut workspace = after_bob(replace("f.rs", "    let a = 1;", "    let a = 10;"));
    let (found, _) = workspace.find("let", &[], 50, "alice", &[], 0);
    assert_has(&found.output, &["f.rs@v2"]);
    assert_eq!(alice(&mut workspace, whole_query()).exit_code, 0);
}

#[test]
fn changes_right_above_and_below_move_the_edit_with_the_lines() {
    let cases = [
        insert_at("f.rs", "top", "// top"),
        insert("f.rs", "after", "}", "// below"),
        delete("f.rs", ""),
    ];
    for bob in cases {
        let span = whole_query();
        let old = replace("f.rs", QUERY.split("\n\n").next().unwrap(), "fn query() {}");
        for mine in [span, old] {
            let mut workspace = after_bob(bob.clone());
            let expected = text(&workspace, "f.rs").replace(
                "fn query() {\n    let a = 1;\n    let b = 2;\n}",
                "fn query() {}",
            );
            let response = alice(&mut workspace, mine);
            assert_eq!(response.exit_code, 0, "{}", response.output);
            assert_eq!(text(&workspace, "f.rs"), expected);
        }
    }
}

#[test]
fn a_second_copy_of_the_quoted_lines_refuses_the_edit() {
    let bob = insert_at("f.rs", "bottom", "    let a = 1;");
    let mut workspace = after_bob(bob);
    let response = alice(&mut workspace, delete("f.rs", "    let a = 1;"));
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(&response.output, &["is in 2 places of f.rs: lines 2, 7"]);
    assert_eq!(workspace.tx_log.len(), 1);
}

#[test]
fn own_earlier_edits_never_conflict() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    peek_all(&mut workspace, "alice");
    let first = replace("f.rs", "    let a = 1;", "    let a = 10;\n    let c = 3;");
    assert_eq!(alice(&mut workspace, first).exit_code, 0);
    let response = alice(&mut workspace, whole_query());
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

// Replace by a pattern.

#[test]
fn pattern_counts_each_file() {
    let (mut workspace, _) = setup(&[("a.py", "x x\n"), ("b.py", "x\ny\n")]);
    let response = run_ok(&mut workspace, &one(pattern("a.py b.py", "x", "z")));
    assert_eq!(
        response.output,
        "OK tx#1 line 1: replace a.py@v2, b.py@v2: 3 matches (a.py 2, b.py 1)\n"
    );
    assert_eq!(text(&workspace, "a.py"), "z z\n");
    assert_eq!(text(&workspace, "b.py"), "z\ny\n");
    let response = run_ok(&mut workspace, &one(pattern("b.py", "y", "w")));
    assert_eq!(
        response.output,
        "OK tx#2 line 1: replace b.py@v3: 1 match\n"
    );
}

#[test]
fn pattern_named_group_and_dollar_escape() {
    let (mut workspace, _) = setup(&[("f.txt", "price 5\nname bob\n")]);
    let source = program(&[
        pattern("f.txt", "price", "$$"),
        pattern("f.txt", r"name (?P<who>\w+)", "${who}!"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "$ 5\nbob!\n");
}

#[test]
fn a_file_with_no_match_fails_the_pattern_and_is_named() {
    let (mut workspace, _) = setup(&[("a.txt", "x\n"), ("b.txt", "q\n"), ("c.txt", "x\n")]);
    let output = assert_rejected(
        &mut workspace,
        &one(pattern("a.txt b.txt c.txt", "x", "y")),
        3,
    );
    assert_has(
        &output,
        &[
            "error: the pattern has no match in b.txt\n",
            "note: the pattern has matches in a.txt 1, c.txt 1\n",
            "help: remove this path from `files`, or change the pattern\n",
        ],
    );
}

#[test]
fn a_pattern_with_no_match_offers_the_literal_text() {
    let output = refusal("x = a[0]\n", &one(pattern("f.txt", "a[0]", "y")));
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in f.txt",
            " --> program:3",
            "  |",
            "3 |     find=r\"\"\"a[0]\"\"\",",
            "  |     ^^^^^^^^^^^^^^^^^ matches nothing as a regular expression",
            "note: the same characters occur 1 time as literal text",
            "help: for literal text write",
            "    find=r\"\"\"a\\[0\\]\"\"\",",
            "",
            SUMMARY_ONE,
        ])
    );
    let output = refusal(WORDS, &one(pattern("f.txt", "zulu", "y")));
    assert_has(
        &output,
        &["note: `find` is a regular expression and is case-sensitive\n"],
    );
}

#[test]
fn an_invalid_pattern_offers_the_literal_text() {
    let output = refusal(WORDS, &one(pattern("f.txt", "f() {", "y")));
    assert_has(
        &output,
        &["help: for literal text write\n    find=r\"\"\"f\\(\\) \\{\"\"\",\n"],
    );
}

#[test]
fn a_pattern_that_changes_nothing_is_refused() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nbar\n"), ("g.txt", "foo\n")]);
    let output = assert_rejected(
        &mut workspace,
        &one(pattern("f.txt g.txt", "foo", "foo")),
        3,
    );
    assert_has(
        &output,
        &[
            "error: replace changes nothing in f.txt, g.txt\n",
            "note: every match is replaced by the same text\n",
        ],
    );
}

#[test]
fn pattern_stages_one_edit_for_each_run_of_changed_lines() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nFOO\nbar\nFoo x\n")]);
    run_ok(&mut workspace, &one(pattern("f.txt", "(?i)foo", "foo")));
    assert_eq!(text(&workspace, "f.txt"), "foo\nfoo\nbar\nfoo x\n");
    assert_eq!(workspace.buffers[Path::new("f.txt")].history.len(), 2);
}

#[test]
fn a_match_without_change_still_claims_its_line() {
    let source = program(&[
        replace("f.txt", "foo2", "other"),
        pattern("f.txt", "(?i)foo", "foo"),
    ]);
    let output = refusal("foo\nfoo2\nFOO\n", &source);
    assert_has(&output, &["change the same line, f.txt:2"]);
}

#[test]
fn an_insert_between_two_substituted_lines_is_valid() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nz\n")]);
    let source = program(&[
        pattern("f.txt", "x", "y"),
        insert("f.txt", "after", "z", "end"),
        insert_at("f.txt", "top", "top"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "top\ny\ny\nz\nend\n");
}

#[test]
fn pattern_refuses_references_that_the_pattern_does_not_define() {
    for (find, new) in [("(foo)", "$2_bar"), ("(foo)", "$name"), ("foo", "${1}")] {
        let output = refusal("foo\n", &one(pattern("f.txt", find, new)));
        assert_has(
            &output,
            &[
                "error: the replacement uses a group that the pattern does not define\n",
                " --> program:4\n",
                "help: define the group in the pattern, or write `$$` for a literal dollar sign\n",
            ],
        );
    }
}

#[test]
fn pattern_accepts_references_that_the_pattern_defines_and_plain_dollars() {
    let cases = [
        ("(foo)", "${1}_bar", "foo_bar"),
        ("(foo)", "$1$1", "foofoo"),
        ("(?P<n>foo)", "$n!", "foo!"),
        ("(?P<n>foo)", "$1$1", "foofoo"),
        ("foo", "$0$0", "foofoo"),
        ("foo", "$$5", "$5"),
        ("foo", "$$1_bar", "$1_bar"),
        ("foo", "a$", "a$"),
        ("foo", "$-", "$-"),
        ("foo", "$ x", "$ x"),
        ("foo", "${", "${"),
        ("foo", "${n", "${n"),
    ];
    for (find, new, expected) in cases {
        let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
        run_ok(&mut workspace, &one(pattern("f.txt", find, new)));
        assert_eq!(
            text(&workspace, "f.txt"),
            format!("{expected}\n"),
            "{find} {new}"
        );
    }
}

#[test]
fn pattern_refuses_two_spellings_of_one_path() {
    let (mut workspace, _) = logged(&[("f.txt", WORDS)], None);
    let source = one(pattern("f.txt ./f.txt", "alpha", "A"));
    let (response, _) = workspace.exec(&source, "agent", "", false);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(&response.output, &["path named twice"]);
    assert!(workspace.tx_log.is_empty());
}

#[test]
fn a_move_to_another_spelling_of_its_file_is_refused() {
    let (mut workspace, _) = logged(&[("f.txt", WORDS)], None);
    let source = one(move_to("f.txt", "alpha", "./f.txt", named("at", "bottom")));
    let (response, _) = workspace.exec(&source, "agent", "", false);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(&response.output, &["to is the same path as file"]);
    assert!(workspace.tx_log.is_empty());
}

// Reading the disk.

/// A disk that logs each read. After the first read of one file, that
/// file takes new content, as if another process wrote it.
struct ReadLogStore {
    inner: MemStore,
    reads: Arc<Mutex<Vec<PathBuf>>>,
    later: Option<(PathBuf, Vec<u8>)>,
}

impl FileStore for ReadLogStore {
    fn root_display(&self) -> String {
        self.inner.root_display()
    }

    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
        self.inner.resolve_rel_path(raw.trim_start_matches("./"))
    }

    fn exists(&self, rel: &Path) -> bool {
        self.inner.exists(rel)
    }

    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
        let bytes = self.inner.read_bytes(rel)?;
        let mut reads = self.reads.lock().unwrap();
        reads.push(rel.to_path_buf());
        let first = reads.iter().filter(|read| read.as_path() == rel).count() == 1;
        match &self.later {
            Some((path, later)) if first && path == rel => self.inner.write_atomic(rel, later)?,
            _ => {}
        }
        Ok(bytes)
    }

    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        self.inner.write_atomic(rel, bytes)
    }

    fn remove(&self, rel: &Path) -> Result<(), String> {
        self.inner.remove(rel)
    }

    fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf> {
        self.inner.list_files(search_roots)
    }
}

type ReadLog = Arc<Mutex<Vec<PathBuf>>>;

fn logged(
    entries: &[(&str, &str)],
    later: Option<(&str, &str)>,
) -> (Workspace<ReadLogStore>, ReadLog) {
    let mut files = BTreeMap::new();
    for (path, content) in entries {
        files.insert(PathBuf::from(path), content.as_bytes().to_vec());
    }
    let reads = ReadLog::default();
    let store = ReadLogStore {
        inner: MemStore {
            files: Arc::new(Mutex::new(files)),
        },
        reads: Arc::clone(&reads),
        later: later.map(|(path, content)| (PathBuf::from(path), content.as_bytes().to_vec())),
    };
    (Workspace::new(store), reads)
}

#[test]
fn file_changed_after_planning_is_not_edited_at_the_planned_lines() {
    for later in [None, Some(("f.txt", "header\nx\ntarget\ny\n"))] {
        let (mut workspace, _) = logged(&[("f.txt", "x\ntarget\ny\n")], later);
        let source = one(delete("f.txt", "target"));
        let (response, _) = workspace.exec(&source, "agent", "", false);
        assert_eq!(response.exit_code, 0, "{}", response.output);
        let bytes = workspace.buffers[Path::new("f.txt")].to_bytes();
        assert_eq!(String::from_utf8(bytes).unwrap(), "x\ny\n", "{later:?}");
    }
}

#[test]
fn exec_reads_each_distinct_file_once() {
    let (mut workspace, reads) = logged(&[("f.txt", WORDS), ("g.txt", WORDS)], None);
    let source = program(&[
        replace("f.txt", "alpha", "A"),
        delete("f.txt", "bravo"),
        insert("f.txt", "after", "charlie", "c2"),
        pattern("g.txt", "echo", "E"),
        pattern("f.txt g.txt", "golf", "G"),
    ]);
    let (response, _) = workspace.exec(&source, "agent", "", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let mut paths = reads.lock().unwrap().clone();
    paths.sort();
    assert_eq!(paths, [PathBuf::from("f.txt"), PathBuf::from("g.txt")]);
}

// Undo, commit and create.

#[test]
fn one_undo_reverts_the_whole_program_and_the_log_has_one_transaction() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "q\n")]);
    let source = program(&[
        replace("f.txt", "bravo", "BRAVO"),
        delete("f.txt", "delta"),
        move_to("f.txt", "golf", "g.txt", named("at", "bottom")),
        insert("f.txt", "after", "hotel", "new"),
    ]);
    let (response, _) = workspace.exec(&source, "agent", "three things", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(workspace.tx_log.len(), 1);
    assert_eq!(workspace.tx_log[0].intent, "three things");
    assert_eq!(workspace.tx_log[0].files.len(), 2);
    let (undone, _) = workspace.undo(None, "agent");
    assert_eq!(undone.exit_code, 0, "{}", undone.output);
    assert_eq!(text(&workspace, "f.txt"), WORDS);
    assert_eq!(text(&workspace, "g.txt"), "q\n");
}

#[test]
fn commit_writes_the_staged_program() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    run_ok(&mut workspace, &one(delete("f.txt", "alpha")));
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], WORDS.as_bytes());
    let (response, _) = workspace.commit(&["f.txt".to_string()], "agent", true, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(
        disk.lock().unwrap()[Path::new("f.txt")],
        "bravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n".as_bytes()
    );
}

fn new_file() -> String {
    create("src/new.txt", "one\ntwo")
}

#[test]
fn create_stages_a_new_file_that_commit_writes() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    let source = program(&[new_file(), replace("f.txt", "alpha", "ALPHA")]);
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .starts_with("OK tx#1 line 1: create src/new.txt@v2 1..2 (+2)\n"),
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "src/new.txt"), "one\ntwo\n");
    assert!(!disk.lock().unwrap().contains_key(Path::new("src/new.txt")));
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let disk = disk.lock().unwrap();
    assert_eq!(disk[Path::new("src/new.txt")], b"one\ntwo\n");
    assert!(disk[Path::new("f.txt")].starts_with(b"ALPHA\n"));
}

#[test]
fn create_refuses_a_file_on_disk_or_in_a_staged_create() {
    let (mut workspace, _) = setup(&[("src/new.txt", "old\n")]);
    let output = assert_rejected(&mut workspace, &one(new_file()), 3);
    assert_has(&output, &["src/new.txt exists"]);
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, &one(new_file()));
    let response = run(&mut workspace, &one(new_file()));
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(&response.output, &["src/new.txt exists"]);
}

#[test]
fn create_refuses_a_path_that_differs_only_by_case() {
    let upper = create("src/N.txt", "upper");
    let lower = create("src/n.txt", "lower");
    // Across actors: the staged create is shared, so bob is refused too.
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, &one(upper.clone()));
    let (response, _) = workspace.exec(&one(lower.clone()), "bob", "case twin", false);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(&response.output, &["src/n.txt exists"]);
    assert!(!workspace.buffers.contains_key(Path::new("src/n.txt")));
    // Within one program.
    let (mut workspace, _) = setup(&[]);
    let output = assert_rejected(&mut workspace, &program(&[upper, lower]), 3);
    assert_has(&output, &["src/n.txt exists"]);
}

#[test]
fn create_refuses_a_parent_or_child_of_a_staged_create() {
    let parent = create("pkg", "x");
    let child = create("pkg/mod.rs", "x");
    for (first, second) in [(&parent, &child), (&child, &parent)] {
        let (mut workspace, _) = setup(&[]);
        run_ok(&mut workspace, &one(first.clone()));
        let (response, _) = workspace.exec(&one(second.clone()), "bob", "nested", false);
        assert_eq!(response.exit_code, 3, "{}", response.output);
        let (mut workspace, _) = setup(&[]);
        assert_rejected(
            &mut workspace,
            &program(&[first.clone(), second.clone()]),
            3,
        );
    }
}

#[test]
fn create_after_a_delete_on_disk_does_not_reuse_read_versions() {
    let (mut workspace, disk) = setup(&[("a.rs", "one\n")]);
    run_ok(&mut workspace, &one(insert_at("a.rs", "bottom", "two")));
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    disk.lock().unwrap().remove(Path::new("a.rs"));
    run_ok(&mut workspace, &one(create("a.rs", "new")));
    assert!(workspace.buffers[Path::new("a.rs")].base_version > 2);
}

#[test]
fn a_program_that_creates_a_file_does_not_also_edit_it() {
    let (mut workspace, _) = setup(&[]);
    let source = program(&[new_file(), insert_at("src/new.txt", "bottom", "three")]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_has(&output, &["this program creates src/new.txt"]);
}

#[test]
fn a_staged_new_file_takes_later_edits() {
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, &one(new_file()));
    run_ok(
        &mut workspace,
        &one(insert("src/new.txt", "after", "one", "x")),
    );
    assert_eq!(text(&workspace, "src/new.txt"), "one\nx\ntwo\n");
}

#[test]
fn commit_refuses_a_new_file_that_appeared_on_disk() {
    let (mut workspace, disk) = setup(&[]);
    run_ok(&mut workspace, &one(new_file()));
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("src/new.txt"), b"other\n".to_vec());
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert!(
        response.output.starts_with("STALE src/new.txt"),
        "{}",
        response.output
    );
    assert_eq!(disk.lock().unwrap()[Path::new("src/new.txt")], b"other\n");
}

#[test]
fn undo_of_a_create_leaves_no_file_to_write() {
    let (mut workspace, disk) = setup(&[]);
    run_ok(&mut workspace, &one(new_file()));
    let (response, _) = workspace.undo(None, "agent");
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert!(!disk.lock().unwrap().contains_key(Path::new("src/new.txt")));
    run_ok(&mut workspace, &one(new_file()));
    assert_eq!(text(&workspace, "src/new.txt"), "one\ntwo\n");
}

// delete_file.

fn delete_file(file: &str) -> String {
    call("delete_file", &[named("file", file)])
}

#[test]
fn delete_file_stages_a_deletion_that_commit_writes() {
    let (mut workspace, disk) = setup(&[("old.txt", "one\ntwo\n"), ("f.txt", WORDS)]);
    let source = program(&[delete_file("old.txt"), replace("f.txt", "alpha", "ALPHA")]);
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .starts_with("OK tx#1 line 1: delete_file old.txt@v2 (-2)\n"),
        "{}",
        response.output
    );
    assert!(disk.lock().unwrap().contains_key(Path::new("old.txt")));
    let listed = workspace.ls(&[], None, 10).output;
    assert_eq!(listed, "f.txt@v2 dirty\n");
    let (found, _) = workspace.find("one|ALPHA", &[], 10, "agent", &[], 0);
    assert_eq!(found.output, "f.txt@v2\n1:ALPHA\n");
    let status = workspace.status(false).output;
    assert_has(&status, &["  D old.txt@v2\n", "  M f.txt@v2\n"]);
    let (response, _) = workspace.commit(&[], "agent", false, true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_has(&response.output, &["\"lines_removed\": 3"]);
    assert_eq!(disk.lock().unwrap().len(), 1);
    assert_eq!(workspace.tx_log[0].status, TxStatus::Committed);
    // The path is free again, and no old version comes back.
    run_ok(&mut workspace, &one(create("old.txt", "new")));
    assert!(workspace.buffers[Path::new("old.txt")].base_version > 1);
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(disk.lock().unwrap()[Path::new("old.txt")], b"new\n");
}

#[test]
fn undo_of_delete_file_brings_the_exact_file_back() {
    for content in ["one\ntwo\n", "no newline", "a\r\nb\r\n", "\u{feff}x\n", ""] {
        let (mut workspace, disk) = setup(&[("old.txt", content)]);
        run_ok(&mut workspace, &one(delete_file("old.txt")));
        assert!(workspace.buffers[Path::new("old.txt")].is_dirty());
        let (undone, _) = workspace.undo(None, "agent");
        assert_eq!(undone.exit_code, 0, "{}", undone.output);
        assert_eq!(text(&workspace, "old.txt"), content);
        assert!(!workspace.buffers[Path::new("old.txt")].is_dirty());
        let (peeked, _) = workspace.peek("old.txt", None, None, None, "agent");
        assert_eq!(peeked.exit_code, 0, "{}", peeked.output);
        assert_eq!(
            disk.lock().unwrap()[Path::new("old.txt")],
            content.as_bytes()
        );
    }
}

#[test]
fn commit_removes_an_empty_file() {
    let (mut workspace, disk) = setup(&[("old.txt", "")]);
    run_ok(&mut workspace, &one(delete_file("old.txt")));
    assert_eq!(
        workspace.diff(None, None, None).output,
        "diff --git a/old.txt b/old.txt\ndeleted file mode 100644\n\n"
    );
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.output, "COMMITTED 1 files: old.txt\n");
    assert!(disk.lock().unwrap().is_empty());
}

#[test]
fn a_deleted_file_takes_no_read_edit_or_create() {
    let (mut workspace, _) = setup(&[("old.txt", "one\n")]);
    run_ok(&mut workspace, &one(delete_file("old.txt")));
    let want = "old.txt is deleted in staged tx#1 by agent";
    let (peeked, _) = workspace.peek("old.txt", None, None, None, "bob");
    assert_eq!((peeked.exit_code, peeked.output), (3, format!("{want}\n")));
    let calls = [
        replace("old.txt", "one", "two"),
        delete_file("old.txt"),
        create("old.txt", "new"),
    ];
    for call in calls {
        let response = run(&mut workspace, &one(call));
        assert_eq!(response.exit_code, 3, "{}", response.output);
        assert_has(&response.output, &[want]);
    }
    // A disk that ignores case holds the old name until the commit.
    let twin = run(&mut workspace, &one(create("OLD.txt", "new")));
    assert_has(&twin.output, &["OLD.txt exists"]);
}

#[test]
fn delete_file_refuses_a_missing_file_and_a_file_that_the_program_edits() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "q\n")]);
    let output = assert_rejected(&mut workspace, &one(delete_file("none.txt")), 3);
    assert_has(&output, &["file none.txt does not exist"]);
    let others = [
        replace("f.txt", "alpha", "ALPHA"),
        insert_at("f.txt", "top", "x"),
        move_to("f.txt", "golf", "g.txt", named("at", "bottom")),
        pattern("f.txt", "alpha", "ALPHA"),
        delete_file("f.txt"),
    ];
    for other in others {
        for calls in [
            [other.clone(), delete_file("f.txt")],
            [delete_file("f.txt"), other],
        ] {
            let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "q\n")]);
            let output = assert_rejected(&mut workspace, &program(&calls), 3);
            assert_has(&output, &["change the same file, f.txt", "second program"]);
        }
    }
}

#[test]
fn delete_file_refuses_the_staged_or_unseen_work_of_another_actor() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let (peeked, _) = workspace.peek("f.txt", None, None, None, "agent");
    assert_eq!(peeked.exit_code, 0);
    let edit = one(replace("f.txt", "alpha", "ALPHA"));
    assert_eq!(workspace.exec(&edit, "bob", "", false).0.exit_code, 0);
    let staged = run(&mut workspace, &one(delete_file("f.txt")));
    assert_has(&staged.output, &["f.txt has staged edits from tx#1 by bob"]);
    assert_eq!(workspace.commit(&[], "bob", false, false).0.exit_code, 0);
    let unseen = run(&mut workspace, &one(delete_file("f.txt")));
    assert_eq!(unseen.exit_code, 4, "{}", unseen.output);
    workspace.peek("f.txt", None, None, None, "agent");
    run_ok(&mut workspace, &one(delete_file("f.txt")));
}

#[test]
fn delete_file_of_a_staged_new_file_leaves_nothing_to_write() {
    let (mut workspace, disk) = setup(&[]);
    run_ok(&mut workspace, &one(new_file()));
    run_ok(&mut workspace, &one(delete_file("src/new.txt")));
    assert_eq!(workspace.ls(&[], None, 10).output, "0 files\n");
    assert!(!workspace.buffers[Path::new("src/new.txt")].is_dirty());
    let (undone, _) = workspace.undo(None, "agent");
    assert_eq!(undone.exit_code, 0, "{}", undone.output);
    assert_eq!(text(&workspace, "src/new.txt"), "one\ntwo\n");
    run_ok(&mut workspace, &one(delete_file("src/new.txt")));
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.output, "nothing to commit\n");
    assert!(disk.lock().unwrap().is_empty());
}

#[test]
fn commit_checks_the_disk_before_it_removes_a_file() {
    let (mut workspace, disk) = setup(&[("old.txt", "one\n")]);
    run_ok(&mut workspace, &one(delete_file("old.txt")));
    let path = PathBuf::from("old.txt");
    disk.lock()
        .unwrap()
        .insert(path.clone(), b"other\n".to_vec());
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_eq!(disk.lock().unwrap()[&path], b"other\n");
    // A file that something else removed is as the commit wants it.
    disk.lock().unwrap().remove(&path);
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_commit_that_cannot_remove_a_file_keeps_its_deletion_staged() {
    /// A disk that refuses each removal.
    struct NoRemove(MemStore);
    impl FileStore for NoRemove {
        fn root_display(&self) -> String {
            self.0.root_display()
        }
        fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
            self.0.resolve_rel_path(raw)
        }
        fn exists(&self, rel: &Path) -> bool {
            self.0.exists(rel)
        }
        fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
            self.0.read_bytes(rel)
        }
        fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
            self.0.write_atomic(rel, bytes)
        }
        fn remove(&self, _rel: &Path) -> Result<(), String> {
            Err("disk refuses".into())
        }
        fn list_files(&self, search_roots: &[PathBuf]) -> Vec<PathBuf> {
            self.0.list_files(search_roots)
        }
    }
    let (inner, disk) = setup(&[("old.txt", "one\n"), ("f.txt", WORDS)]);
    let mut workspace = Workspace::new(NoRemove(inner.into_store()));
    let source = program(&[delete_file("old.txt"), replace("f.txt", "alpha", "ALPHA")]);
    assert_eq!(workspace.exec(&source, "agent", "", false).0.exit_code, 0);
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 5, "{}", response.output);
    assert_eq!(response.output, "disk refuses; already written: f.txt\n");
    assert!(workspace.buffers[Path::new("old.txt")].deleted);
    assert!(!workspace.buffers[Path::new("f.txt")].is_dirty());
    assert_eq!(workspace.tx_log[0].status, TxStatus::Staged);
    assert_eq!(disk.lock().unwrap()[Path::new("old.txt")], b"one\n");
}

#[test]
fn reload_drops_a_staged_deletion() {
    let (mut workspace, _) = setup(&[("old.txt", "one\n")]);
    run_ok(&mut workspace, &one(delete_file("old.txt")));
    let (response, _) = workspace.reload(&[]);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(workspace.tx_log[0].status, TxStatus::Reverted);
    assert_eq!(text(&workspace, "old.txt"), "one\n");
}

#[test]
fn the_diff_of_a_deleted_file_ends_in_dev_null_for_each_filter() {
    let (mut workspace, _) = setup(&[("a.txt", "one\n"), ("e.txt", ""), ("f.txt", WORDS)]);
    let source = program(&[
        delete_file("a.txt"),
        delete_file("e.txt"),
        replace("f.txt", "alpha", "ALPHA"),
    ]);
    run_ok(&mut workspace, &source);
    let gone = "--- a/a.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-one\n";
    let empty = "diff --git a/e.txt b/e.txt\ndeleted file mode 100644\n\n";
    let all = workspace.diff(None, None, None).output;
    assert!(
        all.starts_with(&format!("{gone}{empty}--- a/f.txt\n")),
        "{all}"
    );
    assert_eq!(workspace.diff(None, Some(1), None).output, all);
    for (path, want) in [("a.txt", gone), ("e.txt", empty)] {
        assert_eq!(workspace.diff(Some(path), None, None).output, want);
        let by = workspace.diff(Some(path), None, Some("agent")).output;
        assert_eq!(by, format!("# tx#1 agent - test intent\n{want}"));
    }
}

// rename_file.

fn rename_file(file: &str, to: &str) -> String {
    call("rename_file", &[named("file", file), named("to", to)])
}

#[test]
fn rename_file_stages_a_new_path_that_commit_writes() {
    let (mut workspace, disk) = setup(&[("old.txt", "one\ntwo\n"), ("f.txt", WORDS)]);
    let source = program(&[
        rename_file("old.txt", "sub/new.txt"),
        replace("f.txt", "alpha", "ALPHA"),
    ]);
    let response = run_ok(&mut workspace, &source);
    let report = "OK tx#1 line 1: rename_file old.txt -> sub/new.txt@v2 (2 lines)\n";
    assert!(response.output.starts_with(report), "{}", response.output);
    let status = workspace.status(false).output;
    assert_has(&status, &["  D old.txt@v2\n", "  M sub/new.txt@v2\n"]);
    let listed = workspace.ls(&[], None, 10).output;
    assert_eq!(listed, "f.txt@v2 dirty\nsub/new.txt@v2 new\n");
    assert_eq!(disk.lock().unwrap().len(), 2);
    // The new path takes edits like any other file.
    run_ok(&mut workspace, &one(replace("sub/new.txt", "two", "TWO")));
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let disk = disk.lock().unwrap();
    assert!(!disk.contains_key(Path::new("old.txt")));
    assert_eq!(disk[Path::new("sub/new.txt")], b"one\nTWO\n");
}

#[test]
fn rename_file_keeps_the_exact_bytes_and_undo_brings_the_file_back() {
    let contents = [
        "one\ntwo\n",
        "no newline",
        "a\r\nb\r\n",
        "\u{feff}x\n",
        "\u{feff}",
        "",
    ];
    for content in contents {
        let (mut workspace, disk) = setup(&[("old.txt", content)]);
        for _ in 0..2 {
            run_ok(&mut workspace, &one(rename_file("old.txt", "new.txt")));
            assert_eq!(text(&workspace, "new.txt"), content);
            let (undone, _) = workspace.undo(None, "agent");
            assert_eq!(undone.exit_code, 0, "{}", undone.output);
            assert_eq!(text(&workspace, "old.txt"), content);
            for buf in workspace.buffers.values() {
                assert!(!buf.is_dirty(), "{}", buf.rel_path.display());
            }
        }
        run_ok(&mut workspace, &one(rename_file("old.txt", "new.txt")));
        // The undone rename left no style behind for a new file.
        run_ok(&mut workspace, &one(create("made.txt", "x")));
        assert_eq!(text(&workspace, "made.txt"), "x\n");
        let (response, _) = workspace.commit(&[], "agent", false, false);
        assert_eq!(response.exit_code, 0, "{}", response.output);
        let disk = disk.lock().unwrap();
        assert_eq!(disk.len(), 2);
        assert_eq!(disk[Path::new("new.txt")], content.as_bytes());
        assert!(!workspace.buffers[Path::new("new.txt")].is_dirty());
    }
}

#[test]
fn a_create_after_an_undone_rename_has_the_style_of_a_new_file() {
    let (mut workspace, _) = setup(&[("old.txt", "\u{feff}a\r\nb")]);
    run_ok(&mut workspace, &one(rename_file("old.txt", "new.txt")));
    assert_eq!(workspace.undo(None, "agent").0.exit_code, 0);
    run_ok(&mut workspace, &one(create("new.txt", "x\ny")));
    assert_eq!(text(&workspace, "new.txt"), "x\ny\n");
}

#[test]
fn a_renamed_file_is_renamed_again_and_each_undo_steps_back() {
    let (mut workspace, disk) = setup(&[("a.txt", "\u{feff}1\r\n2")]);
    run_ok(&mut workspace, &one(rename_file("a.txt", "b.txt")));
    run_ok(&mut workspace, &one(rename_file("b.txt", "c.txt")));
    assert_eq!(workspace.ls(&[], None, 10).output, "c.txt@v2 new\n");
    // Another file at the middle path does not change what the undo restores.
    run_ok(&mut workspace, &one(create("b.txt", "x")));
    assert_eq!(workspace.undo(None, "agent").0.exit_code, 0);
    assert_eq!(workspace.undo(None, "agent").0.exit_code, 0);
    assert_eq!(text(&workspace, "b.txt"), "\u{feff}1\r\n2");
    run_ok(&mut workspace, &one(rename_file("b.txt", "c.txt")));
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let disk = disk.lock().unwrap();
    assert_eq!(disk.len(), 1);
    assert_eq!(disk[Path::new("c.txt")], "\u{feff}1\r\n2".as_bytes());
}

#[test]
fn a_commit_never_removes_the_old_file_without_the_new_one() {
    let commit = |workspace: &mut Workspace<_>, paths: &[&str]| {
        let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
        workspace.commit(&paths, "agent", false, false).0
    };
    let files = [("a.txt", "1\n"), ("gone.txt", "x\n")];
    let (mut workspace, disk) = setup(&files);
    run_ok(&mut workspace, &one(rename_file("a.txt", "b.txt")));
    let refused = commit(&mut workspace, &["a.txt"]);
    assert_eq!(refused.exit_code, 3, "{}", refused.output);
    assert_has(
        &refused.output,
        &["a.txt is renamed to b.txt", "nothing written"],
    );
    // The new path can be renamed again, and the check follows it.
    run_ok(&mut workspace, &one(rename_file("b.txt", "c.txt")));
    let refused = commit(&mut workspace, &["a.txt"]);
    assert_eq!(refused.exit_code, 3, "{}", refused.output);
    assert_has(&refused.output, &["c.txt, which this commit leaves out"]);
    assert_eq!(disk.lock().unwrap().len(), 2);
    // A plain deletion commits alone, and so does the new half.
    run_ok(
        &mut workspace,
        &one(call("delete_file", &[named("file", "gone.txt")])),
    );
    assert_eq!(commit(&mut workspace, &["gone.txt"]).exit_code, 0);
    assert_eq!(commit(&mut workspace, &["c.txt"]).exit_code, 0);
    assert_eq!(commit(&mut workspace, &["a.txt"]).exit_code, 0);
    let disk = disk.lock().unwrap();
    assert_eq!(disk.len(), 1);
    assert_eq!(disk[Path::new("c.txt")], b"1\n");
}

#[test]
fn rename_file_refuses_a_path_that_is_taken() {
    let files = [("f.txt", WORDS), ("g.txt", "q\n")];
    for (to, want) in [
        ("g.txt", "g.txt exists"),
        ("f.txt", "f.txt exists"),
        ("F.txt", "F.txt exists"),
        ("f.txt/sub", "f.txt/sub exists"),
        (".git/x", "tx does not write"),
    ] {
        let (mut workspace, _) = setup(&files);
        let output = assert_rejected(&mut workspace, &one(rename_file("f.txt", to)), 3);
        assert_has(&output, &[want]);
    }
    let (mut workspace, _) = setup(&files);
    let output = assert_rejected(&mut workspace, &one(rename_file("none", "to")), 3);
    assert_has(&output, &["file none does not exist"]);
    run_ok(&mut workspace, &one(delete_file("g.txt")));
    let gone = run(&mut workspace, &one(rename_file("f.txt", "g.txt")));
    assert_has(&gone.output, &["g.txt is deleted in staged tx#1 by agent"]);
}

#[test]
fn rename_file_refuses_a_file_that_the_program_edits() {
    let rename = rename_file("f.txt", "n.txt");
    let edits = [
        replace("f.txt", "alpha", "ALPHA"),
        delete_file("f.txt"),
        rename_file("f.txt", "m.txt"),
    ];
    for edit in edits {
        for calls in [[edit.clone(), rename.clone()], [rename.clone(), edit]] {
            let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
            let output = assert_rejected(&mut workspace, &program(&calls), 3);
            assert_has(&output, &["change the same file, f.txt", "second program"]);
        }
    }
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let after = program(&[rename, replace("n.txt", "alpha", "ALPHA")]);
    let output = assert_rejected(&mut workspace, &after, 3);
    assert_has(
        &output,
        &[
            "this program creates n.txt",
            "edit a renamed file in a second program",
        ],
    );
}

#[test]
fn rename_file_refuses_the_staged_work_of_another_actor() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let edit = one(replace("f.txt", "alpha", "ALPHA"));
    assert_eq!(workspace.exec(&edit, "bob", "", false).0.exit_code, 0);
    let response = run(&mut workspace, &one(rename_file("f.txt", "n.txt")));
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(
        &response.output,
        &["f.txt has staged edits from tx#1 by bob"],
    );
}

// Reports and diffs.

#[test]
fn report_for_move_and_pattern_on_two_files() {
    let (mut workspace, _) = setup(&[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "x1\nx2\n")]);
    let source = program(&[
        move_to("a.txt", "two", "b.txt", named("at", "bottom")),
        pattern("b.txt", "x", "y"),
    ]);
    let response = run_ok(&mut workspace, &source);
    assert_eq!(
        response.output,
        "OK tx#1 line 1: move 1 lines a.txt@v2 -> b.txt@v3 3..3\n2|y2\n3|two\n\
         OK tx#1 line 9: replace b.txt@v3: 2 matches\n"
    );
    assert_eq!(text(&workspace, "a.txt"), "one\nthree\n");
    assert_eq!(text(&workspace, "b.txt"), "y1\ny2\ntwo\n");
}

#[test]
fn report_ranges_follow_the_edits_above_them() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        insert("f.txt", "after", "alpha", "n1\nn2"),
        replace("f.txt", "delta", "D"),
        delete("f.txt", "foxtrot"),
    ]);
    let response = run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nn1\nn2\nbravo\ncharlie\nD\necho\ngolf\nhotel\n"
    );
    assert_eq!(
        response.output,
        "OK tx#1 line 1: insert f.txt@v4 2..3 (+2)\n1|alpha\n2|n1\n3|n2\n4|bravo\n\
         OK tx#1 line 11: replace f.txt@v4 6..6 (+1 -1)\n5|charlie\n6|D\n7|echo\n\
         OK tx#1 line 20: delete f.txt@v4 at 8 (-1)\n7|echo\n8|golf\n"
    );
}

#[test]
fn report_for_delete_at_the_end() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let end = run_ok(&mut workspace, &one(delete("f.txt", "hotel")));
    assert_eq!(
        end.output,
        "OK tx#1 line 1: delete f.txt@v2 at 8 (-1)\n7|golf\n"
    );
}

#[test]
fn report_with_full_diff_has_no_views_then_the_diff() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[replace("f.txt", "bravo", "B"), delete("f.txt", "golf")]);
    let (response, _) = workspace.exec(&source, "agent", "diff", true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let heads = "OK tx#1 line 1: replace f.txt@v3 2..2 (+1 -1)\n\
                 OK tx#1 line 10: delete f.txt@v3 at 7 (-1)\n";
    assert_eq!(
        response.output,
        format!("{heads}{}", workspace.tx_log[0].diff)
    );
    assert_has(&response.output, &["--- a/f.txt\n+++ b/f.txt\n"]);
    assert!(!response.output.contains("2|B"));
}

fn apply_diff(original: &str, diff: &str) -> String {
    let old: Vec<&str> = original.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut cursor = 0;
    for line in diff.lines().skip(2) {
        if let Some(header) = line.strip_prefix("@@ -") {
            let start: usize = header.split([',', ' ']).next().unwrap().parse().unwrap();
            while cursor + 1 < start {
                out.push(old[cursor].to_string());
                cursor += 1;
            }
        } else if let Some(added) = line.strip_prefix('+') {
            out.push(added.to_string());
        } else if let Some(kept) = line.strip_prefix(' ') {
            assert_eq!(old[cursor], kept);
            out.push(kept.to_string());
            cursor += 1;
        } else if let Some(removed) = line.strip_prefix('-') {
            assert_eq!(old[cursor], removed);
            cursor += 1;
        }
    }
    while cursor < old.len() {
        out.push(old[cursor].to_string());
        cursor += 1;
    }
    out.join("\n") + "\n"
}

#[test]
fn recorded_diff_is_one_coherent_hunk_for_three_calls() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        replace("f.txt", "bravo", "B"),
        delete("f.txt", "delta"),
        insert("f.txt", "after", "golf", "new"),
    ]);
    run_ok(&mut workspace, &source);
    let diff = &workspace.tx_log[0].diff;
    assert_eq!(
        diff,
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,8 +1,8 @@\n alpha\n-bravo\n+B\n charlie\n-delta\n echo\n foxtrot\n golf\n+new\n hotel\n"
    );
    assert_eq!(apply_diff(WORDS, diff), text(&workspace, "f.txt"));
}

#[test]
fn a_large_pattern_records_one_diff_and_prints_it_with_full_diff() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\nx\n")]);
    let source = one(pattern("f.txt", "x", "y"));
    let (response, events) = workspace.exec(&source, "agent", "five", true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let heads = "OK tx#1 line 1: replace f.txt@v2: 5 matches\n";
    let diff =
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,5 +1,5 @@\n-x\n-x\n-x\n-x\n-x\n+y\n+y\n+y\n+y\n+y\n";
    assert_eq!(response.output, format!("{heads}{diff}"));
    assert_eq!(workspace.tx_log[0].diff, diff);
    let carried = events.iter().find_map(|event| match event {
        Event::TxApplied { tx } => Some(tx.diff.clone()),
        _ => None,
    });
    assert_eq!(carried.as_deref(), Some(diff));
    assert_eq!(workspace.diff(None, Some(1), None).output, diff);
    let (undone, _) = workspace.undo(None, "agent");
    assert_eq!(undone.exit_code, 0);
    assert_eq!(text(&workspace, "f.txt"), "x\nx\nx\nx\nx\n");
}

#[test]
fn recorded_diff_has_one_section_per_file_in_path_order() {
    let (mut workspace, _) = setup(&[("a.txt", "one\ntwo\n"), ("b.txt", "red\nblue\n")]);
    let source = program(&[delete("b.txt", "red"), replace("a.txt", "two", "2")]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        workspace.tx_log[0].diff,
        "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n\
         --- a/b.txt\n+++ b/b.txt\n@@ -1,2 +1 @@\n-red\n blue\n"
    );
}

#[test]
fn exec_diff_keeps_bom_on_line_one_for_git_apply() {
    let (mut workspace, _disk) = setup(&[("f.txt", "\u{FEFF}alpha\nbravo\n")]);
    let source = one(replace("f.txt", "bravo", "BRAVO"));
    let (response, _) = workspace.exec(&source, "agent", "bom", true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_has(&response.output, &[" \u{FEFF}alpha\n-bravo\n+BRAVO\n"]);
}

// Exact replies.

/// The rows of a reply to one refused call: the line of the program with
/// its carets, then \`tail\`.
fn one_error(headline: &str, number: usize, line: &str, label: &str, tail: &[&str]) -> String {
    let gutter = " ".repeat(number.to_string().len());
    let text = line.trim_start();
    let indent = " ".repeat(line.len() - text.len());
    let carets = "^".repeat(text.chars().count());
    let mut rows = vec![
        format!("error: {headline}"),
        format!("{gutter}--> program:{number}"),
        format!("{gutter} |"),
        format!("{number} | {line}"),
        format!("{gutter} | {indent}{carets}{label}"),
    ];
    rows.extend(tail.iter().map(ToString::to_string));
    rows.push(String::new());
    rows.push(SUMMARY_ONE.to_string());
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    reply(&rows)
}

const OLD_LINE: &str = "    old=r\"\"\"";

#[test]
fn an_old_that_is_nowhere_has_this_reply() {
    let output = refusal(FOUR, &one(delete("f.txt", "zulu")));
    let want = one_error(
        "`old` is not in f.txt",
        3,
        OLD_LINE,
        "",
        &["help: copy whole lines from `tx peek`, without the number and the `|`"],
    );
    assert_eq!(output, want);
}

#[test]
fn a_path_that_escapes_the_root_gives_the_whole_reply() {
    let output = refusal(FOUR, &one(delete("../x.txt", "x")));
    let want = one_error(
        "path '../x.txt' escapes workspace root",
        2,
        "    file=\"../x.txt\",",
        "",
        &[
            "note: a path is relative to the workspace root",
            "help: write a path below the workspace root",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn a_file_that_cannot_load_gives_the_whole_reply() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("bin.dat"), vec![0xff, 0xfe, 0x00]);
    let output = assert_rejected(&mut workspace, &one(delete("bin.dat", "x")), 3);
    let want = one_error(
        "file bin.dat cannot be loaded",
        2,
        "    file=\"bin.dat\",",
        "",
        &["note: bin.dat is not valid UTF-8"],
    );
    assert_eq!(output, want);
}

#[test]
fn a_stale_file_gives_the_whole_reply() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    run_ok(&mut workspace, &one(replace("f.txt", "alpha", "A")));
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("f.txt"), b"changed\n".to_vec());
    let response = run(&mut workspace, &one(delete("f.txt", "bravo")));
    assert_eq!(response.exit_code, 4, "{}", response.output);
    let want = one_error(
        "STALE f.txt (modified externally on disk; run `tx reload f.txt`)",
        2,
        "    file=\"f.txt\",",
        "",
        &[],
    );
    assert_eq!(response.output, want);
}

#[test]
fn a_span_conflict_gives_the_headline_the_viewport_and_the_help() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let other = one(replace("f.txt", "bravo", "BRAVO"));
    assert_eq!(workspace.exec(&other, "other", "", false).0.exit_code, 0);
    let source = one(delete_span("f.txt", "alpha", "charlie"));
    let output = assert_conflict(&mut workspace, &source);
    assert!(
        output.starts_with("error: CONFLICT f.txt@v2 (tx#1 other)"),
        "{output}"
    );
    assert_has(
        &output,
        &[
            "since the file loaded at v1; read the lines again before you write them\n",
            " --> program:2\n",
            "2 |     file=\"f.txt\",\n",
            "note: the lines of the file now\nf.txt@v2  1..4 (4/4 lines)\n1|alpha\n2|BRAVO\n3|charlie\n4|delta\n",
            "help: read the file with `tx peek f.txt`, then write the call again\n",
        ],
    );
    assert_eq!(workspace.tx_log.len(), 1);
}

/// A refusal with exit 4. The call stages nothing.
#[track_caller]
fn assert_conflict(workspace: &mut Workspace<MemStore>, source: &str) -> String {
    let before = workspace.tx_log.len();
    let response = run(workspace, source);
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_eq!(workspace.tx_log.len(), before);
    response.output
}

#[test]
fn a_move_names_the_argument_line_of_each_error() {
    let files = [("f.txt", FOUR), ("g.txt", "one\ntwo\n")];
    let cases = [
        (
            move_to("nope.txt", "x", "g.txt", named("at", "top")),
            "file nope.txt does not exist",
            "program:2",
        ),
        (
            move_to("f.txt", "bravo", "nope.txt", named("at", "top")),
            "file nope.txt does not exist",
            "program:6",
        ),
        (
            call(
                "move",
                &[
                    named("file", "f.txt"),
                    block("start", "zulu"),
                    block("end", "bravo"),
                    named("at", "top"),
                ],
            ),
            "`start` is not in f.txt",
            "program:3",
        ),
    ];
    for (bad, headline, line) in cases {
        let (mut workspace, _) = setup(&files);
        let output = assert_rejected(&mut workspace, &one(bad), 3);
        assert_has(&output, &[headline, line]);
    }
}

#[test]
fn an_error_of_a_later_call_names_its_own_line() {
    let source = program(&[delete("f.txt", "alpha"), replace("f.txt", "zulu", "x")]);
    let output = refusal(FOUR, &source);
    assert_has(&output, &["`old` is not in f.txt\n", " --> program:9\n"]);
    let source = program(&[delete("f.txt", "alpha"), delete("nope.txt", "x")]);
    let output = refusal(FOUR, &source);
    let want = one_error(
        "file nope.txt does not exist",
        8,
        "    file=\"nope.txt\",",
        "",
        &["note: a path is relative to the workspace root"],
    );
    assert_eq!(output, want);
    let source = one(insert("f.txt", "after", "zulu", "x"));
    let output = refusal(FOUR, &source);
    assert_has(&output, &["`after` is not in f.txt\n", " --> program:3\n"]);
}

#[test]
fn a_pattern_error_marks_the_argument_it_is_about() {
    let files = [("f.txt", FOUR), ("g.txt", "one\ntwo\n")];
    let cases = [
        (
            one(pattern("f.txt nope.txt", "a", "x")),
            "2 |     files=[\"f.txt\", \"nope.txt\"],\n",
        ),
        (
            one(pattern("f.txt g.txt", "alpha", "x")),
            "2 |     files=[\"f.txt\", \"g.txt\"],\n",
        ),
        (
            one(pattern("f.txt", "(", "x")),
            "3 |     find=r\"\"\"(\"\"\",\n",
        ),
        (
            one(pattern("f.txt", "bravo", "bravo")),
            "3 |     find=r\"\"\"bravo\"\"\",\n",
        ),
        (
            one(pattern("f.txt", "alpha", "$1")),
            "4 |     new=r\"\"\"$1\"\"\",\n",
        ),
        (
            program(&[delete("f.txt", "alpha"), pattern("f.txt g.txt", "one", "x")]),
            "8 |     files=[\"f.txt\", \"g.txt\"],\n",
        ),
    ];
    for (source, marked) in cases {
        let (mut workspace, _) = setup(&files);
        let output = assert_rejected(&mut workspace, &source, 3);
        assert_has(&output, &[marked, "^^^^"]);
    }
}

#[test]
fn a_pattern_with_no_match_says_it_is_a_regular_expression() {
    let output = refusal(FOUR, &one(pattern("f.txt", "zulu", "x")));
    let want = one_error(
        "the pattern has no match in f.txt",
        3,
        "    find=r\"\"\"zulu\"\"\",",
        "",
        &["note: `find` is a regular expression and is case-sensitive"],
    );
    assert_eq!(output, want);
    let output = refusal("xyz\n", &one(pattern("f.txt", "q.z", "x")));
    assert!(!output.contains("literal"), "{output}");
}

#[test]
fn the_literal_repair_counts_every_file_and_then_runs() {
    let (mut workspace, _) = setup(&[("a.txt", "f(x)\n"), ("b.txt", "f(x) f(x)\n")]);
    let output = assert_rejected(&mut workspace, &one(pattern("a.txt b.txt", "f(x)", "y")), 3);
    let want = one_error(
        "the pattern has no match in a.txt, b.txt",
        3,
        "    find=r\"\"\"f(x)\"\"\",",
        " matches nothing as a regular expression",
        &[
            "note: the same characters occur 3 times as literal text",
            "help: for literal text write",
            "    find=r\"\"\"f\\(x\\)\"\"\",",
        ],
    );
    assert_eq!(output, want);
    run_ok(&mut workspace, &one(pattern("a.txt b.txt", r"f\(x\)", "y")));
    assert_eq!(text(&workspace, "b.txt"), "y y\n");
}

#[test]
fn an_invalid_pattern_after_another_call_has_this_reply() {
    let source = program(&[delete("f.txt", "alpha"), pattern("f.txt", "(bravo", "x")]);
    let output = refusal(FOUR, &source);
    let want = one_error(
        "the pattern is not a valid regular expression",
        9,
        "    find=r\"\"\"(bravo\"\"\",",
        " unclosed group",
        &[
            "help: for literal text write",
            "    find=r\"\"\"\\(bravo\"\"\",",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn a_pattern_that_changes_nothing_has_this_reply() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nbar\n"), ("g.txt", "foo\n")]);
    let output = assert_rejected(
        &mut workspace,
        &one(pattern("f.txt g.txt", "foo", "foo")),
        3,
    );
    let want = one_error(
        "replace changes nothing in f.txt, g.txt",
        3,
        "    find=r\"\"\"foo\"\"\",",
        "",
        &[
            "note: every match is replaced by the same text",
            "help: write a `new` that differs from the match, or remove this call",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn a_file_with_no_match_has_this_reply() {
    let (mut workspace, _) = setup(&[("a.txt", "x\n"), ("b.txt", "q\n"), ("c.txt", "x\n")]);
    let output = assert_rejected(
        &mut workspace,
        &one(pattern("a.txt b.txt c.txt", "x", "y")),
        3,
    );
    let want = one_error(
        "the pattern has no match in b.txt",
        2,
        "    files=[\"a.txt\", \"b.txt\", \"c.txt\"],",
        "",
        &[
            "note: the pattern has matches in a.txt 1, c.txt 1",
            "help: remove this path from `files`, or change the pattern",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn an_undefined_group_has_this_reply_and_changes_no_version() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
    let output = assert_rejected(&mut workspace, &one(pattern("f.txt", "(foo)", "$2_bar")), 3);
    let want = one_error(
        "the replacement uses a group that the pattern does not define",
        4,
        "    new=r\"\"\"$2_bar\"\"\",",
        " no group `$2_bar`",
        &["help: define the group in the pattern, or write `$$` for a literal dollar sign"],
    );
    assert_eq!(output, want);
    assert_eq!(workspace.buffers[Path::new("f.txt")].version, 1);
    for new in ["cost $5", "${1}_$2"] {
        let output = refusal("foo\n", &one(pattern("f.txt", "(foo)", new)));
        assert_has(&output, &["error: the replacement uses a group"]);
    }
}

#[test]
fn two_inserts_at_one_place_have_this_reply() {
    let source = program(&[
        insert("f.txt", "after", "bravo", "x"),
        insert("f.txt", "before", "charlie", "y"),
    ]);
    let output = refusal(WORDS, &source);
    let want = one_error(
        "insert and insert add lines at the same place, f.txt before line 3",
        10,
        "insert(",
        " this call",
        &[
            "note: the other call is the insert at program line 1",
            "help: write one call for that place, or change the place of one call",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn an_insert_inside_a_deleted_span_has_this_reply() {
    let source = program(&[
        delete_span("f.txt", "bravo", "delta"),
        insert("f.txt", "after", "charlie", "x"),
    ]);
    let output = refusal(WORDS, &source);
    let want = one_error(
        "the place of insert before line 4 of f.txt is inside lines 2..4 of delete",
        10,
        "insert(",
        " this call",
        &[
            "note: the other call is the delete at program line 1",
            "help: write one call for these lines, or change the place or the target",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn a_pattern_and_a_replace_on_one_line_are_refused() {
    let source = program(&[
        replace("f.txt", "bravo", "x"),
        pattern("f.txt", "bravo", "y"),
    ]);
    let output = refusal(WORDS, &source);
    let want = one_error(
        "replace and replace change the same line, f.txt:2",
        10,
        "replace(",
        " this call",
        &[
            "note: the other call is the replace at program line 1",
            "help: write one call for that line, or change the target of one call",
        ],
    );
    assert_eq!(output, want);
}

#[test]
fn several_failing_calls_give_the_blocks_in_program_order() {
    let source = program(&[
        replace("f.txt", "zulu", "x"),
        pattern("f.txt", "(", "x"),
        delete("f.txt", "alpha"),
        delete("f.txt", "yankee"),
    ]);
    let output = refusal(FOUR, &source);
    let places: Vec<usize> = [
        " --> program:3\n",
        "  --> program:12\n",
        "  --> program:23\n",
    ]
    .iter()
    .map(|place| {
        output
            .find(place)
            .unwrap_or_else(|| panic!("{place}: {output}"))
    })
    .collect();
    assert!(places.is_sorted(), "{output}");
    assert!(output.ends_with("\n\nerror: program rejected with 3 errors; nothing staged\n"));
}

#[test]
fn the_exit_code_is_the_code_of_the_first_failure() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let other = one(replace("f.txt", "bravo", "BRAVO"));
    assert_eq!(workspace.exec(&other, "other", "", false).0.exit_code, 0);
    let conflict = delete_span("f.txt", "alpha", "charlie");
    let missing = delete("f.txt", "zulu");
    assert_conflict(
        &mut workspace,
        &program(&[conflict.clone(), missing.clone()]),
    );
    let response = run(&mut workspace, &program(&[missing, conflict]));
    assert_eq!(response.exit_code, 3, "{}", response.output);
}

#[test]
fn a_rejection_is_recorded_once_with_the_first_path() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let source = program(&[delete("f.txt", "zulu"), delete("g.txt", "zulu")]);
    let (response, events) = workspace.exec(&source, "agent", "two", false);
    assert_eq!(response.exit_code, 3);
    let mut conflicts = Vec::new();
    for event in &events {
        if let Event::Conflict { path, reason, .. } = event {
            conflicts.push((path.as_str(), reason.as_str()));
        }
    }
    assert_eq!(conflicts, [("f.txt", response.output.trim_end())]);
    assert!(conflicts[0].1.contains("g.txt"), "{}", response.output);
}

// The last line of a span.

const FUNC: &str = "def f():\n    a = 1\n    b = 2\n    return a + b\n\nx = 1\ny = 2\n";

/// Alice reads \`content\`, bob runs \`bob\`, then alice replaces the span.
fn span_after_bob(content: &str, bob: String, start: &str, end: &str) -> (Response, String) {
    let (mut workspace, _) = setup(&[("f.rs", content)]);
    peek_all(&mut workspace, "alice");
    let (staged, _) = workspace.exec(&one(bob), "bob", "change", false);
    assert_eq!(staged.exit_code, 0, "{}", staged.output);
    let response = alice(&mut workspace, replace_span("f.rs", start, end, "new"));
    (response, text(&workspace, "f.rs"))
}

#[test]
fn a_span_whose_last_line_is_deleted_is_not_found() {
    let bob = delete("f.rs", "    return a + b");
    let (response, now) = span_after_bob(FUNC, bob, "def f():", "    return a + b");
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_has(&response.output, &["`end` is not in f.rs"]);
    assert!(!now.contains("new"), "{now}");
}

#[test]
fn a_deleted_last_line_with_a_later_copy_is_a_conflict() {
    let code = "fn a() {\n    x;\n}\nfn b() {\n}\n";
    let bob = delete_span("f.rs", "    x;", "}");
    let (mut workspace, _) = setup(&[("f.rs", code)]);
    peek_all(&mut workspace, "alice");
    assert_eq!(
        workspace.exec(&one(bob), "bob", "cut", false).0.exit_code,
        0
    );
    let response = alice(&mut workspace, replace_span("f.rs", "fn a() {", "}", "new"));
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_has(&response.output, &["(tx#1 bob)"]);
    assert_eq!(text(&workspace, "f.rs"), "fn a() {\nfn b() {\n}\n");
}

#[test]
fn a_change_directly_below_a_span_does_not_refuse_it() {
    for bob in [delete("f.rs", ""), replace("f.rs", "", "// note")] {
        let (response, now) = span_after_bob(FUNC, bob, "def f():", "    return a + b");
        assert_eq!(response.exit_code, 0, "{}", response.output);
        assert!(now.starts_with("new\n"), "{now}");
    }
}

// Order of calls and edges.

#[test]
fn replace_delete_and_insert_give_one_result_in_every_order() {
    let calls = [
        replace("f.txt", "bravo", "BRAVO"),
        delete("f.txt", "delta"),
        insert("f.txt", "after", "golf", "new"),
    ];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        let ordered = order.map(|index| calls[index].clone());
        run_ok(&mut workspace, &program(&ordered));
        let want = "alpha\nBRAVO\ncharlie\necho\nfoxtrot\ngolf\nnew\nhotel\n";
        assert_eq!(text(&workspace, "f.txt"), want, "order {order:?}");
    }
}

#[test]
fn inserts_next_to_a_replaced_line_are_valid_in_every_order() {
    let calls = [
        replace("f.txt", "charlie", "CHARLIE"),
        insert("f.txt", "before", "charlie", "pre"),
        insert("f.txt", "after", "charlie", "post"),
    ];
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        let ordered = order.map(|index| calls[index].clone());
        run_ok(&mut workspace, &program(&ordered));
        let want = "alpha\nbravo\npre\nCHARLIE\npost\ndelta\necho\nfoxtrot\ngolf\nhotel\n";
        assert_eq!(text(&workspace, "f.txt"), want, "order {order:?}");
    }
}

#[test]
fn inserts_at_the_edges_next_to_replaced_edge_lines_are_valid() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        replace("f.txt", "alpha", "ALPHA"),
        replace("f.txt", "hotel", "HOTEL"),
        insert("f.txt", "before", "alpha", "top"),
        insert("f.txt", "after", "hotel", "bottom"),
    ]);
    run_ok(&mut workspace, &source);
    let want = "top\nALPHA\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nHOTEL\nbottom\n";
    assert_eq!(text(&workspace, "f.txt"), want);
}

#[test]
fn an_empty_file_takes_one_insert_at_each_edge() {
    for edge in ["top", "bottom"] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        run_ok(&mut workspace, &one(insert_at("f.txt", edge, "a\nb")));
        assert_eq!(text(&workspace, "f.txt"), "a\nb\n", "{edge}");
    }
}

#[test]
fn an_empty_new_is_one_empty_line_or_an_empty_replacement() {
    let (mut workspace, _) = setup(&[("f.txt", "ax\nb\n")]);
    let source = program(&[insert("f.txt", "after", "b", ""), pattern("f.txt", "x", "")]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "a\nb\n\n");
}

// Text is staged as written.

/// Content, place, new lines, the file afterwards.
type InsertCase = (
    &'static str,
    (&'static str, &'static str),
    &'static str,
    &'static str,
);

const INSERT_CASES: &[InsertCase] = &[
    (
        "func f() {\n\tv := 1\n\tu := `\n  -a\n`\n}\n",
        ("after", "  -a"),
        "    -b",
        "func f() {\n\tv := 1\n\tu := `\n  -a\n    -b\n`\n}\n",
    ),
    (
        "f() {\n    b()\n}\n",
        ("before", "    b()"),
        "    a()",
        "f() {\n    a()\n    b()\n}\n",
    ),
    (
        "def f():\n    pass\n",
        ("after", "def f():"),
        "    x = 1",
        "def f():\n    x = 1\n    pass\n",
    ),
    (
        "f() {\n    b()\n}\n",
        ("before", "    b()"),
        "  a()",
        "f() {\n  a()\n    b()\n}\n",
    ),
    ("    a\n    b\n", ("at", "top"), "x", "x\n    a\n    b\n"),
    ("    a\n    b\n", ("at", "bottom"), "x", "    a\n    b\nx\n"),
    ("a()\nb()\n", ("before", "b()"), "x()", "a()\nx()\nb()\n"),
    (
        "func f() {\n\ta()\n}\n",
        ("after", "\ta()"),
        "\tb()",
        "func f() {\n\ta()\n\tb()\n}\n",
    ),
    (
        "func f() {\n\ta()\n}\n",
        ("before", "\ta()"),
        "\tif x {\n\t\tb()\n\t}",
        "func f() {\n\tif x {\n\t\tb()\n\t}\n\ta()\n}\n",
    ),
    (
        "func f() {\n}\n",
        ("after", "func f() {"),
        "\tb()",
        "func f() {\n\tb()\n}\n",
    ),
    (
        "a\n    b\n",
        ("before", "    b"),
        "  \tc",
        "a\n  \tc\n    b\n",
    ),
    (
        "fn f() {\n    a();\n}\n",
        ("after", "fn f() {"),
        "  b();",
        "fn f() {\n  b();\n    a();\n}\n",
    ),
    (
        "a:\n  b: 1\n  c: 2\n",
        ("after", "  b: 1"),
        "    d: 3",
        "a:\n  b: 1\n    d: 3\n  c: 2\n",
    ),
    (
        "fn f() {\n    a();\n}\n",
        ("after", "    a();"),
        "      b();\nc();",
        "fn f() {\n    a();\n      b();\nc();\n}\n",
    ),
    (
        "tasks:\n    - name: start\n",
        ("after", "    - name: start"),
        "      become: true",
        "tasks:\n    - name: start\n      become: true\n",
    ),
    (
        "tasks:\n    - name: start\n      command: >\n        echo one\n",
        ("after", "      command: >"),
        "        echo two",
        "tasks:\n    - name: start\n      command: >\n        echo two\n        echo one\n",
    ),
];

#[test]
fn an_insert_stages_its_lines_as_written() {
    for &(content, (side, anchor), new, want) in INSERT_CASES {
        let (mut workspace, _) = setup(&[("f.txt", content)]);
        let call = if side == "at" {
            insert_at("f.txt", anchor, new)
        } else {
            insert("f.txt", side, anchor, new)
        };
        let response = run_ok(&mut workspace, &one(call));
        assert!(!response.output.contains("note:"), "{}", response.output);
        assert_eq!(text(&workspace, "f.txt"), want, "{new:?}");
    }
}

#[test]
fn a_replace_and_a_move_keep_the_indent_as_written() {
    let (mut workspace, _) = setup(&[("f.rs", "fn main() {\n    let x = 1;\n}\n")]);
    let source = one(replace(
        "f.rs",
        "    let x = 1;",
        "    let y = 2;\n    let z = 3;",
    ));
    let response = run_ok(&mut workspace, &source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    let want = "fn main() {\n    let y = 2;\n    let z = 3;\n}\n";
    assert_eq!(text(&workspace, "f.rs"), want);

    let (mut workspace, _) = setup(&[("f.txt", "top\nf() {\n    b()\n}\n")]);
    let source = one(move_in("f.txt", "top", block("before", "    b()")));
    let response = run_ok(&mut workspace, &source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(text(&workspace, "f.txt"), "f() {\ntop\n    b()\n}\n");
}

// More of pattern replace and reports.

#[test]
fn pattern_over_several_files_keeps_to_word_boundaries() {
    let (mut workspace, _) = setup(&[
        ("normalize.py", "def normalize_slug(s):\n    return s\n"),
        (
            "catalog.py",
            "x = normalize_slug(a)\ny = normalize_slug(b) + normalize_slug(c)\n",
        ),
        (
            "routes.py",
            "normalize_slug_extra = 1\nz = normalize_slug(d)\n",
        ),
    ]);
    let source = one(pattern(
        "normalize.py catalog.py routes.py",
        r"\bnormalize_slug\b",
        "canonicalize_slug",
    ));
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "catalog.py"),
        "x = canonicalize_slug(a)\ny = canonicalize_slug(b) + canonicalize_slug(c)\n"
    );
    assert_eq!(
        text(&workspace, "routes.py"),
        "normalize_slug_extra = 1\nz = canonicalize_slug(d)\n"
    );
}

#[test]
fn a_group_is_replaced_for_each_match_on_a_line() {
    let (mut workspace, _) = setup(&[("f.txt", "x1 x2\nfoo\nx3\n")]);
    run_ok(&mut workspace, &one(pattern("f.txt", r"x(\d)", "y$1")));
    assert_eq!(text(&workspace, "f.txt"), "y1 y2\nfoo\ny3\n");
}

#[test]
fn a_run_of_changed_lines_is_one_edit() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\nx\n")]);
    run_ok(&mut workspace, &one(pattern("f.txt", "x", "y")));
    let buffer = &workspace.buffers[Path::new("f.txt")];
    assert_eq!(buffer.version, 2);
    assert_eq!(buffer.history.len(), 1);
}

#[test]
fn report_for_delete_in_the_middle() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let response = run_ok(&mut workspace, &one(delete("f.txt", "delta")));
    assert_eq!(
        response.output,
        "OK tx#1 line 1: delete f.txt@v2 at 4 (-1)\n3|charlie\n4|echo\n"
    );
}

// The help of an ambiguous quote leads to the edit that the writer wants.

/// The text of `f.txt` after `first` is refused with `help` and `second` runs.
#[track_caller]
fn follow_help(content: &str, first: String, help: &str, second: String) -> String {
    let (mut workspace, _) = setup(&[("f.txt", content)]);
    let output = assert_rejected(&mut workspace, &one(first), 3);
    assert_has(&output, &[help]);
    run_ok(&mut workspace, &one(second));
    text(&workspace, "f.txt")
}

#[test]
fn the_help_of_an_ambiguous_old_fits_its_verb() {
    let result = follow_help(
        "one\ntwo\none\n",
        replace("f.txt", "one", "uno"),
        "help: add the lines above or below to `old`, so that it is in one place, and write them in `new` too\n",
        replace("f.txt", "two\none", "two\nuno"),
    );
    assert_eq!(result, "one\ntwo\nuno\n");
    let result = follow_help(
        "one\ntwo\none\n",
        delete("f.txt", "one"),
        "help: use `replace`: quote a neighbour line in `old` too, and keep that line in `new`\n",
        replace("f.txt", "two\none", "two"),
    );
    assert_eq!(result, "one\ntwo\n");
    let result = follow_help(
        "a\nx\nb\nx\n",
        move_in("f.txt", "x", named("at", "top")),
        "help: the lines that you add to `old` move too, so add only lines that belong to the move\n",
        move_in("f.txt", "b\nx", named("at", "top")),
    );
    assert_eq!(result, "b\nx\na\nx\n");
}

#[test]
fn the_help_of_an_ambiguous_anchor_names_the_side_that_keeps_the_place() {
    let below = "help: add the lines below to `before`, or write `after` with the lines above that place, so that it is in one place\n";
    let result = follow_help(
        "x\na\nx\nb\n",
        insert("f.txt", "before", "x", "y"),
        below,
        insert("f.txt", "before", "x\nb", "y"),
    );
    assert_eq!(result, "x\na\ny\nx\nb\n");
    let result = follow_help(
        "x\na\nx\nb\n",
        insert("f.txt", "before", "x", "y"),
        below,
        insert("f.txt", "after", "a", "y"),
    );
    assert_eq!(result, "x\na\ny\nx\nb\n");
    let above = "help: add the lines above to `after`, or write `before` with the lines below that place, so that it is in one place\n";
    let result = follow_help(
        "a\nx\nb\nx\n",
        insert("f.txt", "after", "x", "y"),
        above,
        insert("f.txt", "after", "b\nx", "y"),
    );
    assert_eq!(result, "a\nx\nb\nx\ny\n");
    let result = follow_help(
        "a\nx\nb\nx\n",
        insert("f.txt", "after", "x", "y"),
        above,
        insert("f.txt", "before", "b", "y"),
    );
    assert_eq!(result, "a\nx\ny\nb\nx\n");
    let start = "help: quote the whole block in `old`, or add to `start` only lines that are above the `end` lines\n";
    let result = follow_help(
        "x\na\nx\nb\nz\n",
        delete_span("f.txt", "x", "z"),
        start,
        delete_span("f.txt", "x\nb", "z"),
    );
    assert_eq!(result, "x\na\n");
    // Lines added below `start` would pass the `}` of the first block.
    let result = follow_help(
        "{\n x\n}\nO\n{\n x\n}\nP\nQ\n}\n",
        delete_span("f.txt", "{", "}"),
        start,
        replace("f.txt", "{\n x\n}\nO", "O"),
    );
    assert_eq!(result, "O\n{\n x\n}\nP\nQ\n}\n");
}

#[test]
fn two_calls_on_one_program_line_report_only_their_own_edits() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let first = delete("f.txt", "alpha");
    let second = delete("f.txt", "charlie");
    let source = program(&[format!("{} {second}", first.trim_end())]);
    let response = run_ok(&mut workspace, &source);
    assert_eq!(
        response.output.matches("OK tx#1").count(),
        2,
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "f.txt"), "bravo\ndelta\n");
}

#[test]
fn two_calls_on_one_program_line_collide_as_two_calls() {
    let first = delete("f.txt", "alpha\nbravo");
    let second = insert("f.txt", "after", "alpha", "y");
    let source = program(&[format!("{} {second}", first.trim_end())]);
    let output = refusal(FOUR, &source);
    assert_has(&output, &["is inside lines 1..2 of delete"]);
}

#[test]
fn a_hidden_control_character_is_named_and_pattern_can_edit_the_line() {
    let (mut workspace, _) = setup(&[("f.txt", "class A:\n\x0cclass B:\n")]);
    let output = assert_rejected(&mut workspace, &one(delete("f.txt", "class B:")), 3);
    assert_has(
        &output,
        &[
            "note: line 2 holds a control character that `old` cannot show\n",
            "help: quote other lines that do not hold that character, or replace the text with `file` and `find`\n",
        ],
    );
    run_ok(&mut workspace, &one(pattern("f.txt", "class B", "class C")));
    assert_eq!(text(&workspace, "f.txt"), "class A:\n\x0cclass C:\n");
}

#[test]
fn only_the_first_quoted_lines_are_compared_for_a_near_match() {
    let content = "x\n".repeat(150);
    let old = format!("{}zulu", "x\n".repeat(120));
    let output = refusal(&content, &one(delete("f.txt", &old)));
    assert_has(
        &output,
        &["close to lines 1..121, but line 121 is different\n"],
    );
    assert!(!output.contains("other spaces"), "{output}");
    // The first 100 lines alone would give a reason that is not true.
    let old = format!("{}zulu", "x\n".repeat(110));
    let output = refusal(&"  x\n".repeat(120), &one(delete("f.txt", &old)));
    assert!(!output.contains("other spaces"), "{output}");
    let content = format!("\x0cx\n{}", "x\n".repeat(120));
    let output = refusal(&content, &one(delete("f.txt", &old)));
    assert!(!output.contains("control character"), "{output}");
}

#[test]
fn a_long_file_line_is_cut_in_an_error() {
    let content = format!("head {}\n", "y".repeat(500));
    let output = refusal(&content, &one(delete("f.txt", "head")));
    let cut = format!("head {} [cut]\n", "y".repeat(195));
    assert_has(&output, &["help: a line is cut here; ", &cut]);
    // Two lines that differ only after the cut.
    let long = "é".repeat(300);
    let content = format!("k\n{long}1\n");
    let output = refusal(&content, &one(delete("f.txt", &format!("k\n{long}2"))));
    let near = "é".repeat(20);
    let pair = format!("  file: [cut] {near}1\n  old: [cut] {near}2\n");
    assert_has(&output, &[&pair]);
}
