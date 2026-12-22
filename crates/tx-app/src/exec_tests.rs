use super::*;
use crate::store::FileStore;
use crate::test_support::{Disk, MemStore, assert_nothing_staged, run, setup, text};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

const WORDS: &str = "alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n";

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

fn replace_line(word: &str, with: &str) -> String {
    format!(
        "replace\n  file\n    | f.txt\n  target\n    | line\n  where\n    | {word}\n  with\n    | {with}\nend\n"
    )
}

fn delete_line(word: &str) -> String {
    format!(
        "delete\n  file\n    | f.txt\n  target\n    | line\n{}end\n",
        field("where", word)
    )
}

fn insert_line(side: &str, word: &str, with: &str) -> String {
    format!(
        "insert\n  file\n    | f.txt\n  place\n    | {side} line\n  where\n    | {word}\n  with\n    | {with}\nend\n"
    )
}

/// Statements in the pipe notation, each ending with `end\n`: one program
/// holds one `end`, after the last statement.
fn refs(parts: &[String]) -> Vec<&str> {
    parts.iter().map(String::as_str).collect()
}

fn program(parts: &[&str]) -> String {
    let bodies: Vec<&str> = parts
        .iter()
        .map(|part| part.strip_suffix("end\n").unwrap_or(part))
        .collect();
    format!("{}end\n", bodies.join("\n"))
}

/// One field of one text line.
fn field(name: &str, value: &str) -> String {
    format!("  {name}\n    | {value}\n")
}

/// The `file` field of paths that a space separates.
fn files_field(files: &str) -> String {
    let paths: Vec<&str> = files.split(' ').collect();
    format!("  file\n    | {}\n", paths.join("\n    | "))
}

fn sub_all(files: &str, find: &str, with: &str, expect: usize) -> String {
    format!(
        "sub\n{}  target\n    | all lines\n{}{}  expect\n    | {expect}\nend\n",
        files_field(files),
        field("find", find),
        field("with", with),
    )
}

#[test]
fn exec_records_program_source_as_script() {
    let (mut workspace, _disk) = setup(&[("f.txt", WORDS)]);
    let source = replace_line("alpha", "ALPHA");
    run_ok(&mut workspace, &source);
    assert_eq!(workspace.tx_log[0].script, source);
    assert_eq!(workspace.tx_log[0].summary().script, source);
}

#[test]
fn rejected_program_records_no_script() {
    let (mut workspace, _disk) = setup(&[("f.txt", WORDS)]);
    assert_rejected(&mut workspace, &replace_line("no such word", "x"), 3);
    assert!(workspace.tx_log.is_empty());
}

#[test]
fn replace_stages_exactly_and_leaves_disk_alone() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    let response = run_ok(&mut workspace, &replace_line("charlie", "one\\two"));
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
fn delete_insert_stage_exactly() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    run_ok(&mut workspace, &delete_line("delta"));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nbravo\ncharlie\necho\nfoxtrot\ngolf\nhotel\n"
    );
    run_ok(&mut workspace, &insert_line("after", "alpha", "  two"));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\n  two\nbravo\ncharlie\necho\nfoxtrot\ngolf\nhotel\n"
    );
    run_ok(&mut workspace, &insert_line("before", "hotel", "x"));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\n  two\nbravo\ncharlie\necho\nfoxtrot\ngolf\nx\nhotel\n"
    );
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], WORDS.as_bytes());
}

const PIPELINE: &str = "from parsers import parse_csv\nimport os\n\ndef run(path):\n    rows = parse_csv(path)\n    return rows\n\ndef parse_kv_pairs(text):\n    pairs = {}\n    for part in text.split(\",\"):\n        key, value = part.split(\"=\")\n        pairs[key] = value\n    return pairs\n\ndef main():\n    run(\"x\")\n";
const PARSERS: &str = "import csv\n\ndef parse_csv(path):\n    return []\n";

#[test]
fn notation_move_and_import_example() {
    let (mut workspace, disk) = setup(&[("pipeline.py", PIPELINE), ("parsers.py", PARSERS)]);
    let source = "move\n  file\n    | pipeline.py\n  target\n    | block indent\n  where\n    | def parse_kv_pairs(\n  to\n    | parsers.py\n  place\n    | after last line\n\nsub\n  file\n    | pipeline.py\n  target\n    | all lines\n  find\n    | ^(from parsers import .*)$\n  with\n    | $1, parse_kv_pairs\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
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

const PRICING: &str = "def total(subtotal, discount_pct, tax_rate):\n    taxed = 1\n    discounted = 2\n    return discounted\n\ndef other():\n    pass\n";

#[test]
fn notation_replace_lines_example() {
    let (mut workspace, _) = setup(&[("pricing.py", PRICING)]);
    let source = "replace\n  file\n    | pricing.py@v1\n  target\n    | lines 2..4\n  first\n    | taxed =\n  last\n    | return discounted\n  with\n    |     clamped = min(discount_pct, 100.0)\n    |     return round(clamped, 2)\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "pricing.py"),
        "def total(subtotal, discount_pct, tax_rate):\n    clamped = min(discount_pct, 100.0)\n    return round(clamped, 2)\n\ndef other():\n    pass\n"
    );
}

#[test]
fn notation_delete_block_and_insert_after_line_examples() {
    let legacy =
        "def keep():\n    pass\n\ndef _old_helper(x):\n    return x\n\ndef tail():\n    pass\n";
    let (mut workspace, _) = setup(&[("legacy.py", legacy), ("parsers.py", PARSERS)]);
    let source = "delete\n  file\n    | legacy.py\n  target\n    | block indent\n  where\n    | def _old_helper(\n\ninsert\n  file\n    | parsers.py\n  place\n    | after line\n  where\n    | import csv\n  with\n    | import json\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "legacy.py"),
        "def keep():\n    pass\n\n\ndef tail():\n    pass\n"
    );
    assert_eq!(
        text(&workspace, "parsers.py"),
        "import csv\nimport json\n\ndef parse_csv(path):\n    return []\n"
    );
}

#[test]
fn notation_sub_examples() {
    let normalize = "def normalize_slug(s):\n    return s\n";
    let catalog = "x = normalize_slug(a)\ny = normalize_slug(b) + normalize_slug(c)\n";
    let routes = "normalize_slug_extra = 1\nz = normalize_slug(d)\n";
    let client = "def fetch_user(id):\n    return get(id, timeout=5)\n\ndef other():\n    return get(1, timeout=5)\n";
    let (mut workspace, _) = setup(&[
        ("normalize.py", normalize),
        ("catalog.py", catalog),
        ("routes.py", routes),
        ("client.py", client),
    ]);
    let source = program(&[
        &sub_all(
            "normalize.py catalog.py routes.py",
            "\\bnormalize_slug\\b",
            "canonicalize_slug",
            5,
        ),
        "sub\n  file\n    | client.py\n  target\n    | block indent\n  where\n    | def fetch_user(\n  find\n    | timeout=5\n  with\n    | timeout=15\n  expect\n    | 1\nend\n",
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "normalize.py"),
        "def canonicalize_slug(s):\n    return s\n"
    );
    assert_eq!(
        text(&workspace, "catalog.py"),
        "x = canonicalize_slug(a)\ny = canonicalize_slug(b) + canonicalize_slug(c)\n"
    );
    assert_eq!(
        text(&workspace, "routes.py"),
        "normalize_slug_extra = 1\nz = canonicalize_slug(d)\n"
    );
    assert_eq!(
        text(&workspace, "client.py"),
        "def fetch_user(id):\n    return get(id, timeout=15)\n\ndef other():\n    return get(1, timeout=5)\n"
    );
}

const EXPECTED_THREE: &str = "alpha\nBRAVO\ncharlie\necho\nfoxtrot\ngolf\nnew\nhotel\n";

#[test]
fn three_statements_give_one_result_in_every_order() {
    let parts = [
        replace_line("bravo", "BRAVO"),
        delete_line("delta"),
        insert_line("after", "golf", "new"),
    ];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        let ordered: Vec<&str> = order.iter().map(|index| parts[*index].as_str()).collect();
        run_ok(&mut workspace, &program(&ordered));
        assert_eq!(text(&workspace, "f.txt"), EXPECTED_THREE, "order {order:?}");
    }
}

#[test]
fn insert_adjacent_to_replaced_range_is_valid_in_every_order() {
    let parts = [
        replace_line("charlie", "CHARLIE"),
        insert_line("before", "charlie", "pre"),
        insert_line("after", "charlie", "post"),
    ];
    let expected = "alpha\nbravo\npre\nCHARLIE\npost\ndelta\necho\nfoxtrot\ngolf\nhotel\n";
    let orders = [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]];
    for order in orders {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        let ordered: Vec<&str> = order.iter().map(|index| parts[*index].as_str()).collect();
        run_ok(&mut workspace, &program(&ordered));
        assert_eq!(text(&workspace, "f.txt"), expected, "order {order:?}");
    }
}

/// Best of three runs of a program that inserts above line 1 and has a
/// `sub` that changes each of `pairs` separate lines.
fn run_top_insert_with_sub(pairs: usize) -> std::time::Duration {
    let body = "word\nother\n".repeat(pairs);
    let source = program(&[
        &insert_line("before", "first", "top"),
        &sub_all("f.txt", "word", "changed", pairs),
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
fn top_insert_with_a_large_sub_takes_linear_time() {
    let small = run_top_insert_with_sub(2000);
    let large = run_top_insert_with_sub(16000);
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(ratio < 12.0, "8x the lines took {ratio:.1}x the time");
}

#[test]
fn inserts_at_file_edges_next_to_edited_edge_lines() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &replace_line("alpha", "ALPHA"),
        &replace_line("hotel", "HOTEL"),
        &insert_line("before", "alpha", "top"),
        &insert_line("after", "hotel", "bottom"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nALPHA\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nHOTEL\nbottom\n"
    );
}

#[test]
fn adjacent_ranges_and_inserts_between_them_are_valid() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &replace_line("bravo", "BRAVO"),
        &delete_line("charlie"),
        &replace_line("delta", "DELTA"),
        &insert_line("after", "charlie", "between"),
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nBRAVO\nbetween\nDELTA\necho\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn overlap_same_line_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[&replace_line("bravo", "x"), &delete_line("bravo")]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: delete and replace change the same line, f.txt:2",
            "  --> program:11",
            "   |",
            "11 | delete",
            "   | ^^^^^^ this statement",
            "note: the other statement is the replace at program line 1",
            "help: write one statement for that line, or change the target of one statement",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn overlap_two_inserts_at_same_gap_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &insert_line("after", "bravo", "x"),
        &insert_line("before", "charlie", "y"),
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: insert and insert add lines at the same place, f.txt before line 3",
            "  --> program:11",
            "   |",
            "11 | insert",
            "   | ^^^^^^ this statement",
            "note: the other statement is the insert at program line 1",
            "help: write one statement for that place, or change the place of one statement",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn overlap_insert_inside_deleted_range_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let ranged = "delete\n  file\n    | f.txt\n  target\n    | lines 2..4\n  first\n    | bravo\n  last\n    | delta\nend\n";
    let source = program(&[ranged, &insert_line("after", "charlie", "x")]);
    let output = assert_rejected(
        &mut workspace,
        &source.replace(
            "| f.txt\n  target\n    | lines",
            "| f.txt@v1\n  target\n    | lines",
        ),
        3,
    );
    assert_eq!(
        output,
        reply(&[
            "error: the place of insert before line 4 of f.txt is inside lines 2..4 of delete",
            "  --> program:11",
            "   |",
            "11 | insert",
            "   | ^^^^^^ this statement",
            "note: the other statement is the delete at program line 1",
            "help: write one statement for these lines, or change the place or the target",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn overlap_move_into_its_own_source_is_rejected() {
    let code = "def run():\n    a = 1\n    b = 2\nafter\n";
    let (mut workspace, _) = setup(&[("f.txt", code)]);
    let source = "move\n  file\n    | f.txt\n  target\n    | block indent\n  where\n    | def run(\n  to\n    | f.txt\n  place\n    | after line\n  where\n    | a = 1\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: move destination in f.txt before line 3 is inside its own source lines 1..3",
            " --> program:1",
            "  |",
            "1 | move",
            "  | ^^^^ this statement",
            "help: write a destination outside the lines that the statement moves",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn move_to_the_edge_of_its_own_source_is_valid() {
    let code = "def run():\n    a = 1\nafter\n";
    let (mut workspace, _) = setup(&[("f.txt", code)]);
    let source = "move\n  file\n    | f.txt\n  target\n    | block indent\n  where\n    | def run(\n  to\n    | f.txt\n  place\n    | before line\n  where\n    | def run(\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), code);
}

#[test]
fn rejection_emits_conflict_event() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let (response, events) = workspace.exec(&replace_line("nothing", "x"), "agent", "x", false);
    assert_eq!(response.exit_code, 3);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Conflict { path, .. } if path == "f.txt"))
    );
}

#[test]
fn where_with_zero_lines_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let output = assert_rejected(&mut workspace, &replace_line("nothing", "x"), 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `nothing` locates no line of f.txt@v1",
            " --> program:7",
            "  |",
            "7 |     | nothing",
            "  |       ^^^^^^^ no line contains this text",
            "note: the text is literal and case-sensitive",
            "help: write text that one line of the file contains",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn where_with_two_lines_lists_both_numbers() {
    let (mut workspace, _) = setup(&[("f.txt", "one a\ntwo\nthree a\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("a"), 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `a` locates 2 lines of f.txt@v1",
            " --> program:7",
            "  |",
            "7 |     | a",
            "  |       ^ must locate exactly 1 line",
            "note: the lines that contain it",
            "1|one a",
            "3|three a",
            "help: write text that only one of these lines contains",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn where_list_is_capped() {
    let many = "x\n".repeat(13);
    let (mut workspace, _) = setup(&[("f.txt", &many)]);
    let output = assert_rejected(&mut workspace, &delete_line("x"), 3);
    assert!(output.starts_with("error: `where` text `x` locates 13 lines of f.txt@v1\n"));
    let tail = format!(
        "9|x\n10|x\n... and 3 more\nhelp: write text that only one of these lines contains\n\n{SUMMARY_ONE}\n"
    );
    assert!(output.ends_with(&tail), "{output}");
    assert!(!output.contains("11|x"), "{output}");
}

#[test]
fn where_takes_the_one_line_with_exactly_the_text() {
    let (mut workspace, _) = setup(&[("f.txt", "## Debugging\nbody\n### Debugging with Delve\n")]);
    let response = run_ok(&mut workspace, &delete_line("## Debugging"));
    assert_eq!(
        text(&workspace, "f.txt"),
        "body\n### Debugging with Delve\n"
    );
    assert!(
        response
            .output
            .contains("note: tx took line 1 for `where` text `## Debugging`"),
        "{}",
        response.output
    );
}

#[test]
fn where_ignores_the_indent_of_the_line_it_takes() {
    let (mut workspace, _) = setup(&[("f.txt", "    stop()\nstop()  // twice\n")]);
    run_ok(&mut workspace, &delete_line("stop()"));
    assert_eq!(text(&workspace, "f.txt"), "stop()  // twice\n");
}

#[test]
fn where_refuses_when_two_lines_have_exactly_the_text() {
    let (mut workspace, _) = setup(&[("f.txt", "a\na b\n  a\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("a"), 3);
    assert!(output.starts_with("error: `where` text `a` locates 3 lines of f.txt@v1\n"));
}

#[test]
fn where_refuses_when_no_line_has_exactly_the_text() {
    let (mut workspace, _) = setup(&[("f.txt", "a b\nc a\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("a"), 3);
    assert!(output.starts_with("error: `where` text `a` locates 2 lines of f.txt@v1\n"));
}

#[test]
fn sub_where_takes_the_one_line_with_exactly_the_text() {
    let (mut workspace, _) = setup(&[("f.txt", "x = 1  // old\nx = 1\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  where\n    | x = 1\n  find\n    | 1\n  with\n    | 2\n  expect\n    | 1\nend\n";
    let response = run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x = 1  // old\nx = 2\n");
    assert!(
        response.output.contains("note: tx took line 2"),
        "{}",
        response.output
    );
}

const BLOCKS: &str = "def run():\n    a = 1\n\nfn b() {\n    x;\n}\nitems = [\n  1,\n]\ncall(\n  a,\n)\n\npara one\npara two\n\ntail\n";

#[test]
fn every_block_kind_deletes_its_block() {
    let cases = [
        (
            "indent",
            "def run(",
            "\nfn b() {\n    x;\n}\nitems = [\n  1,\n]\ncall(\n  a,\n)\n\npara one\npara two\n\ntail\n",
        ),
        (
            "brace",
            "fn b()",
            "def run():\n    a = 1\n\nitems = [\n  1,\n]\ncall(\n  a,\n)\n\npara one\npara two\n\ntail\n",
        ),
        (
            "bracket",
            "items =",
            "def run():\n    a = 1\n\nfn b() {\n    x;\n}\ncall(\n  a,\n)\n\npara one\npara two\n\ntail\n",
        ),
        (
            "paren",
            "call(",
            "def run():\n    a = 1\n\nfn b() {\n    x;\n}\nitems = [\n  1,\n]\n\npara one\npara two\n\ntail\n",
        ),
        (
            "para",
            "para one",
            "def run():\n    a = 1\n\nfn b() {\n    x;\n}\nitems = [\n  1,\n]\ncall(\n  a,\n)\n\n\ntail\n",
        ),
    ];
    for (kind, locator, expected) in cases {
        let (mut workspace, _) = setup(&[("f.txt", BLOCKS)]);
        let source = format!(
            "delete\n  file\n    | f.txt\n  target\n    | block {kind}\n  where\n    | {locator}\nend\n"
        );
        run_ok(&mut workspace, &source);
        assert_eq!(text(&workspace, "f.txt"), expected, "kind {kind}");
    }
}

#[test]
fn block_error_is_exit_three() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source =
        "delete\n  file\n    | f.txt\n  target\n    | block brace\n  where\n    | charlie\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: `block brace` finds no block for `where` text `charlie` in f.txt@v1",
            " --> program:5",
            "  |",
            "5 |     | block brace",
            "  |             ^^^^^ no opening '{' found on line 3",
            "note: the located line",
            "3|charlie",
            "help: write another block kind, or `where` text on the line that opens the block",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn lines_target_rebases_across_unrelated_staged_edit() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let top =
        "insert\n  file\n    | f.txt\n  place\n    | before first line\n  with\n    | top\nend\n";
    let (response, _) = workspace.exec(top, "other", "above", false);
    assert_eq!(response.exit_code, 0);
    let source = "replace\n  file\n    | f.txt@v1\n  target\n    | lines 5..5\n  first\n    | echo\n  last\n    | echo\n  with\n    | ECHO\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nalpha\nbravo\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
    assert_eq!(workspace.tx_log.len(), 2);
}

const ECHO_SPAN: &str = "replace\n  file\n    | f.txt\n  target\n    | lines 5..5\n  first\n    | echo\n  last\n    | echo\n  with\n    | ECHO\nend\n";

#[test]
fn lines_without_a_version_on_a_fresh_file_stage_the_edit() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    run_ok(&mut workspace, ECHO_SPAN);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nbravo\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn lines_without_a_version_after_an_edit_above_are_refused() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let top =
        "insert\n  file\n    | f.txt\n  place\n    | before first line\n  with\n    | top\nend\n";
    let (response, _) = workspace.exec(top, "other", "above", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let response = run(&mut workspace, ECHO_SPAN);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert!(
        response
            .output
            .starts_with("error: `lines N..N` needs a version\n --> program:3\n"),
        "{}",
        response.output
    );
    assert!(
        response.output.contains("no version"),
        "{}",
        response.output
    );
    assert!(
        response
            .output
            .contains("so tx cannot tell which version they come from"),
        "{}",
        response.output
    );
    assert!(
        response.output.contains("  file\n    | f.txt@vN"),
        "{}",
        response.output
    );
    assert_eq!(marked_text(&response.output), "f.txt");
    assert_eq!(workspace.tx_log.len(), 1);
    assert!(!text(&workspace, "f.txt").contains("ECHO"));

    let versioned = ECHO_SPAN.replace("| f.txt\n", "| f.txt@v1\n");
    run_ok(&mut workspace, &versioned);
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nalpha\nbravo\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn lines_without_a_version_in_one_program_use_the_pre_program_lines() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let drop = "delete\n  file\n    | f.txt\n  target\n    | lines 2..2\n  first\n    | bravo\n  last\n    | bravo\nend\n";
    run_ok(&mut workspace, &program(&[drop, ECHO_SPAN]));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn a_move_to_lines_without_a_version_works_on_a_fresh_file() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "one\ntwo\n")]);
    let source = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | g.txt\n  place\n    | after lines 1..1\n  first\n    | one\n  last\n    | one\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "g.txt"), "one\nbravo\ntwo\n");
    assert!(!text(&workspace, "f.txt").contains("bravo"));
}

#[test]
fn lines_target_conflicts_with_overlapping_earlier_edit() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let other = "replace\n  file\n    | f.txt\n  target\n    | line\n  where\n    | charlie\n  with\n    | CHARLIE\nend\n";
    let (response, _) = workspace.exec(other, "other", "same line", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = "replace\n  file\n    | f.txt@v1\n  target\n    | lines 3..4\n  first\n    | charlie\n  last\n    | delta\n  with\n    | x\nend\n";
    let response = run(&mut workspace, source);
    assert_eq!(response.exit_code, 4);
    assert!(
        response
            .output
            .starts_with("error: CONFLICT f.txt@v2 (tx#1 other)"),
        "{}",
        response.output
    );
    assert!(response.output.contains(" --> program:3\n"));
    assert_eq!(marked_text(&response.output), "@v1");
    assert_eq!(workspace.tx_log.len(), 1);
}

#[test]
fn lines_anchor_off_by_one_is_rejected_without_snapping() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 3..3\n  first\n    | delta\n  last\n    | delta\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: `first` text `delta` is not in line 3 of f.txt@v1",
            " --> program:7",
            "  |",
            "7 |     | delta",
            "  |       ^^^^^ not in line 3",
            "note: `last` text `delta` is not in line 3",
            "note: the checked lines read now",
            "3|charlie",
            "help: write text from these lines, or correct the line numbers",
            "",
            SUMMARY_ONE,
        ])
    );
    let wide = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 3..4\n  first\n    | charlie\n  last\n    | echo\nend\n";
    let output = assert_rejected(&mut workspace, wide, 3);
    assert!(
        output.starts_with(
            "error: `last` text `echo` is not in line 4 of f.txt@v1\n --> program:9\n"
        ),
        "{output}"
    );
    assert_eq!(marked_text(&output), "echo");
    let tail = format!(
        "3|charlie\n4|delta\nhelp: write text from these lines, or correct the line numbers\n\n{SUMMARY_ONE}\n"
    );
    assert!(output.ends_with(&tail), "{output}");
}

#[test]
fn lines_anchor_is_a_plain_substring_of_the_stored_line() {
    let (mut workspace, _) = setup(&[("f.txt", "    indented\nnext\n")]);
    let source = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 1..1\n  first\n    |   indented\n  last\n    | ted\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "next\n");
}

#[test]
fn newer_version_than_current_is_a_conflict() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "delete\n  file\n    | f.txt@v9\n  target\n    | lines 3..3\n  first\n    | charlie\n  last\n    | charlie\nend\n";
    let output = assert_rejected(&mut workspace, source, 4);
    assert!(
        output.starts_with(
            "error: CONFLICT f.txt@v1: requested version v9 is newer than current v1\n --> program:3\n"
        ),
        "{output}"
    );
    assert_eq!(marked_text(&output), "@v9");
    assert!(
        output.contains("note: the lines of the file now\nf.txt@v1  1..7 (7/8 lines)\n1|alpha\n")
    );
}

#[test]
fn two_actors_a_program_lands_at_the_shifted_lines() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    workspace.peek("f.txt", Some(1), Some(8), None, "alice");
    let above = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 1..2\n  first\n    | alpha\n  last\n    | bravo\nend\n";
    let (response, _) = workspace.exec(above, "bob", "trim top", false);
    assert_eq!(response.exit_code, 0);
    let source = "replace\n  file\n    | f.txt@v1\n  target\n    | lines 6..7\n  first\n    | foxtrot\n  last\n    | golf\n  with\n    | FG\nend\n";
    let (response, _) = workspace.exec(source, "alice", "late", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(
        text(&workspace, "f.txt"),
        "charlie\ndelta\necho\nFG\nhotel\n"
    );
}

#[test]
fn sub_matches_expect_and_group_references_work() {
    let (mut workspace, _) = setup(&[("f.txt", "x1 x2\nfoo\nx3\n")]);
    run_ok(&mut workspace, &sub_all("f.txt", "x(\\d)", "y$1", 3));
    assert_eq!(text(&workspace, "f.txt"), "y1 y2\nfoo\ny3\n");
}

#[test]
fn sub_named_group_and_dollar_escape() {
    let (mut workspace, _) = setup(&[("f.txt", "price 5\nname bob\n")]);
    let source = program(&[
        &sub_all("f.txt", "price", "$$", 1),
        "sub\n  file\n    | f.txt\n  target\n    | all lines\n  find\n    | name (?P<who>\\w+)\n  with\n    | ${who}!\n  expect\n    | 1\nend\n",
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "$ 5\nbob!\n");
}

#[test]
fn sub_count_mismatch_names_each_file() {
    let (mut workspace, _) = setup(&[("a.txt", "x\nx\n"), ("b.txt", "x\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 4), 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has 3 matches, not 4",
            "  --> program:12",
            "   |",
            "12 |     | 4",
            "   |       ^ found 3: a.txt (2), b.txt (1)",
            "note: the lines with a match",
            "a.txt@v1",
            "1|x",
            "2|x",
            "b.txt@v1",
            "1|x",
            "help: write this if all 3 are intended, or narrow the scope or the pattern",
            "  expect",
            "    | 3",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn sub_total_across_several_files() {
    let (mut workspace, _) = setup(&[("a.txt", "x\nx\n"), ("b.txt", "x\n")]);
    run_ok(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 3));
    assert_eq!(text(&workspace, "a.txt"), "y\ny\n");
    assert_eq!(text(&workspace, "b.txt"), "y\n");
}

#[test]
fn sub_file_with_zero_matches_is_rejected_by_name() {
    let (mut workspace, _) = setup(&[("a.txt", "x\n"), ("b.txt", "q\n"), ("c.txt", "x\n")]);
    let output = assert_rejected(
        &mut workspace,
        &sub_all("a.txt b.txt c.txt", "x", "y", 2),
        3,
    );
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in b.txt",
            " --> program:4",
            "  |",
            "4 |     | b.txt",
            "  |       ^^^^^ no match in this file",
            "note: the pattern has matches in a.txt (1), c.txt (1)",
            "help: remove this path from the `file` field, or change the pattern",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn sub_invalid_pattern_is_exit_three() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[&delete_line("alpha"), &sub_all("f.txt", "(", "y", 1)]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern is not a valid regular expression",
            "  --> program:15",
            "   |",
            "15 |     | (",
            "   |       ^ unclosed group",
            "help: for literal text write",
            "  find",
            "    | \\(",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn sub_scope_lines_span() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\n")]);
    let source = "sub\n  file\n    | f.txt@v1\n  target\n    | lines 2..3\n  first\n    | x\n  last\n    | x\n  find\n    | x\n  with\n    | y\n  expect\n    | 2\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x\ny\ny\nx\n");
}

#[test]
fn sub_scope_one_line() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx two\nx\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  where\n    | two\n  find\n    | x\n  with\n    | y\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x\ny two\nx\n");
}

#[test]
fn sub_line_without_where_takes_the_one_line_that_find_matches() {
    let (mut workspace, _) = setup(&[("f.txt", "version: 1\nname: x\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  find\n    | ^version: 1$\n  with\n    | version: 2\n  expect\n    | 1\nend\n";
    let response = run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "version: 2\nname: x\n");
    assert!(
        response
            .output
            .contains("note: no `where`: tx took the one line that `find` matches"),
        "{}",
        response.output
    );
}

#[test]
fn sub_line_without_where_rejects_several_matching_lines() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\ny\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  find\n    | x\n  with\n    | z\n  expect\n    | 2\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("2 lines"), "{output}");
    assert!(output.contains("1|x"), "{output}");
}

#[test]
fn sub_line_without_where_still_checks_expect() {
    let (mut workspace, _) = setup(&[("f.txt", "x x\ny\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  find\n    | x\n  with\n    | z\n  expect\n    | 1\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("has 2 matches, not 1"), "{output}");
}

#[test]
fn sub_line_with_where_is_unchanged_by_the_find_rule() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx two\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  where\n    | two\n  find\n    | x\n  with\n    | y\n  expect\n    | 1\nend\n";
    let response = run_ok(&mut workspace, source);
    assert!(!response.output.contains("note:"), "{}", response.output);
}

#[test]
fn sub_span_of_one_line_may_leave_out_first_and_last() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\n")]);
    let source = "sub\n  file\n    | f.txt@v1\n  target\n    | lines 2..2\n  find\n    | x\n  with\n    | y\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x\ny\nx\n");
}

#[test]
fn sub_span_of_two_lines_still_needs_first_and_last() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\n")]);
    let source = "sub\n  file\n    | f.txt@v1\n  target\n    | lines 2..3\n  find\n    | x\n  with\n    | y\n  expect\n    | 2\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("expected `first`"), "{output}");
}

#[test]
fn sub_line_without_where_refuses_to_drop_the_indent() {
    let (mut workspace, _) = setup(&[("f.txt", "  version: 1\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  find\n    | ^  version: 1$\n  with\n    | version: 2\n  expect\n    | 1\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(
        output.contains("drops the indent of line 1 of f.txt"),
        "{output}"
    );
}

#[test]
fn sub_line_without_where_accepts_a_with_that_keeps_the_indent() {
    let (mut workspace, _) = setup(&[("f.txt", "  version: 1\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  find\n    | ^  version: 1$\n  with\n    |   version: 2\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "  version: 2\n");
}

#[test]
fn sub_line_without_where_accepts_a_find_that_leaves_the_indent_out() {
    let (mut workspace, _) = setup(&[("f.txt", "\tversion: 1\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  find\n    | version: 1$\n  with\n    | version: 2\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "\tversion: 2\n");
}

#[test]
fn sub_line_with_where_may_still_drop_the_indent() {
    let (mut workspace, _) = setup(&[("f.txt", "  version: 1\n")]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | line\n  where\n    | version\n  find\n    | ^  version: 1$\n  with\n    | version: 2\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "version: 2\n");
}

#[test]
fn sub_scope_block() {
    let code = "def a():\n    k = 1\n\ndef b():\n    k = 1\n";
    let (mut workspace, _) = setup(&[("f.txt", code)]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | block indent\n  where\n    | def b(\n  find\n    | k = 1\n  with\n    | k = 2\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "def a():\n    k = 1\n\ndef b():\n    k = 2\n"
    );
}

#[test]
fn sub_scope_block_of_a_method_leaves_its_siblings_alone() {
    let code = "class A:\n    def load(self):\n        return None\n\n    def save(self):\n        if x:\n            return None\n        return 1\n\ndef top():\n    return None\n";
    let (mut workspace, _) = setup(&[("f.txt", code)]);
    let source = "sub\n  file\n    | f.txt\n  target\n    | block indent\n  where\n    | def save(\n  find\n    | return None\n  with\n    | return x\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "class A:\n    def load(self):\n        return None\n\n    def save(self):\n        if x:\n            return x\n        return 1\n\ndef top():\n    return None\n"
    );
}

#[test]
fn sub_and_replace_on_the_same_line_overlap() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &replace_line("bravo", "x"),
        &sub_all("f.txt", "bravo", "y", 1),
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: sub and replace change the same line, f.txt:2",
            "  --> program:11",
            "   |",
            "11 | sub",
            "   | ^^^ this statement",
            "note: the other statement is the replace at program line 1",
            "help: write one statement for that line, or change the target of one statement",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn insert_between_two_substituted_lines_is_valid() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nz\n")]);
    let source = program(&[
        &sub_all("f.txt", "x", "y", 2),
        &insert_line("after", "z", "end"),
        "insert\n  file\n    | f.txt\n  place\n    | before first line\n  with\n    | top\nend\n",
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "top\ny\ny\nz\nend\n");
}

#[test]
fn insert_before_first_and_after_last_line() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source = "insert\n  file\n    | f.txt\n  place\n    | before first line\n  with\n    | top\n    |\n\ninsert\n  file\n    | f.txt\n  place\n    | after last line\n  with\n    | end\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "top\n\na\nb\nend\n");
}

#[test]
fn a_blank_value_line_with_the_indent_of_its_block_is_an_empty_line() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source = "insert\n  file\n    | f.txt\n  place\n    | after last line\n  with\n    | def c():\n    |     pass\n    |\n    | def d():\n    |     pass\nend\n";
    run_ok(&mut workspace, source);
    let expected = "a\nb\ndef c():\n    pass\n\ndef d():\n    pass\n";
    assert_eq!(text(&workspace, "f.txt"), expected);
}

#[test]
fn an_empty_first_or_last_checks_a_line_with_no_text() {
    let (mut workspace, _) = setup(&[("f.txt", "a\n\nb\n \t\nc\n")]);
    let source = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 1..2\n  first\n    | a\n  last\n    |\n\ndelete\n  file\n    | f.txt@v1\n  target\n    | lines 4..4\n  first\n    |\n  last\n    |\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "b\nc\n");
}

#[test]
fn an_empty_last_on_a_line_with_text_is_refused() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 1..2\n  first\n    | a\n  last\n    |\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    let head = "error: `last` with no text stands for a line with no text, not for line 2 of f.txt@v1\n --> program:9\n";
    assert!(output.starts_with(head), "{output}");
}

#[test]
fn an_empty_with_is_one_empty_line_or_an_empty_replacement() {
    let (mut workspace, _) = setup(&[("f.txt", "ax\nb\n")]);
    let source = "insert\n  file\n    | f.txt\n  place\n    | after line\n  where\n    | b\n  with\n    |\n\nsub\n  file\n    | f.txt\n  target\n    | all lines\n  find\n    | x\n  with\n    |\n  expect\n    | 1\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "a\nb\n\n");
}

#[test]
fn the_help_of_a_pattern_with_a_brace_has_the_one_line_form() {
    let (mut workspace, _) = setup(&[("f.txt", "f() {\n")]);
    let source = sub_all("f.txt", "f() {", "y", 1);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("f\\(\\) \\{"), "{output}");
}

#[test]
fn insert_into_an_empty_file_at_both_places() {
    for place in ["before first line", "after last line"] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let source = format!(
            "insert\n  file\n    | f.txt\n  place\n    | {place}\n  with\n    | a\n    | b\nend\n"
        );
        run_ok(&mut workspace, &source);
        assert_eq!(text(&workspace, "f.txt"), "a\nb\n", "{place}");
    }
}

#[test]
fn move_across_files_into_an_empty_file() {
    let (mut workspace, _) = setup(&[("a.txt", "one\ntwo\n"), ("b.txt", "")]);
    let source = "move\n  file\n    | a.txt\n  target\n    | line\n  where\n    | one\n  to\n    | b.txt\n  place\n    | before first line\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "a.txt"), "two\n");
    assert_eq!(text(&workspace, "b.txt"), "one\n");
}

#[test]
fn move_within_one_file_up_and_down() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let down = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | f.txt\n  place\n    | after line\n  where\n    | echo\nend\n";
    run_ok(&mut workspace, down);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ncharlie\ndelta\necho\nbravo\nfoxtrot\ngolf\nhotel\n"
    );
    let up = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | golf\n  to\n    | f.txt\n  place\n    | before first line\nend\n";
    run_ok(&mut workspace, up);
    assert_eq!(
        text(&workspace, "f.txt"),
        "golf\nalpha\ncharlie\ndelta\necho\nbravo\nfoxtrot\nhotel\n"
    );
}

#[test]
fn two_moves_and_an_edit_in_one_file_are_order_free() {
    let parts = [
        "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | alpha\n  to\n    | f.txt\n  place\n    | after last line\nend\n"
            .to_string(),
        "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | hotel\n  to\n    | f.txt\n  place\n    | before first line\nend\n"
            .to_string(),
        replace_line("delta", "DELTA"),
    ];
    let expected = "hotel\nbravo\ncharlie\nDELTA\necho\nfoxtrot\ngolf\nalpha\n";
    for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
        let ordered: Vec<&str> = order.iter().map(|index| parts[*index].as_str()).collect();
        run_ok(&mut workspace, &program(&ordered));
        assert_eq!(text(&workspace, "f.txt"), expected, "order {order:?}");
    }
}

#[test]
fn text_edge_cases_are_staged_exactly() {
    let (mut workspace, _) = setup(&[("f.txt", "a\n  b\nc\n")]);
    let source = "replace\n  file\n    | f.txt\n  target\n    | line\n  where\n    | b\n  with\n    |\n    |   x | y } \"q\" 'z' {\n    | }\n    | trail  \nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "a\n\n  x | y } \"q\" 'z' {\n}\ntrail  \nc\n"
    );
}

#[test]
fn parse_error_is_exit_three_and_stages_nothing() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let output = assert_rejected(&mut workspace, "frobnicate\n", 3);
    assert!(
        output.starts_with(
            "error: expected a verb, a field name, a '|' line, or 'end'\n --> program:1\n"
        ),
        "{output}"
    );
    assert!(output.ends_with('\n'));
}

#[test]
fn missing_file_is_exit_three() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &delete_line("alpha"),
        "delete\n  file\n    | nope.txt\n  target\n    | line\n  where\n    | x\nend\n",
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            "  --> program:11",
            "   |",
            "11 |     | nope.txt",
            "   |       ^^^^^^^^",
            "note: a path is relative to the workspace root",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn an_insert_after_one_line_needs_no_anchors() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    // Another actor's edit above moves the line; the version maps it back.
    run_ok(
        &mut workspace,
        "insert\n  file\n    | f.txt@v1\n  place\n    | before first line\n  with\n    | top\nend\n",
    );
    run_ok(
        &mut workspace,
        "insert\n  file\n    | f.txt@v1\n  place\n    | after lines 2..2\n  with\n    | new\nend\n",
    );
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nalpha\nbravo\nnew\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn a_path_can_hold_a_space() {
    let (mut workspace, _) = setup(&[("my dir/f.txt", WORDS)]);
    run_ok(
        &mut workspace,
        "delete\n  file\n    | my dir/f.txt\n  target\n    | line\n  where\n    | alpha\nend\n",
    );
    assert!(!text(&workspace, "my dir/f.txt").contains("alpha"));
    let source = "delete\n  file\n    | my dir/f.txt nope.txt\n  target\n    | line\n  where\n    | x\nend\n";
    let (mut fresh, _) = setup(&[("my dir/f.txt", WORDS)]);
    let output = assert_rejected(&mut fresh, source, 3);
    assert!(
        output.contains("note: a path can hold spaces: to name several files, write one path on each line of a block\n"),
        "{output}"
    );
}

#[test]
fn failing_second_statement_stages_nothing_of_the_first() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "q\n")]);
    let source = program(&[
        &replace_line("alpha", "A"),
        "replace\n  file\n    | g.txt\n  target\n    | line\n  where\n    | zzz\n  with\n    | x\nend\n",
    ]);
    assert_rejected(&mut workspace, &source, 3);
    assert_eq!(text(&workspace, "f.txt"), WORDS);
}

#[test]
fn one_undo_reverts_the_whole_program_and_the_log_has_one_transaction() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "q\n")]);
    let source = program(&[
        &replace_line("bravo", "BRAVO"),
        &delete_line("delta"),
        "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | golf\n  to\n    | g.txt\n  place\n    | after last line\nend\n",
        &insert_line("after", "hotel", "new"),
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
    run_ok(&mut workspace, &delete_line("alpha"));
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], WORDS.as_bytes());
    let (response, _) = workspace.commit(&["f.txt".to_string()], "agent", true, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(
        disk.lock().unwrap()[Path::new("f.txt")],
        "bravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n".as_bytes()
    );
}

const NEW_FILE: &str = "create\n  file\n    | src/new.txt\n  with\n    | one\n    | two\nend\n";

#[test]
fn create_stages_a_new_file_that_commit_writes() {
    let (mut workspace, disk) = setup(&[("f.txt", WORDS)]);
    let response = run_ok(
        &mut workspace,
        &program(&[NEW_FILE, &replace_line("alpha", "ALPHA")]),
    );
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
    let output = assert_rejected(&mut workspace, NEW_FILE, 3);
    assert!(output.contains("src/new.txt exists"), "{output}");
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, NEW_FILE);
    let response = run(&mut workspace, NEW_FILE);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert!(
        response.output.contains("src/new.txt exists"),
        "{}",
        response.output
    );
}

#[test]
fn create_refuses_a_path_that_differs_only_by_case() {
    let upper = "create\n  file\n    | src/N.txt\n  with\n    | upper\nend\n";
    let lower = "create\n  file\n    | src/n.txt\n  with\n    | lower\nend\n";
    // Across actors: the staged create is shared, so bob is refused too.
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, upper);
    let (response, _) = workspace.exec(lower, "bob", "case twin", false);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert!(
        response.output.contains("src/n.txt exists"),
        "{}",
        response.output
    );
    assert!(!workspace.buffers.contains_key(Path::new("src/n.txt")));
    // Within one program.
    let (mut workspace, _) = setup(&[]);
    let output = assert_rejected(&mut workspace, &program(&[upper, lower]), 3);
    assert!(output.contains("src/n.txt exists"), "{output}");
}

#[test]
fn move_keeps_a_carriage_return_that_is_line_content() {
    let (mut workspace, _) = setup(&[("cr.txt", "a\r\r\nb\r\n")]);
    run_ok(
        &mut workspace,
        "move\n  file\n    | cr.txt\n  target\n    | line\n  where\n    | a\n  to\n    | cr.txt\n  place\n    | after last line\nend\n",
    );
    assert_eq!(text(&workspace, "cr.txt"), "b\r\na\r\r\n");
}

#[test]
fn create_after_a_delete_on_disk_does_not_reuse_read_versions() {
    let (mut workspace, disk) = setup(&[("a.rs", "one\n")]);
    run_ok(
        &mut workspace,
        "insert\n  file\n    | a.rs\n  place\n    | after last line\n  with\n    | two\nend\n",
    );
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    disk.lock().unwrap().remove(Path::new("a.rs"));
    run_ok(
        &mut workspace,
        "create\n  file\n    | a.rs\n  with\n    | new\nend\n",
    );
    assert!(workspace.buffers[Path::new("a.rs")].base_version > 2);
}

#[test]
fn create_refuses_a_parent_or_child_of_a_staged_create() {
    let parent = "create\n  file\n    | pkg\n  with\n    | x\nend\n";
    let child = "create\n  file\n    | pkg/mod.rs\n  with\n    | x\nend\n";
    for (first, second) in [(parent, child), (child, parent)] {
        let (mut workspace, _) = setup(&[]);
        run_ok(&mut workspace, first);
        let (response, _) = workspace.exec(second, "bob", "nested", false);
        assert_eq!(response.exit_code, 3, "{}", response.output);
        let (mut workspace, _) = setup(&[]);
        assert_rejected(&mut workspace, &program(&[first, second]), 3);
    }
}

#[test]
fn a_program_that_creates_a_file_does_not_also_edit_it() {
    let (mut workspace, _) = setup(&[]);
    let edit = "insert\n  file\n    | src/new.txt\n  place\n    | after last line\n  with\n    | three\nend\n";
    let output = assert_rejected(&mut workspace, &program(&[NEW_FILE, edit]), 3);
    assert!(
        output.contains("this program creates src/new.txt"),
        "{output}"
    );
}

#[test]
fn a_staged_new_file_takes_later_edits() {
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, NEW_FILE);
    run_ok(
        &mut workspace,
        "insert\n  file\n    | src/new.txt\n  place\n    | after line\n  where\n    | one\n  with\n    | x\nend\n",
    );
    assert_eq!(text(&workspace, "src/new.txt"), "one\nx\ntwo\n");
}

#[test]
fn commit_refuses_a_new_file_that_appeared_on_disk() {
    let (mut workspace, disk) = setup(&[]);
    run_ok(&mut workspace, NEW_FILE);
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
    run_ok(&mut workspace, NEW_FILE);
    let (response, _) = workspace.undo(None, "agent");
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let (response, _) = workspace.commit(&[], "agent", false, false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert!(!disk.lock().unwrap().contains_key(Path::new("src/new.txt")));
    run_ok(&mut workspace, NEW_FILE);
    assert_eq!(text(&workspace, "src/new.txt"), "one\ntwo\n");
}

#[test]
fn report_for_move_and_sub_on_two_files() {
    let (mut workspace, _) = setup(&[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "x1\nx2\n")]);
    let source = program(&[
        "move\n  file\n    | a.txt\n  target\n    | line\n  where\n    | two\n  to\n    | b.txt\n  place\n    | after last line\nend\n",
        &sub_all("b.txt", "x", "y", 2),
    ]);
    let response = run_ok(&mut workspace, &source);
    assert_eq!(
        response.output,
        "OK tx#1 line 1: move 1 lines a.txt@v2 -> b.txt@v3 3..3\n2|y2\n3|two\n\
         OK tx#1 line 13: sub 2 substitutions in b.txt@v3\n"
    );
    assert_eq!(text(&workspace, "a.txt"), "one\nthree\n");
    assert_eq!(text(&workspace, "b.txt"), "y1\ny2\ntwo\n");
}

#[test]
fn report_ranges_follow_the_edits_above_them() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        "insert\n  file\n    | f.txt\n  place\n    | after line\n  where\n    | alpha\n  with\n    | n1\n    | n2\nend\n",
        &replace_line("delta", "D"),
        &delete_line("foxtrot"),
    ]);
    let response = run_ok(&mut workspace, &source);
    let content = text(&workspace, "f.txt");
    assert_eq!(
        content,
        "alpha\nn1\nn2\nbravo\ncharlie\nD\necho\ngolf\nhotel\n"
    );
    assert_eq!(
        response.output,
        "OK tx#1 line 1: insert f.txt@v4 2..3 (+2)\n1|alpha\n2|n1\n3|n2\n4|bravo\n\
         OK tx#1 line 12: replace f.txt@v4 6..6 (+1 -1)\n5|charlie\n6|D\n7|echo\n\
         OK tx#1 line 22: delete f.txt@v4 at 8 (-1)\n7|echo\n8|golf\n"
    );
    let reported: Vec<&str> = content.lines().collect();
    assert_eq!(reported[5], "D");
    assert_eq!(reported[7], "golf");
}

#[test]
fn report_for_delete_in_the_middle_and_at_the_end() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let middle = run_ok(&mut workspace, &delete_line("delta"));
    assert_eq!(
        middle.output,
        "OK tx#1 line 1: delete f.txt@v2 at 4 (-1)\n3|charlie\n4|echo\n"
    );
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let end = run_ok(&mut workspace, &delete_line("hotel"));
    assert_eq!(
        end.output,
        "OK tx#1 line 1: delete f.txt@v2 at 8 (-1)\n7|golf\n"
    );
}

#[test]
fn report_with_full_diff_has_no_views_then_the_diff() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[&replace_line("bravo", "B"), &delete_line("golf")]);
    let (response, _) = workspace.exec(&source, "agent", "diff", true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let heads = "OK tx#1 line 1: replace f.txt@v3 2..2 (+1 -1)\n\
                 OK tx#1 line 11: delete f.txt@v3 at 7 (-1)\n";
    assert_eq!(
        response.output,
        format!("{heads}{}", workspace.tx_log[0].diff)
    );
    assert!(response.output.contains("--- a/f.txt\n+++ b/f.txt\n"));
    assert!(!response.output.contains("2|B"));
}

#[test]
fn report_for_sub_over_five_lines_is_one_line() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\nx\n")]);
    let response = run_ok(&mut workspace, &sub_all("f.txt", "x", "y", 5));
    assert_eq!(
        response.output,
        "OK tx#1 line 1: sub 5 substitutions in f.txt@v2\n"
    );
}

#[test]
fn sub_that_changes_nothing_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nbar\n"), ("g.txt", "foo\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt g.txt", "foo", "foo", 2), 3);
    assert_eq!(
        output,
        reply(&[
            "error: sub changes nothing in f.txt, g.txt",
            " --> program:8",
            "  |",
            "8 |     | foo",
            "  |       ^^^ every match is replaced by the same text",
            "note: `find` and `with` give the same text",
            "help: write a `with` text that differs from the match, or remove this statement",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn sub_stages_only_the_lines_that_change() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nFOO\nbar\nFoo x\n")]);
    let response = run_ok(&mut workspace, &sub_all("f.txt", "(?i)foo", "foo", 3));
    assert_eq!(text(&workspace, "f.txt"), "foo\nfoo\nbar\nfoo x\n");
    assert_eq!(
        response.output,
        "OK tx#1 line 1: sub 3 substitutions in f.txt@v3\n"
    );
    assert_eq!(workspace.buffers[Path::new("f.txt")].history.len(), 2);
}

#[test]
fn sub_match_without_change_still_claims_its_line() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nFOO\n")]);
    let source = program(&[
        &replace_line("foo", "other"),
        &sub_all("f.txt", "(?i)foo", "foo", 2),
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("change the same line, f.txt:1"));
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
fn recorded_diff_is_one_coherent_hunk_for_three_statements() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &replace_line("bravo", "B"),
        &delete_line("delta"),
        &insert_line("after", "golf", "new"),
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
fn sub_over_five_lines_records_one_diff_and_prints_it_with_full_diff() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\nx\n")]);
    let source = sub_all("f.txt", "x", "y", 5);
    let (response, events) = workspace.exec(&source, "agent", "five", true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let heads = "OK tx#1 line 1: sub 5 substitutions in f.txt@v2\n";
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
    let source = "delete\n  file\n    | b.txt\n  target\n    | line\n  where\n    | red\n\nreplace\n  file\n    | a.txt\n  target\n    | line\n  where\n    | two\n  with\n    | 2\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        workspace.tx_log[0].diff,
        "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n\
         --- a/b.txt\n+++ b/b.txt\n@@ -1,2 +1 @@\n-red\n blue\n"
    );
}

const FOUR: &str = "alpha\nbravo\ncharlie\ndelta\n";

const SUMMARY_ONE: &str = "error: program rejected with 1 error; nothing staged";

/// The last rows of the reply to a `sub` whose count is wrong.
fn expect_tail(total: usize) -> String {
    format!(
        "help: write this if all {total} are intended, or narrow the scope or the pattern\n  expect\n    | {total}\n\n{SUMMARY_ONE}\n"
    )
}

/// A reply: the rows, each with a line end.
fn reply(rows: &[&str]) -> String {
    let mut joined = rows.join("\n");
    joined.push('\n');
    joined
}

/// The text under the carets of the first diagnostic of a reply.
fn marked_text(output: &str) -> String {
    let rows: Vec<&str> = output.lines().collect();
    let caret_row = rows
        .iter()
        .position(|row| row.contains('^'))
        .expect("a caret row");
    let source_row = rows[caret_row - 1];
    let prefix = source_row.find("| ").expect("a snippet row") + 2;
    let carets: Vec<char> = rows[caret_row].chars().skip(prefix).collect();
    let start = carets
        .iter()
        .position(|letter| *letter == '^')
        .expect("a caret");
    let len = carets.iter().filter(|letter| **letter == '^').count();
    source_row.chars().skip(prefix + start).take(len).collect()
}

fn sub_with_scope(files: &str, scope: &str, find: &str, expect: usize) -> String {
    format!(
        "sub\n{}{scope}{}  with\n    | x\n  expect\n    | {expect}\nend\n",
        files_field(files),
        field("find", find),
    )
}

/// The line of the first text line of the `nth` field named `name`.
fn at(source: &str, name: &str, nth: usize) -> usize {
    let lines: Vec<&str> = source.lines().collect();
    let field = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            line.trim() == name && line.starts_with("  ") && !line.starts_with("   ")
        })
        .nth(nth)
        .unwrap_or_else(|| panic!("no field {name} #{nth} in {source}"));
    field.0 + 2
}

#[track_caller]
fn assert_reply_line(source: &str, code: i32, line: usize, fragment: &str) {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let output = assert_rejected(&mut workspace, source, code);
    assert!(
        output.contains(&format!("--> program:{line}\n")),
        "want line {line}: {output}"
    );
    assert!(output.contains(fragment), "want {fragment}: {output}");
}

/// The reply must mark the text `marked` of program line `line`.
#[track_caller]
fn assert_marks(source: &str, code: i32, line: usize, marked: &str) {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let output = assert_rejected(&mut workspace, source, code);
    assert!(
        output.contains(&format!("--> program:{line}\n")),
        "want line {line}: {output}"
    );
    assert_eq!(marked_text(&output), marked, "{output}");
}
#[test]
fn where_with_several_lines_lists_them_with_the_version() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &delete_line("a"), 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `a` locates 4 lines of f.txt@v1",
            " --> program:7",
            "  |",
            "7 |     | a",
            "  |       ^ must locate exactly 1 line",
            "note: the lines that contain it",
            "1|alpha",
            "2|bravo",
            "3|charlie",
            "4|delta",
            "help: write text that only one of these lines contains",
            "",
            SUMMARY_ONE,
        ])
    );
    run_ok(&mut workspace, &delete_line("bravo"));
}

#[test]
fn where_list_names_the_current_version() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    run_ok(&mut workspace, &replace_line("alpha", "ALPHA"));
    let response = run(&mut workspace, &delete_line("a"));
    assert_eq!(response.exit_code, 3);
    assert!(response.output.contains("locates 3 lines of f.txt@v2\n"));
}

#[test]
fn where_with_no_line_and_no_near_line_says_it_is_literal() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &delete_line("zulu"), 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `zulu` locates no line of f.txt@v1",
            " --> program:7",
            "  |",
            "7 |     | zulu",
            "  |       ^^^^ no line contains this text",
            "note: the text is literal and case-sensitive",
            "help: write text that one line of the file contains",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn where_with_a_near_line_in_another_case_lists_it() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &delete_line("BRAVO"), 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `BRAVO` locates no line of f.txt@v1",
            " --> program:7",
            "  |",
            "7 |     | BRAVO",
            "  |       ^^^^^ no line contains this text",
            "note: these lines contain it with a different case or spacing",
            "2|bravo",
            "help: write the text as the line has it",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn where_near_match_folds_space_runs_and_trims_both_sides() {
    let (mut workspace, _) = setup(&[("f.txt", "keep\n\t Spaced   Out\tline  \nother\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("  spaced out   LINE "), 3);
    assert!(output.contains("a different case or spacing"), "{output}");
    let tail = format!(
        "2|\t Spaced   Out\tline  \nhelp: write the text as the line has it\n\n{SUMMARY_ONE}\n"
    );
    assert!(output.ends_with(&tail), "{output}");
}

#[test]
fn where_near_match_lists_at_most_five_lines() {
    let (mut workspace, _) = setup(&[("f.txt", &"Same\n".repeat(7))]);
    let output = assert_rejected(&mut workspace, &delete_line("SAME"), 3);
    let tail = format!("5|Same\nhelp: write the text as the line has it\n\n{SUMMARY_ONE}\n");
    assert!(output.ends_with(&tail), "{output}");
    assert!(!output.contains("6|"), "{output}");
}

#[test]
fn where_near_match_is_absent_when_no_line_is_close() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &delete_line("brav0"), 3);
    assert!(!output.contains("different case"), "{output}");
    assert!(output.contains("note: the text is literal and case-sensitive\n"));
}

#[test]
fn where_that_is_only_blanks_offers_no_near_lines() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("   "), 3);
    assert!(
        output.contains("note: the text is literal and case-sensitive\n"),
        "{output}"
    );
    assert!(!output.contains("different case"), "{output}");
}

#[test]
fn reply_line_of_replace_delete_and_insert_fields() {
    let replace_block = "replace\n  file\n    | f.txt\n  target\n    | block indent\n  where\n    | zulu\n  with\n    | x\nend\n";
    assert_reply_line(
        replace_block,
        3,
        at(replace_block, "where", 0),
        "`where` text `zulu` locates no line",
    );
    let after = insert_line("after", "zulu", "x");
    assert_reply_line(
        &after,
        3,
        at(&after, "where", 0),
        "`where` text `zulu` locates no line",
    );
    let second = program(&[&delete_line("alpha"), &replace_line("zulu", "x")]);
    assert_reply_line(
        &second,
        3,
        at(&second, "where", 1),
        "`where` text `zulu` locates no line",
    );
    let brace =
        "delete\n  file\n    | f.txt\n  target\n    | block brace\n  where\n    | charlie\nend\n";
    assert_reply_line(
        brace,
        3,
        at(brace, "target", 0),
        "`block brace` finds no block for `where` text `charlie`",
    );
    let place = "insert\n  file\n    | f.txt@v1\n  place\n    | after lines 3..3\n  first\n    | delta\n  last\n    | delta\n  with\n    | x\nend\n";
    assert_reply_line(
        place,
        3,
        at(place, "first", 0),
        "`first` text `delta` is not in line 3 of f.txt@v1",
    );
    let span = "replace\n  file\n    | f.txt@v1\n  target\n    | lines 2..2\n  first\n    | zulu\n  last\n    | bravo\n  with\n    | x\nend\n";
    assert_reply_line(
        span,
        3,
        at(span, "first", 0),
        "`first` text `zulu` is not in line 2",
    );
}

#[test]
fn reply_line_of_a_version_conflict_is_the_file_line() {
    let stale = "delete\n  file\n    | f.txt@v9\n  target\n    | lines 3..3\n  first\n    | charlie\n  last\n    | charlie\nend\n";
    assert_reply_line(stale, 4, at(stale, "file", 0), "CONFLICT f.txt@v1");
    let beyond = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 9..9\n  first\n    | x\n  last\n    | x\nend\n";
    assert_reply_line(beyond, 4, at(beyond, "file", 0), "CONFLICT f.txt@v1");
}

#[test]
fn reply_line_of_move_fields() {
    let source = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | zulu\n  to\n    | g.txt\n  place\n    | after last line\nend\n";
    assert_reply_line(
        source,
        3,
        at(source, "where", 0),
        "`where` text `zulu` locates no line of f.txt@v1",
    );
    let dest = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | g.txt\n  place\n    | after line\n  where\n    | zulu\nend\n";
    assert_reply_line(
        dest,
        3,
        at(dest, "where", 1),
        "`where` text `zulu` of `to` locates no line of g.txt@v1",
    );
    let span = "move\n  file\n    | f.txt@v1\n  target\n    | lines 2..2\n  first\n    | zulu\n  last\n    | bravo\n  to\n    | g.txt\n  place\n    | after last line\nend\n";
    assert_reply_line(
        span,
        3,
        at(span, "first", 0),
        "`first` text `zulu` is not in line 2 of f.txt@v1",
    );
    let stale = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | g.txt@v9\n  place\n    | after lines 1..1\n  first\n    | one\n  last\n    | one\nend\n";
    assert_reply_line(stale, 4, at(stale, "to", 0), "CONFLICT g.txt@v1");
    let mismatch = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | g.txt@v1\n  place\n    | after lines 1..1\n  first\n    | zulu\n  last\n    | one\nend\n";
    assert_reply_line(
        mismatch,
        3,
        at(mismatch, "first", 0),
        "`first` text `zulu` of `to` is not in line 1 of g.txt@v1",
    );
}

#[test]
fn reply_line_of_a_missing_file_is_the_file_line() {
    let gone = "does not exist\n";
    let source = "move\n  file\n    | nope.txt\n  target\n    | line\n  where\n    | x\n  to\n    | g.txt\n  place\n    | after last line\nend\n";
    assert_reply_line(
        source,
        3,
        at(source, "file", 0),
        &format!("file nope.txt {gone}"),
    );
    let dest = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | nope.txt\n  place\n    | after last line\nend\n";
    assert_reply_line(dest, 3, at(dest, "to", 0), &format!("file nope.txt {gone}"));
    let span = "move\n  file\n    | f.txt@v1\n  target\n    | lines 2..2\n  first\n    | bravo\n  last\n    | bravo\n  to\n    | nope.txt\n  place\n    | after last line\nend\n";
    assert_reply_line(span, 3, at(span, "to", 0), &format!("file nope.txt {gone}"));
    let many = sub_with_scope("f.txt nope.txt", "  target\n    | all lines\n", "a", 1);
    assert_reply_line(
        &many,
        3,
        at(&many, "file", 0) + 1,
        &format!("file nope.txt {gone}"),
    );
    let escape = "delete\n  file\n    | ../x.txt\n  target\n    | line\n  where\n    | x\nend\n";
    assert_reply_line(escape, 3, at(escape, "file", 0), "escapes workspace root");
}

#[test]
fn reply_line_of_sub_fields() {
    let scope_block = sub_with_scope(
        "f.txt",
        "  target\n    | block indent\n  where\n    | zulu\n",
        "a",
        1,
    );
    assert_reply_line(
        &scope_block,
        3,
        at(&scope_block, "where", 0),
        "`where` text `zulu` locates no line",
    );
    let scope_line = sub_with_scope(
        "f.txt",
        "  target\n    | line\n  where\n    | zulu\n",
        "a",
        1,
    );
    assert_reply_line(
        &scope_line,
        3,
        at(&scope_line, "where", 0),
        "`where` text `zulu` locates no line",
    );
    let anchors = "  target\n    | lines 2..3\n  first\n    | zulu\n  last\n    | charlie\n";
    let scope_span = sub_with_scope("f.txt@v1", anchors, "a", 1);
    assert_reply_line(
        &scope_span,
        3,
        at(&scope_span, "first", 0),
        "`first` text `zulu` is not in line 2",
    );
    let counted = sub_with_scope(
        "f.txt@v1",
        "  target\n    | lines 2..3\n  first\n    | bravo\n  last\n    | charlie\n",
        "a",
        5,
    );
    assert_reply_line(
        &counted,
        3,
        at(&counted, "expect", 0),
        "the pattern has 2 matches, not 5",
    );
    let one_line = sub_with_scope(
        "f.txt",
        "  target\n    | line\n  where\n    | bravo\n",
        "a",
        3,
    );
    assert_reply_line(
        &one_line,
        3,
        at(&one_line, "expect", 0),
        "the pattern has 1 match, not 3",
    );
    let all = sub_with_scope("f.txt", "  target\n    | all lines\n", "a", 1);
    assert_reply_line(
        &all,
        3,
        at(&all, "expect", 0),
        "the pattern has 5 matches, not 1",
    );
}

#[test]
fn reply_line_of_sub_pattern_and_file_checks() {
    let invalid = sub_with_scope(
        "f.txt",
        "  target\n    | block indent\n  where\n    | bravo\n",
        "(",
        1,
    );
    assert_reply_line(
        &invalid,
        3,
        at(&invalid, "find", 0),
        "the pattern is not a valid regular expression",
    );
    let several = sub_with_scope("f.txt g.txt", "  target\n    | all lines\n", "alpha", 1);
    assert_reply_line(
        &several,
        3,
        at(&several, "file", 0) + 1,
        "the pattern has no match in g.txt",
    );
    let late = program(&[
        &delete_line("alpha"),
        &sub_with_scope("f.txt g.txt", "  target\n    | all lines\n", "one", 1),
    ]);
    assert_reply_line(
        &late,
        3,
        at(&late, "file", 1),
        "the pattern has no match in f.txt",
    );
    let nothing = "sub\n  file\n    | f.txt\n  target\n    | block indent\n  where\n    | bravo\n  find\n    | bravo\n  with\n    | bravo\n  expect\n    | 1\nend\n";
    assert_reply_line(
        nothing,
        3,
        at(nothing, "find", 0),
        "sub changes nothing in f.txt",
    );
}

#[test]
fn expect_mismatch_lists_the_lines_with_a_match() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "a", "x", 1), 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has 5 matches, not 1",
            "  --> program:11",
            "   |",
            "11 |     | 1",
            "   |       ^ found 5 in f.txt",
            "note: the lines with a match",
            "f.txt@v1",
            "1|alpha",
            "2|bravo",
            "3|charlie",
            "4|delta",
            "help: write this if all 5 are intended, or narrow the scope or the pattern",
            "  expect",
            "    | 5",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn expect_mismatch_names_the_current_version_and_only_matching_lines() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    run_ok(&mut workspace, &replace_line("alpha", "ALPHA"));
    let response = run(&mut workspace, &sub_all("f.txt", "a", "x", 1));
    assert_eq!(response.exit_code, 3);
    assert_eq!(
        response.output,
        reply(&[
            "error: the pattern has 3 matches, not 1",
            "  --> program:11",
            "   |",
            "11 |     | 1",
            "   |       ^ found 3 in f.txt",
            "note: the lines with a match",
            "f.txt@v2",
            "2|bravo",
            "3|charlie",
            "4|delta",
            "help: write this if all 3 are intended, or narrow the scope or the pattern",
            "  expect",
            "    | 3",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn expect_mismatch_in_several_files_lists_each_file_with_a_match() {
    let (mut workspace, _) = setup(&[("a.txt", "x\nx\n"), ("b.txt", "x\n"), ("c.txt", "q\n")]);
    let output = assert_rejected(
        &mut workspace,
        &sub_all("a.txt b.txt c.txt", "x", "y", 9),
        3,
    );
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has 3 matches, not 9",
            "  --> program:13",
            "   |",
            "13 |     | 9",
            "   |       ^ found 3: a.txt (2), b.txt (1), c.txt (0)",
            "note: the lines with a match",
            "a.txt@v1",
            "1|x",
            "2|x",
            "b.txt@v1",
            "1|x",
            "help: write this if all 3 are intended, or narrow the scope or the pattern",
            "  expect",
            "    | 3",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn expect_listing_cap_is_for_all_files_together() {
    let (mut workspace, _) = setup(&[("a.txt", &"x\n".repeat(8)), ("b.txt", &"x\n".repeat(5))]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 1), 3);
    let tail = format!("b.txt@v1\n1|x\n2|x\n... and 3 more\n{}", expect_tail(13));
    assert!(output.ends_with(&tail), "{output}");
    assert!(output.contains("a.txt@v1\n1|x\n"));
    let (mut workspace, _) = setup(&[("a.txt", &"x\n".repeat(10)), ("b.txt", &"x\n".repeat(2))]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 1), 3);
    let tail = format!("10|x\n... and 2 more\n{}", expect_tail(12));
    assert!(output.ends_with(&tail), "{output}");
    assert!(!output.contains("b.txt@v1"), "{output}");
}

#[test]
fn expect_listing_is_capped_with_one_file() {
    let (mut workspace, _) = setup(&[("f.txt", &"x\n".repeat(13))]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "x", "y", 1), 3);
    assert!(
        output.starts_with("error: the pattern has 13 matches, not 1\n"),
        "{output}"
    );
    assert!(output.contains("^ found 13 in f.txt\n"), "{output}");
    let tail = format!("10|x\n... and 3 more\n{}", expect_tail(13));
    assert!(output.ends_with(&tail), "{output}");
    assert!(!output.contains("11|x"), "{output}");
}

#[test]
fn expect_listing_is_absent_when_the_count_is_right() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    run_ok(&mut workspace, &sub_all("f.txt", "a", "x", 5));
}

#[test]
fn expect_with_no_match_gives_the_base_hint() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "zulu", "x", 1), 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in f.txt",
            " --> program:7",
            "  |",
            "7 |     | zulu",
            "  |       ^^^^ matches nothing",
            "note: `find` is a regular expression and is case-sensitive",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn expect_with_no_match_gives_the_literal_repair() {
    let (mut workspace, _) = setup(&[("h.txt", "call foo(bar)\nfoo(bar) end\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("h.txt", "foo(bar)", "x", 1), 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in h.txt",
            " --> program:7",
            "  |",
            "7 |     | foo(bar)",
            "  |       ^^^^^^^^ matches nothing as a regular expression",
            "note: the same characters occur 2 times as literal text",
            "help: for literal text write these two fields",
            "  find",
            "    | foo\\(bar\\)",
            "  expect",
            "    | 2",
            "",
            SUMMARY_ONE,
        ])
    );
    let repaired = sub_all("h.txt", "foo\\(bar\\)", "x", 2);
    run_ok(&mut workspace, &repaired);
    assert_eq!(text(&workspace, "h.txt"), "call x\nx end\n");
}

#[test]
fn literal_repair_counts_every_file_and_a_single_time() {
    let (mut workspace, _) = setup(&[("a.txt", "f(x)\n"), ("b.txt", "f(x) f(x)\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "f(x)", "y", 1), 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in a.txt, b.txt",
            " --> program:8",
            "  |",
            "8 |     | f(x)",
            "  |       ^^^^ matches nothing as a regular expression",
            "note: the same characters occur 3 times as literal text",
            "help: for literal text write these two fields",
            "  find",
            "    | f\\(x\\)",
            "  expect",
            "    | 3",
            "",
            SUMMARY_ONE,
        ])
    );
    let (mut workspace, _) = setup(&[("a.txt", "f(x)\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt", "f(x)", "y", 1), 3);
    assert!(
        output.contains("note: the same characters occur 1 time as literal text\n"),
        "{output}"
    );
}

#[test]
fn literal_repair_is_absent_without_a_literal_occurrence() {
    let base =
        format!("note: `find` is a regular expression and is case-sensitive\n\n{SUMMARY_ONE}\n");
    let (mut workspace, _) = setup(&[("h.txt", "xyz\nfoo\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("h.txt", "q.z", "x", 1), 3);
    assert!(output.ends_with(&base), "{output}");
    let output = assert_rejected(&mut workspace, &sub_all("h.txt", "zzz", "x", 1), 3);
    assert!(output.ends_with(&base), "{output}");
    let outside = "a\nb\nfoo(bar)\n";
    let (mut workspace, _) = setup(&[("h.txt", outside)]);
    let scoped = sub_with_scope(
        "h.txt@v1",
        "  target\n    | lines 1..2\n  first\n    | a\n  last\n    | b\n",
        "foo(bar)",
        1,
    );
    let output = assert_rejected(&mut workspace, &scoped, 3);
    assert!(
        output.starts_with("error: the pattern has no match in h.txt\n  --> program:11\n"),
        "{output}"
    );
    assert!(output.ends_with(&base), "{output}");
}

#[test]
fn invalid_pattern_adds_the_literal_spelling() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "(bravo", "x", 1), 3);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern is not a valid regular expression",
            " --> program:7",
            "  |",
            "7 |     | (bravo",
            "  |       ^^^^^^ unclosed group",
            "help: for literal text write",
            "  find",
            "    | \\(bravo",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn missing_file_says_it_does_not_exist() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = "delete\n  file\n    | nope.txt\n  target\n    | line\n  where\n    | x\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            " --> program:3",
            "  |",
            "3 |     | nope.txt",
            "  |       ^^^^^^^^",
            "note: a path is relative to the workspace root",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn stale_file_keeps_exit_four_at_the_file_line() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    run_ok(&mut workspace, &replace_line("alpha", "A"));
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("f.txt"), b"changed\n".to_vec());
    let response = run(&mut workspace, &delete_line("bravo"));
    assert_eq!(response.exit_code, 4, "{}", response.output);
    assert_eq!(
        response.output,
        reply(&[
            "error: STALE f.txt (modified externally on disk; run `tx reload f.txt`)",
            " --> program:3",
            "  |",
            "3 |     | f.txt",
            "  |       ^^^^^",
            "",
            SUMMARY_ONE,
        ])
    );
    assert_eq!(workspace.tx_log.len(), 1);
}

#[test]
fn several_failing_statements_give_one_block_each() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = program(&[
        &replace_line("zulu", "x"),
        &sub_all("f.txt", "a", "x", 1),
        &delete_line("alpha"),
        &delete_line("a"),
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    let expected = reply(&[
        "error: `where` text `zulu` locates no line of f.txt@v1",
        " --> program:7",
        "  |",
        "7 |     | zulu",
        "  |       ^^^^ no line contains this text",
        "note: the text is literal and case-sensitive",
        "help: write text that one line of the file contains",
        "",
        "error: the pattern has 5 matches, not 1",
        "  --> program:21",
        "   |",
        "21 |     | 1",
        "   |       ^ found 5 in f.txt",
        "note: the lines with a match",
        "f.txt@v1",
        "1|alpha",
        "2|bravo",
        "3|charlie",
        "4|delta",
        "help: write this if all 5 are intended, or narrow the scope or the pattern",
        "  expect",
        "    | 5",
        "",
        "error: `where` text `a` locates 4 lines of f.txt@v1",
        "  --> program:37",
        "   |",
        "37 |     | a",
        "   |       ^ must locate exactly 1 line",
        "note: the lines that contain it",
        "1|alpha",
        "2|bravo",
        "3|charlie",
        "4|delta",
        "help: write text that only one of these lines contains",
        "",
        "error: program rejected with 3 errors; nothing staged",
    ]);
    assert_eq!(output, expected);
}

#[test]
fn exit_code_is_the_code_of_the_first_failure() {
    let invalid = sub_all("f.txt", "(", "x", 1);
    let missing = replace_line("zulu", "x");
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &program(&[&invalid, &missing]), 3);
    assert!(
        output
            .starts_with("error: the pattern is not a valid regular expression\n --> program:7\n")
    );
    assert!(
        output.contains(
            "\nerror: `where` text `zulu` locates no line of f.txt@v1\n  --> program:19\n"
        )
    );
    assert!(output.ends_with("\n\nerror: program rejected with 2 errors; nothing staged\n"));
    let output = assert_rejected(&mut workspace, &program(&[&missing, &invalid]), 3);
    assert!(
        output.starts_with(
            "error: `where` text `zulu` locates no line of f.txt@v1\n --> program:7\n"
        )
    );
    assert!(
        output
            .contains("\nerror: the pattern is not a valid regular expression\n  --> program:17\n")
    );
}

#[test]
fn several_failures_are_recorded_once_with_the_first_path() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let second = "delete\n  file\n    | g.txt\n  target\n    | line\n  where\n    | zulu\nend\n";
    let source = program(&[&replace_line("zulu", "x"), second]);
    let (response, events) = workspace.exec(&source, "agent", "two", false);
    assert_eq!(response.exit_code, 3);
    let mut conflicts = Vec::new();
    for event in &events {
        if let Event::Conflict { path, reason, .. } = event {
            conflicts.push((path.clone(), reason.clone()));
        }
    }
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].0, "f.txt");
    // The event keeps the whole reply, so a watcher sees every failure.
    assert_eq!(conflicts[0].1, response.output.trim_end());
    assert!(
        conflicts[0]
            .1
            .starts_with("error: `where` text `zulu` locates no line of f.txt@v1\n")
    );
    assert!(conflicts[0].1.contains("g.txt"), "{}", conflicts[0].1);
}

#[test]
fn a_missing_file_does_not_hide_the_other_failures() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let gone = "delete\n  file\n    | nope.txt\n  target\n    | line\n  where\n    | x\nend\n";
    let source = program(&[
        gone,
        &delete_line("zulu"),
        "delete\n  file\n    | g.txt\n  target\n    | line\n  where\n    | one\nend\n",
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            " --> program:3",
            "  |",
            "3 |     | nope.txt",
            "  |       ^^^^^^^^",
            "note: a path is relative to the workspace root",
            "",
            "error: `where` text `zulu` locates no line of f.txt@v1",
            "  --> program:15",
            "   |",
            "15 |     | zulu",
            "   |       ^^^^ no line contains this text",
            "note: the text is literal and case-sensitive",
            "help: write text that one line of the file contains",
            "",
            "error: program rejected with 2 errors; nothing staged",
        ])
    );
}

#[test]
fn overlap_check_is_skipped_when_a_statement_failed() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = program(&[
        &replace_line("bravo", "x"),
        &delete_line("bravo"),
        &delete_line("zulu"),
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `zulu` locates no line of f.txt@v1",
            "  --> program:25",
            "   |",
            "25 |     | zulu",
            "   |       ^^^^ no line contains this text",
            "note: the text is literal and case-sensitive",
            "help: write text that one line of the file contains",
            "",
            SUMMARY_ONE,
        ])
    );
    let source = program(&[&replace_line("bravo", "x"), &delete_line("bravo")]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("change the same line"), "{output}");
}

#[test]
fn a_failing_program_stages_nothing_of_its_valid_statements() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    let source = program(&[&replace_line("alpha", "A"), &delete_line("zulu")]);
    assert_rejected(&mut workspace, &source, 3);
    assert_eq!(text(&workspace, "f.txt"), FOUR);
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], FOUR.as_bytes());
}

#[test]
fn the_carets_mark_the_wrong_text_of_each_kind() {
    assert_marks(
        &delete_line("zulu"),
        3,
        at(&delete_line("zulu"), "where", 0),
        "zulu",
    );
    assert_marks(
        &delete_line("zülu"),
        3,
        at(&delete_line("zülu"), "where", 0),
        "zülu",
    );
    assert_marks(&delete_line("a"), 3, at(&delete_line("a"), "where", 0), "a");
    let missing = "delete\n  file\n    | nope.txt\n  target\n    | line\n  where\n    | x\nend\n";
    assert_marks(missing, 3, at(missing, "file", 0), "nope.txt");
    let several = sub_with_scope("f.txt nope.txt", "  target\n    | all lines\n", "a", 1);
    assert_marks(&several, 3, at(&several, "file", 0) + 1, "nope.txt");
    assert_marks(
        &sub_all("f.txt", "a", "x", 7),
        3,
        at(&sub_all("f.txt", "a", "x", 7), "expect", 0),
        "7",
    );
    assert_marks(
        &sub_all("f.txt", "zulu", "x", 1),
        3,
        at(&sub_all("f.txt", "zulu", "x", 1), "find", 0),
        "zulu",
    );
    assert_marks(
        &sub_all("f.txt", "(", "x", 1),
        3,
        at(&sub_all("f.txt", "(", "x", 1), "find", 0),
        "(",
    );
    let stale = "delete\n  file\n    | f.txt@v9\n  target\n    | lines 3..3\n  first\n    | charlie\n  last\n    | charlie\nend\n";
    assert_marks(stale, 4, at(stale, "file", 0), "@v9");
    let anchor = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 3..3\n  first\n    | charlie\n  last\n    | zulu\nend\n";
    assert_marks(anchor, 3, at(anchor, "last", 0), "zulu");
    let block =
        "delete\n  file\n    | f.txt\n  target\n    | block brace\n  where\n    | charlie\nend\n";
    assert_marks(block, 3, at(block, "target", 0), "brace");
    let destination = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | g.txt\n  place\n    | after line\n  where\n    | zulu\nend\n";
    assert_marks(destination, 3, at(destination, "where", 1), "zulu");
}

#[test]
fn a_destination_where_names_the_to_line_in_the_headline() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let source = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  to\n    | g.txt\n  place\n    | after line\n  where\n    | zulu\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: `where` text `zulu` of `to` locates no line of g.txt@v1",
            "  --> program:13",
            "   |",
            "13 |     | zulu",
            "   |       ^^^^ no line contains this text",
            "note: the text is literal and case-sensitive",
            "help: write text that one line of the file contains",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_path_that_escapes_the_root_has_its_own_reply() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = "delete\n  file\n    | ../x.txt\n  target\n    | line\n  where\n    | x\nend\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: path '../x.txt' escapes workspace root",
            " --> program:3",
            "  |",
            "3 |     | ../x.txt",
            "  |       ^^^^^^^^",
            "note: a path is relative to the workspace root",
            "help: write a path below the workspace root",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_file_that_cannot_load_has_its_own_reply() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("bin.dat"), vec![0xff, 0xfe, 0x00]);
    let source = "delete\n  file\n    | bin.dat\n  target\n    | line\n  where\n    | x\nend\n";
    let response = run(&mut workspace, source);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_eq!(
        response.output,
        reply(&[
            "error: file bin.dat cannot be loaded",
            " --> program:3",
            "  |",
            "3 |     | bin.dat",
            "  |       ^^^^^^^",
            "note: bin.dat is not valid UTF-8",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_stale_version_gives_the_headline_the_viewport_and_the_help() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = "delete\n  file\n    | f.txt@v9\n  target\n    | lines 3..3\n  first\n    | charlie\n  last\n    | charlie\nend\n";
    let output = assert_rejected(&mut workspace, source, 4);
    assert_eq!(
        output,
        reply(&[
            "error: CONFLICT f.txt@v1: requested version v9 is newer than current v1",
            " --> program:3",
            "  |",
            "3 |     | f.txt@v9",
            "  |            ^^^",
            "note: the lines of the file now",
            "f.txt@v1  1..4 (4/4 lines)",
            "1|alpha",
            "2|bravo",
            "3|charlie",
            "4|delta",
            "help: write the statement again from these lines, with the version in the header",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_conflict_with_an_earlier_transaction_names_it_in_the_headline() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let other = "replace\n  file\n    | f.txt\n  target\n    | line\n  where\n    | bravo\n  with\n    | BRAVO\nend\n";
    let (response, _) = workspace.exec(other, "other", "same line", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = "delete\n  file\n    | f.txt@v1\n  target\n    | lines 2..3\n  first\n    | bravo\n  last\n    | charlie\nend\n";
    let response = run(&mut workspace, source);
    assert_eq!(response.exit_code, 4, "{}", response.output);
    let head = "error: CONFLICT f.txt@v2 (tx#1 other)";
    assert!(response.output.starts_with(head), "{}", response.output);
    assert!(
        response
            .output
            .contains("\n  |            ^^^\nnote: the lines of the file now\nf.txt@v2"),
        "{}",
        response.output
    );
    assert_eq!(workspace.tx_log.len(), 1);
}

#[test]
fn a_rejected_program_stages_nothing_and_changes_no_version() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let source = program(&[
        &replace_line("alpha", "A"),
        &delete_line("zulu"),
        "delete\n  file\n    | g.txt\n  target\n    | line\n  where\n    | two\nend\n",
    ]);
    assert_rejected(&mut workspace, &source, 3);
    assert_eq!(text(&workspace, "g.txt"), "one\ntwo\n");
    assert!(workspace.tx_log.is_empty());
}

#[test]
fn sub_rejects_a_replacement_that_names_a_missing_group() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
    let source = sub_all("f.txt", "(foo)", "$2_bar", 1);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: the replacement uses a group that the pattern does not define",
            " --> program:9",
            "  |",
            "9 |     | $2_bar",
            "  |       ^^^^^^ no group `$2_bar`",
            "help: define the group in the pattern, or write `$$` for a literal dollar sign",
            "",
            SUMMARY_ONE,
        ])
    );
    assert_eq!(text(&workspace, "f.txt"), "foo\n");
    assert_eq!(workspace.buffers[Path::new("f.txt")].version, 1);
}

#[test]
fn sub_rejects_references_that_the_pattern_does_not_define() {
    for with in ["cost $5", "$name", "${1}_$2"] {
        let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
        let output = assert_rejected(&mut workspace, &sub_all("f.txt", "(foo)", with, 1), 3);
        assert!(
            output.starts_with(
                "error: the replacement uses a group that the pattern does not define"
            ),
            "{with}: {output}"
        );
        assert_eq!(text(&workspace, "f.txt"), "foo\n", "{with}");
    }
}

#[test]
fn sub_accepts_references_that_the_pattern_defines_and_plain_dollars() {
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
    for (find, with, expected) in cases {
        let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
        run_ok(&mut workspace, &sub_all("f.txt", find, with, 1));
        assert_eq!(
            text(&workspace, "f.txt"),
            format!("{expected}\n"),
            "{find} {with}"
        );
    }
}

#[test]
fn sub_over_many_lines_stages_one_edit_per_run() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\nx\n")]);
    run_ok(&mut workspace, &sub_all("f.txt", "x", "y", 5));
    assert_eq!(text(&workspace, "f.txt"), "y\ny\ny\ny\ny\n");
    let buffer = &workspace.buffers[Path::new("f.txt")];
    assert_eq!(buffer.version, 2);
    assert_eq!(buffer.history.len(), 1);
}

#[test]
fn sub_runs_split_at_lines_that_do_not_change() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nz\nx\n")]);
    run_ok(&mut workspace, &sub_all("f.txt", "x", "y", 3));
    assert_eq!(text(&workspace, "f.txt"), "y\ny\nz\ny\n");
    let buffer = &workspace.buffers[Path::new("f.txt")];
    assert_eq!(buffer.version, 3);
    assert_eq!(buffer.history.len(), 2);
    let (mut other, _) = setup(&[("f.txt", "x\nX\nx\nX\n")]);
    run_ok(&mut other, &sub_all("f.txt", "(?i)x", "x", 4));
    assert_eq!(text(&other, "f.txt"), "x\nx\nx\nx\n");
    assert_eq!(other.buffers[Path::new("f.txt")].version, 3);
}

#[test]
fn sub_matches_without_change_in_a_run_still_claim_their_lines() {
    let (mut workspace, _) = setup(&[("f.txt", "foo\nfoo2\nFOO\n")]);
    let source = program(&[
        &replace_line("foo2", "other"),
        &sub_all("f.txt", "(?i)foo", "foo", 3),
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("change the same line, f.txt:2"), "{output}");
}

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
        let (response, _) = workspace.exec(&delete_line("target"), "agent", "", false);
        assert_eq!(response.exit_code, 0, "{}", response.output);
        let bytes = workspace.buffers[Path::new("f.txt")].to_bytes();
        assert_eq!(String::from_utf8(bytes).unwrap(), "x\ny\n", "{later:?}");
    }
}

#[test]
fn exec_reads_each_distinct_file_once() {
    let (mut workspace, reads) = logged(&[("f.txt", WORDS), ("g.txt", WORDS)], None);
    let source = program(&[
        &replace_line("alpha", "A"),
        &delete_line("bravo"),
        &insert_line("after", "charlie", "c2"),
        &sub_all("g.txt", "echo", "E", 1),
        &sub_all("f.txt g.txt", "golf", "G", 2),
    ]);
    let (response, _) = workspace.exec(&source, "agent", "", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let mut paths = reads.lock().unwrap().clone();
    paths.sort();
    assert_eq!(paths, [PathBuf::from("f.txt"), PathBuf::from("g.txt")]);
}

#[test]
fn empty_file_takes_an_insert_before_first_and_one_after_last() {
    let both = ["before first line", "after last line"];
    for order in [both, [both[1], both[0]]] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let mut parts = Vec::new();
        for place in order {
            let word = place.split(' ').next().unwrap();
            parts.push(format!(
                "insert\n  file\n    | f.txt\n  place\n    | {place}\n  with\n    | {word}\nend\n"
            ));
        }
        run_ok(&mut workspace, &program(&refs(&parts)));
        assert_eq!(text(&workspace, "f.txt"), "before\nafter\n", "{order:?}");
    }
}

#[test]
fn empty_file_rejects_two_inserts_at_the_same_end() {
    for place in ["before first line", "after last line"] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let one =
            format!("insert\n  file\n    | f.txt\n  place\n    | {place}\n  with\n    | a\nend\n");
        let other = one.replace("    | a\n", "    | b\n");
        let output = assert_rejected(&mut workspace, &program(&[&one, &other]), 3);
        assert!(output.contains("add lines at the same place"), "{output}");
    }
}

#[test]
fn sub_rejects_two_spellings_of_one_path() {
    let (mut workspace, _) = logged(&[("f.txt", WORDS)], None);
    let source = sub_all("f.txt ./f.txt", "alpha", "A", 2);
    let (response, _) = workspace.exec(&source, "agent", "", false);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert!(
        response.output.contains("path named twice"),
        "{}",
        response.output
    );
    assert!(workspace.tx_log.is_empty());
}

#[test]
fn report_names_the_real_line_of_an_insert_merged_into_an_empty_file() {
    let both = ["before first line", "after last line"];
    for order in [both, [both[1], both[0]]] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let mut parts = Vec::new();
        for place in order {
            let word = place.split(' ').next().unwrap();
            parts.push(format!(
                "insert\n  file\n    | f.txt\n  place\n    | {place}\n  with\n    | {word}\nend\n"
            ));
        }
        let output = run_ok(&mut workspace, &program(&refs(&parts))).output;
        for (index, place) in order.iter().enumerate() {
            let line = 1 + index * 8;
            let span = if place.starts_with("before") {
                "1..1"
            } else {
                "2..2"
            };
            let expected = format!("line {line}: insert f.txt@v2 {span} (+1)");
            assert!(output.contains(&expected), "{order:?}: {output}");
        }
    }
}

#[test]
fn exec_diff_keeps_bom_on_line_one_for_git_apply() {
    let (mut workspace, _disk) = setup(&[("f.txt", "\u{FEFF}alpha\nbravo\n")]);
    let (response, _) = workspace.exec(&replace_line("bravo", "BRAVO"), "agent", "bom", true);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert!(
        response.output.contains(" \u{FEFF}alpha\n-bravo\n+BRAVO\n"),
        "diff was:\n{}",
        response.output
    );
}

fn region(verb: &str, from: &str, until: &str, rest: &str) -> String {
    format!(
        "{verb}\n  file\n    | f.txt\n  target\n    | region\n{}{}{rest}end\n",
        field("from", from),
        field("until", until),
    )
}

#[test]
fn region_runs_from_the_from_line_to_above_the_until_line() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    run_ok(&mut workspace, &region("delete", "bravo", "echo", ""));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\necho\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn region_until_is_the_first_match_below_the_from_line() {
    let doc = "## A\none\n## B\ntwo\n## C\n";
    let (mut workspace, _) = setup(&[("f.txt", doc)]);
    run_ok(&mut workspace, &region("delete", "## B", "## ", ""));
    assert_eq!(text(&workspace, "f.txt"), "## A\none\n## C\n");
}

#[test]
fn region_is_one_line_when_until_is_the_next_line() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = region("replace", "charlie", "delta", "  with\n    | CHARLIE\n");
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nbravo\nCHARLIE\ndelta\necho\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn region_moves_and_scopes_a_sub() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let moved = region(
        "move",
        "bravo",
        "delta",
        "  to\n    | f.txt\n  place\n    | after last line\n",
    );
    let sub = "sub\n  file\n    | f.txt\n  target\n    | region\n  from\n    | echo\n  until\n    | hotel\n  find\n    | o\n  with\n    | 0\n  expect\n    | 4\nend\n";
    run_ok(&mut workspace, &program(&[&moved, sub]));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ndelta\nech0\nf0xtr0t\ng0lf\nhotel\nbravo\ncharlie\n"
    );
}

#[test]
fn insert_after_a_region_lands_above_the_until_line() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "insert\n  file\n    | f.txt\n  place\n    | after region\n  from\n    | bravo\n  until\n    | delta\n  with\n    | new\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nbravo\ncharlie\nnew\ndelta\necho\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn region_from_must_locate_exactly_one_line() {
    let (mut workspace, _) = setup(&[("f.txt", "one a\ntwo\nthree a\nend\n")]);
    let output = assert_rejected(&mut workspace, &region("delete", "a", "end", ""), 3);
    assert!(
        output.starts_with("error: `from` text `a` locates 2 lines of f.txt@v1\n"),
        "{output}"
    );
    let output = assert_rejected(&mut workspace, &region("delete", "nothing", "end", ""), 3);
    assert!(
        output.starts_with("error: `from` text `nothing` locates no line of f.txt@v1\n"),
        "{output}"
    );
}

#[test]
fn region_until_above_the_from_line_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let output = assert_rejected(&mut workspace, &region("delete", "echo", "bravo", ""), 3);
    assert_eq!(
        output,
        reply(&[
            "error: `until` text `bravo` locates no line below line 5 of f.txt@v1",
            " --> program:9",
            "  |",
            "9 |     | bravo",
            "  |       ^^^^^ no line below the `from` line contains this text",
            "note: these lines contain it, but they are not below line 5",
            "2|bravo",
            "help: write text that a line below line 5 contains",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn region_until_in_no_line_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let output = assert_rejected(&mut workspace, &region("delete", "echo", "zulu", ""), 3);
    assert!(
        output.starts_with("error: `until` text `zulu` locates no line below line 5 of f.txt@v1\n"),
        "{output}"
    );
    assert!(
        output.contains("note: the text is literal and case-sensitive"),
        "{output}"
    );
}

const QUERY: &str = "fn query() {\n    let a = 1;\n    let b = 2;\n}\n\nfn other() {}\n";
const BOB_ADDS_C: &str = "replace\n  file\n    | f.rs\n  target\n    | line\n  where\n    |     let a = 1;\n  with\n    |     let a = 1;\n    |     let c = 3;\nend\n";
const BODY_FROM_V1: &str = "replace\n  file\n    | f.rs\n  target\n    | block brace\n  where\n    | fn query() {\n  with\n    | fn query() {\n    |     let a = 1;\n    |     let b = 20;\n    | }\nend\n";

fn peek_all(workspace: &mut Workspace<MemStore>, actor: &str) {
    let (response, _) = workspace.peek("f.rs", None, None, None, actor);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn an_anchored_edit_conflicts_with_another_actors_edit_since_the_actors_read() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    peek_all(&mut workspace, "alice");
    assert_eq!(workspace.exec(BOB_ADDS_C, "bob", "c", false).0.exit_code, 0);

    let (stale, _) = workspace.exec(BODY_FROM_V1, "alice", "b", false);
    assert_eq!(stale.exit_code, 4, "{}", stale.output);
    assert!(stale.output.contains("tx#1 bob"), "{}", stale.output);
    assert!(
        stale.output.contains("since your last read at v1"),
        "{}",
        stale.output
    );
    assert!(text(&workspace, "f.rs").contains("    let c = 3;\n"));

    // After a new read the edit is a choice, so it goes through.
    peek_all(&mut workspace, "alice");
    assert_eq!(
        workspace
            .exec(BODY_FROM_V1, "alice", "b", false)
            .0
            .exit_code,
        0
    );
}

#[test]
fn an_anchored_edit_without_a_read_checks_from_the_loaded_version() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    assert_eq!(workspace.exec(BOB_ADDS_C, "bob", "c", false).0.exit_code, 0);
    let (stale, _) = workspace.exec(BODY_FROM_V1, "alice", "b", false);
    assert_eq!(stale.exit_code, 4, "{}", stale.output);
    assert!(stale.output.contains("tx#1 bob"), "{}", stale.output);
}

#[test]
fn an_anchored_edit_ignores_own_edits_and_edits_outside_the_target() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    peek_all(&mut workspace, "alice");
    assert_eq!(
        workspace.exec(BOB_ADDS_C, "alice", "c", false).0.exit_code,
        0
    );
    let far = "replace\n  file\n    | f.rs\n  target\n    | line\n  where\n    | fn other() {}\n  with\n    | fn other() { 1 }\nend\n";
    assert_eq!(workspace.exec(far, "bob", "far", false).0.exit_code, 0);

    let (response, _) = workspace.exec(BODY_FROM_V1, "alice", "b", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

const FUNC: &str = "def f():\n    a = 1\n    b = 2\n    return a + b\n\nx = 1\ny = 2\n";
const REWRITE_FUNC: &str = "replace\n  file\n    | f.py\n  target\n    | block indent\n  where\n    | def f():\n  with\n    | def f():\n    |     a = 1\n    |     b = 2\n    |     return a + b + 1\nend\n";

fn delete_in_func(word: &str) -> String {
    format!("delete\n  file\n    | f.py\n  target\n    | line\n  where\n    | {word}\nend\n")
}

#[test]
fn a_block_edit_conflicts_with_the_deletion_of_its_last_line() {
    let (mut workspace, _) = setup(&[("f.py", FUNC)]);
    let (response, _) = workspace.peek("f.py", None, None, None, "alice");
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = delete_in_func("return a + b");
    assert_eq!(workspace.exec(&source, "bob", "cut", false).0.exit_code, 0);

    let (stale, _) = workspace.exec(REWRITE_FUNC, "alice", "grow", false);
    assert_eq!(stale.exit_code, 4, "{}", stale.output);
    assert!(stale.output.contains("tx#1 bob"), "{}", stale.output);
    assert!(!text(&workspace, "f.py").contains("return"));
}

#[test]
fn a_block_edit_ignores_a_deletion_two_lines_below_the_block() {
    let (mut workspace, _) = setup(&[("f.py", FUNC)]);
    let (response, _) = workspace.peek("f.py", None, None, None, "alice");
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = delete_in_func("y = 2");
    assert_eq!(workspace.exec(&source, "bob", "cut", false).0.exit_code, 0);

    let (response, _) = workspace.exec(REWRITE_FUNC, "alice", "grow", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_find_hit_counts_as_a_read() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    assert_eq!(workspace.exec(BOB_ADDS_C, "bob", "c", false).0.exit_code, 0);
    let (found, _) = workspace.find("let", &[], 50, "alice");
    assert!(found.output.contains("f.rs@v2"), "{}", found.output);
    let (response, _) = workspace.exec(BODY_FROM_V1, "alice", "b", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_version_in_file_checks_an_anchored_edit_from_that_version() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    peek_all(&mut workspace, "alice");
    assert_eq!(workspace.exec(BOB_ADDS_C, "bob", "c", false).0.exit_code, 0);
    peek_all(&mut workspace, "alice");
    let from_v1 = BODY_FROM_V1.replace("| f.rs\n", "| f.rs@v1\n");
    let (stale, _) = workspace.exec(&from_v1, "alice", "b", false);
    assert_eq!(stale.exit_code, 4, "{}", stale.output);
    assert!(stale.output.contains("tx#1 bob"), "{}", stale.output);
    assert!(
        stale.output.contains("since v1, the version in `file`"),
        "{}",
        stale.output
    );
    // Without the version, the edit checks from the read at v2.
    let (response, _) = workspace.exec(BODY_FROM_V1, "alice", "b", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_version_in_file_ignores_own_edits() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    assert_eq!(
        workspace.exec(BOB_ADDS_C, "alice", "c", false).0.exit_code,
        0
    );
    let from_v1 = BODY_FROM_V1.replace("| f.rs\n", "| f.rs@v1\n");
    let (response, _) = workspace.exec(&from_v1, "alice", "b", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_version_in_file_checks_the_located_lines_of_an_insert_and_a_sub() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    assert_eq!(workspace.exec(BOB_ADDS_C, "bob", "c", false).0.exit_code, 0);
    let insert = "insert\n  file\n    | f.rs@v1\n  place\n    | after line\n  where\n    |     let a = 1;\n  with\n    |     let d = 4;\nend\n";
    let sub = "sub\n  file\n    | f.rs@v1\n  target\n    | all lines\n  find\n    | query\n  with\n    | ask\n  expect\n    | 1\nend\n";
    for source in [insert, sub] {
        let (stale, _) = workspace.exec(source, "alice", "x", false);
        assert_eq!(stale.exit_code, 4, "{}", stale.output);
        assert!(stale.output.contains("tx#1 bob"), "{}", stale.output);
    }
    // Without a version, an insert has no read check.
    let unversioned = insert.replace("f.rs@v1", "f.rs");
    let (response, _) = workspace.exec(&unversioned, "alice", "d", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_version_newer_than_the_file_is_a_conflict_for_every_target() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let delete =
        "delete\n  file\n    | f.txt@v9\n  target\n    | line\n  where\n    | charlie\nend\n";
    let edge = "insert\n  file\n    | f.txt@v9\n  place\n    | after last line\n  with\n    | india\nend\n";
    for source in [delete, edge] {
        let output = assert_rejected(&mut workspace, source, 4);
        assert!(
            output.starts_with(
                "error: CONFLICT f.txt@v1: requested version v9 is newer than current v1\n"
            ),
            "{output}"
        );
    }
}

fn three_files() -> (Workspace<MemStore>, Disk) {
    setup(&[
        ("a.txt", "one\nmark\n"),
        ("b.txt", "mark\nx\n"),
        ("c.txt", "y\nmark\nz\n"),
    ])
}

fn many_files(verb: &str, rest: &str) -> String {
    format!("{verb}\n{}{rest}end\n", files_field("a.txt b.txt c.txt"))
}

fn ok_lines(response: &Response) -> usize {
    response
        .output
        .lines()
        .filter(|row| row.starts_with("OK "))
        .count()
}

#[test]
fn replace_runs_once_for_each_listed_file() {
    let (mut workspace, _) = three_files();
    let source = many_files(
        "replace",
        "  target\n    | line\n  where\n    | mark\n  with\n    | MARK\n",
    );
    let response = run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "a.txt"), "one\nMARK\n");
    assert_eq!(text(&workspace, "b.txt"), "MARK\nx\n");
    assert_eq!(text(&workspace, "c.txt"), "y\nMARK\nz\n");
    assert_eq!(ok_lines(&response), 3, "{}", response.output);
    assert_eq!(workspace.tx_log.len(), 1);
}

#[test]
fn delete_runs_once_for_each_listed_file() {
    let (mut workspace, _) = three_files();
    let source = many_files("delete", "  target\n    | line\n  where\n    | mark\n");
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "a.txt"), "one\n");
    assert_eq!(text(&workspace, "b.txt"), "x\n");
    assert_eq!(text(&workspace, "c.txt"), "y\nz\n");
}

#[test]
fn insert_runs_once_for_each_listed_file() {
    let (mut workspace, _) = three_files();
    let source = many_files(
        "insert",
        "  place\n    | after line\n  where\n    | mark\n  with\n    | new\n",
    );
    let response = run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "a.txt"), "one\nmark\nnew\n");
    assert_eq!(text(&workspace, "b.txt"), "mark\nnew\nx\n");
    assert_eq!(text(&workspace, "c.txt"), "y\nmark\nnew\nz\n");
    assert_eq!(ok_lines(&response), 3, "{}", response.output);
}

#[test]
fn sub_counts_every_file_of_the_statement_together() {
    let (mut workspace, _) = three_files();
    let source = sub_all("a.txt b.txt c.txt", "mark", "MARK", 3);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "b.txt"), "MARK\nx\n");
    assert_eq!(text(&workspace, "c.txt"), "y\nMARK\nz\n");
    let (mut workspace, _) = three_files();
    let wrong = sub_all("a.txt b.txt c.txt", "mark", "MARK", 2);
    let output = assert_rejected(&mut workspace, &wrong, 3);
    assert!(
        output.starts_with("error: the pattern has 3 matches, not 2\n"),
        "{output}"
    );
}

#[test]
fn one_file_that_does_not_match_fails_the_whole_program() {
    let (mut workspace, _) = setup(&[
        ("a.txt", "one\nmark\n"),
        ("b.txt", "nothing\n"),
        ("c.txt", "mark\n"),
    ]);
    let source = many_files(
        "replace",
        "  target\n    | line\n  where\n    | mark\n  with\n    | MARK\n",
    );
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(
        output.starts_with(
            "error: `where` text `mark` locates no line of b.txt@v1\n --> program:9\n"
        ),
        "{output}"
    );
    assert_eq!(text(&workspace, "a.txt"), "one\nmark\n");
    assert_eq!(text(&workspace, "c.txt"), "mark\n");
}

#[test]
fn one_file_with_two_matches_fails_the_whole_program_and_names_it() {
    let (mut workspace, _) = setup(&[("a.txt", "mark\n"), ("b.txt", "mark\nmark\n")]);
    let source = format!(
        "delete\n{}  target\n    | line\n  where\n    | mark\nend\n",
        files_field("a.txt b.txt")
    );
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(
        output.starts_with("error: `where` text `mark` locates 2 lines of b.txt@v1\n"),
        "{output}"
    );
}

#[test]
fn a_missing_file_in_the_list_is_named_with_its_own_line() {
    let (mut workspace, _) = setup(&[("a.txt", "mark\n")]);
    let source = format!(
        "delete\n{}  target\n    | line\n  where\n    | mark\nend\n",
        files_field("a.txt nope.txt")
    );
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(
        output.starts_with("error: file nope.txt does not exist\n --> program:4\n"),
        "{output}"
    );
}

#[test]
fn a_path_listed_twice_is_rejected() {
    let (mut workspace, _) = setup(&[("a.txt", "mark\n")]);
    let source = format!(
        "delete\n{}  target\n    | line\n  where\n    | mark\nend\n",
        files_field("a.txt a.txt")
    );
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(
        output.starts_with("error: path named twice\n --> program:4\n"),
        "{output}"
    );
}

#[test]
fn move_takes_one_source_file() {
    let (mut workspace, _) = three_files();
    let source = format!(
        "move\n{}  target\n    | line\n  where\n    | mark\n  to\n    | c.txt\n  place\n    | after last line\nend\n",
        files_field("a.txt b.txt")
    );
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("one source file"), "{output}");
}

fn replace_block(file: &str, with: &str) -> String {
    let lines: String = with
        .lines()
        .map(|line| ["    | ", line, "\n"].concat())
        .collect();
    format!(
        "replace\n  file\n    | {file}\n  target\n    | line\n  where\n    | let x\n  with\n{lines}end\n"
    )
}

#[test]
fn replace_with_the_right_indent_has_no_note() {
    let (mut workspace, _) = setup(&[("f.rs", "fn main() {\n    let x = 1;\n}\n")]);
    let source = replace_block("f.rs", "    let y = 2;\n    let z = 3;\n");
    let response = run_ok(&mut workspace, &source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn main() {\n    let y = 2;\n    let z = 3;\n}\n"
    );
}

fn insert_with(file: &str, place: &str, with: &[&str]) -> String {
    let lines: String = with
        .iter()
        .map(|line| ["    | ", *line, "\n"].concat())
        .collect();
    format!("insert\n  file\n    | {file}\n{place}  with\n{lines}end\n")
}

#[test]
fn insert_keeps_spaces_with_no_tab_after_them() {
    // Usage text inside a Go raw string, in a file indented with tabs.
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\tv := 1\n\tu := `\n  -a\n`\n}\n")]);
    let after_a = "  place\n    | after line\n  where\n    | -a\n";
    let source = insert_with("f.go", after_a, &["    -b"]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.go"),
        "func f() {\n\tv := 1\n\tu := `\n  -a\n    -b\n`\n}\n"
    );
}

#[track_caller]
fn assert_insert_unchanged(content: &str, place: &str, with: &[&str], expected: &str) {
    let (mut workspace, _) = setup(&[("f.txt", content)]);
    let response = run_ok(&mut workspace, &insert_with("f.txt", place, with));
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(text(&workspace, "f.txt"), expected);
}

#[test]
fn insert_keeps_lines_that_already_have_the_reference_indent() {
    let place = "  place\n    | before line\n  where\n    | b()\n";
    assert_insert_unchanged(
        "f() {\n    b()\n}\n",
        place,
        &["    a()"],
        "f() {\n    a()\n    b()\n}\n",
    );
}

#[test]
fn insert_after_an_opener_keeps_the_deeper_lines() {
    let place = "  place\n    | after line\n  where\n    | def f():\n";
    assert_insert_unchanged(
        "def f():\n    pass\n",
        place,
        &["    x = 1"],
        "def f():\n    x = 1\n    pass\n",
    );
}

#[test]
fn insert_trusts_a_writer_who_gives_another_indent() {
    let place = "  place\n    | before line\n  where\n    | b()\n";
    assert_insert_unchanged(
        "f() {\n    b()\n}\n",
        place,
        &["  a()"],
        "f() {\n  a()\n    b()\n}\n",
    );
}

#[test]
fn insert_at_the_file_edges_keeps_no_indent_lines() {
    assert_insert_unchanged(
        "    a\n    b\n",
        "  place\n    | before first line\n",
        &["x"],
        "x\n    a\n    b\n",
    );
    assert_insert_unchanged(
        "    a\n    b\n",
        "  place\n    | after last line\n",
        &["x"],
        "    a\n    b\nx\n",
    );
}

#[test]
fn insert_next_to_a_line_with_no_indent_keeps_the_lines() {
    let place = "  place\n    | before line\n  where\n    | b()\n";
    assert_insert_unchanged("a()\nb()\n", place, &["x()"], "a()\nx()\nb()\n");
}

#[test]
fn move_keeps_its_lines_next_to_an_indented_line() {
    let (mut workspace, _) = setup(&[("f.txt", "top\nf() {\n    b()\n}\n")]);
    let source = "move\n  file\n    | f.txt\n  target\n    | line\n  where\n    | top\n  to\n    | f.txt\n  place\n    | before line\n  where\n    | b()\nend\n";
    let response = run_ok(&mut workspace, source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(text(&workspace, "f.txt"), "f() {\ntop\n    b()\n}\n");
}

#[test]
fn an_insert_of_raw_tab_lines_is_staged_when_its_depth_fits_the_place() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert\n  file\n    | f.go\n  place\n    | after line\n  where\n    | a()\n  with\n    | \tb()\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.go"), "func f() {\n\ta()\n\tb()\n}\n");
}

#[test]
fn an_insert_of_raw_tab_lines_before_a_line_keeps_the_depth_of_that_line() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert\n  file\n    | f.go\n  place\n    | before line\n  where\n    | a()\n  with\n    | \tif x {\n    | \t\tb()\n    | \t}\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.go"),
        "func f() {\n\tif x {\n\t\tb()\n\t}\n\ta()\n}\n"
    );
}

#[test]
fn an_insert_of_raw_tab_lines_after_an_opener_may_go_one_tab_deeper() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n}\n")]);
    let source = "insert\n  file\n    | f.go\n  place\n    | after line\n  where\n    | func f() {\n  with\n    | \tb()\nend\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.go"), "func f() {\n\tb()\n}\n");
}

const SLIP_PLACE: &str = "  place\n    | after line\n  where\n    | a();\n";

#[test]
fn insert_keeps_mixed_white_space_and_does_not_slip() {
    // A tab in the leading white space is not a space-only indent, so the
    // space-slip rule leaves the line as written.
    let (mut workspace, _) = setup(&[("f.rs", "a\n    b\n")]);
    let source = "insert\n  file\n    | f.rs\n  place\n    | before line\n  where\n    | b\n  with\n    |   \tc\nend\n";
    let response = run_ok(&mut workspace, source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(text(&workspace, "f.rs"), "a\n  \tc\n    b\n");
}

#[test]
fn insert_keeps_the_depth_when_two_spaces_may_be_a_nesting_step() {
    // Two spaces past a line that opens a block, in a file indented by four.
    assert_insert_unchanged(
        "fn f() {\n    a();\n}\n",
        "  place\n    | after line\n  where\n    | fn f() {\n",
        &["  b();"],
        "fn f() {\n  b();\n    a();\n}\n",
    );
    // A file indented by two: two spaces are a normal step.
    assert_insert_unchanged(
        "a:\n  b: 1\n  c: 2\n",
        "  place\n    | after line\n  where\n    | b: 1\n",
        &["    d: 3"],
        "a:\n  b: 1\n    d: 3\n  c: 2\n",
    );
    // One new line has less indent than the shift would remove.
    assert_insert_unchanged(
        "fn f() {\n    a();\n}\n",
        SLIP_PLACE,
        &["      b();", "c();"],
        "fn f() {\n    a();\n      b();\nc();\n}\n",
    );
}

#[test]
fn insert_keeps_a_key_that_lines_up_with_a_list_item_name() {
    // Six spaces line up with the text of a list item at four, not a slip.
    assert_insert_unchanged(
        "tasks:\n    - name: start\n",
        "  place\n    | after line\n  where\n    | - name: start\n",
        &["      become: true"],
        "tasks:\n    - name: start\n      become: true\n",
    );
}

#[test]
fn insert_keeps_a_block_scalar_line_in_a_file_with_a_six_space_indent() {
    // Six spaces are no multiple of four, so the file is not indented by four.
    assert_insert_unchanged(
        "tasks:\n    - name: start\n      command: >\n        echo one\n",
        "  place\n    | after line\n  where\n    | command: >\n",
        &["        echo two"],
        "tasks:\n    - name: start\n      command: >\n        echo two\n        echo one\n",
    );
}

#[test]
fn rejection_names_the_line_of_the_text_after_files_were_joined() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", WORDS)]);
    let program = "replace\n  file\n    | f.txt\n    | g.txt\n  target\n    | line\n  where\n    | nomatch\n  with\n    | x\nend\n";
    let output = assert_rejected(&mut workspace, program, 3);
    assert!(output.contains(" --> program:8\n"), "{output}");
    assert!(output.contains("8 |     | nomatch"), "{output}");
}

#[test]
fn rejection_names_the_line_of_the_text_after_a_line_was_dropped() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let program = "sub\n  file\n    | f.txt\n  target\n    | all lines\n  find\n    | alpha\n  with\n    | z\n  expect\n    | 5\nend\n";
    let output = assert_rejected(&mut workspace, program, 3);
    assert!(output.contains(" --> program:11\n"), "{output}");
    assert!(output.contains("11 |     | 5"), "{output}");
}
