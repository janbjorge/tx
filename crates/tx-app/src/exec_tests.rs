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
        "replace {{\n  file {{ f.txt }}\n  target {{ line }}\n  where {{ {word} }}\n  with {{ {with} }}\n}}\n"
    )
}

fn delete_line(word: &str) -> String {
    format!(
        "delete {{\n  file {{ f.txt }}\n  target {{ line }}\n{}}}\n",
        field("where", word)
    )
}

fn insert_line(side: &str, word: &str, with: &str) -> String {
    format!(
        "insert {{\n  file {{ f.txt }}\n  place {{ {side} line }}\n  where {{ {word} }}\n  with {{ {with} }}\n}}\n"
    )
}

fn program(parts: &[&str]) -> String {
    parts.join("\n")
}

/// True when the one-line form cannot hold the value: it ends with white
/// space.
fn needs_block(value: &str) -> bool {
    value.ends_with([' ', '\t'])
}

/// One field in its canonical form: one line when the value allows it.
fn field(name: &str, value: &str) -> String {
    if needs_block(value) {
        format!("  {name} {{\n    {value}\n  }}\n")
    } else if value.is_empty() {
        format!("  {name} {{ }}\n")
    } else {
        format!("  {name} {{ {value} }}\n")
    }
}

/// The `file` field of paths that a space separates.
fn files_field(files: &str) -> String {
    let paths: Vec<&str> = files.split(' ').collect();
    if let [only] = paths[..] {
        return field("file", only);
    }
    format!("  file {{\n    {}\n  }}\n", paths.join("\n    "))
}

fn sub_all(files: &str, find: &str, with: &str, expect: usize) -> String {
    format!(
        "sub {{\n{}  target {{ all lines }}\n{}{}  expect {{ {expect} }}\n}}\n",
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
    assert_rejected(&mut workspace, &replace_line("no such word", "x"), 2);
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
    let source = "move {\n  file { pipeline.py }\n  target { block indent }\n  where { def parse_kv_pairs( }\n  to {\n    file { parsers.py }\n    place { after last line }\n  }\n}\n\nsub {\n  file { pipeline.py }\n  target { all lines }\n  find { ^(from parsers import .*)$ }\n  with { $1, parse_kv_pairs }\n  expect { 1 }\n}\n";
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
    let source = "replace {\n  file { pricing.py@v1 }\n  target { lines 2..4 }\n  first { taxed = }\n  last { return discounted }\n  with {\n        clamped = min(discount_pct, 100.0)\n        return round(clamped, 2)\n  }\n}\n";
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
    let source = "delete {\n  file { legacy.py }\n  target { block indent }\n  where { def _old_helper( }\n}\n\ninsert {\n  file { parsers.py }\n  place { after line }\n  where { import csv }\n  with { import json }\n}\n";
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
        "sub {\n  file { client.py }\n  target { block indent }\n  where { def fetch_user( }\n  find { timeout=5 }\n  with { timeout=15 }\n  expect { 1 }\n}\n",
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
    let output = assert_rejected(&mut workspace, &source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: delete and replace change the same line, f.txt:2",
            " --> program:8",
            "  |",
            "8 | delete {",
            "  | ^^^^^^^^ this statement",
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
    let output = assert_rejected(&mut workspace, &source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: insert and insert add lines at the same place, f.txt before line 3",
            " --> program:8",
            "  |",
            "8 | insert {",
            "  | ^^^^^^^^ this statement",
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
    let ranged = "delete {\n  file { f.txt }\n  target { lines 2..4 }\n  first { bravo }\n  last { delta }\n}\n";
    let source = program(&[ranged, &insert_line("after", "charlie", "x")]);
    let output = assert_rejected(
        &mut workspace,
        &source.replace("f.txt }\n  target { lines", "f.txt@v1 }\n  target { lines"),
        2,
    );
    assert_eq!(
        output,
        reply(&[
            "error: the place of insert before line 4 of f.txt is inside lines 2..4 of delete",
            " --> program:8",
            "  |",
            "8 | insert {",
            "  | ^^^^^^^^ this statement",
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
    let source = "move {\n  file { f.txt }\n  target { block indent }\n  where { def run( }\n  to {\n    file { f.txt }\n    place { after line }\n    where { a = 1 }\n  }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: move destination in f.txt before line 3 is inside its own source lines 1..3",
            " --> program:1",
            "  |",
            "1 | move {",
            "  | ^^^^^^ this statement",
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
    let source = "move {\n  file { f.txt }\n  target { block indent }\n  where { def run( }\n  to {\n    file { f.txt }\n    place { before line }\n    where { def run( }\n  }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), code);
}

#[test]
fn rejection_emits_conflict_event() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let (response, events) = workspace.exec(&replace_line("nothing", "x"), "agent", "x", false);
    assert_eq!(response.exit_code, 2);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Conflict { path, .. } if path == "f.txt"))
    );
}

#[test]
fn where_with_zero_lines_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let output = assert_rejected(&mut workspace, &replace_line("nothing", "x"), 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { nothing }` locates no line of f.txt@v1",
            " --> program:4",
            "  |",
            "4 |   where { nothing }",
            "  |           ^^^^^^^ no line contains this text",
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
    let output = assert_rejected(&mut workspace, &delete_line("a"), 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { a }` locates 2 lines of f.txt@v1",
            " --> program:4",
            "  |",
            "4 |   where { a }",
            "  |           ^ must locate exactly 1 line",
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
    let output = assert_rejected(&mut workspace, &delete_line("x"), 2);
    assert!(output.starts_with("error: `where { x }` locates 13 lines of f.txt@v1\n"));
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
            .contains("note: tx took line 1 for `where { ## Debugging }`"),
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
    let output = assert_rejected(&mut workspace, &delete_line("a"), 2);
    assert!(output.starts_with("error: `where { a }` locates 3 lines of f.txt@v1\n"));
}

#[test]
fn where_refuses_when_no_line_has_exactly_the_text() {
    let (mut workspace, _) = setup(&[("f.txt", "a b\nc a\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("a"), 2);
    assert!(output.starts_with("error: `where { a }` locates 2 lines of f.txt@v1\n"));
}

#[test]
fn sub_where_takes_the_one_line_with_exactly_the_text() {
    let (mut workspace, _) = setup(&[("f.txt", "x = 1  // old\nx = 1\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  where { x = 1 }\n  find { 1 }\n  with { 2 }\n  expect { 1 }\n}\n";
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
            "delete {{\n  file {{ f.txt }}\n  target {{ block {kind} }}\n  where {{ {locator} }}\n}}\n"
        );
        run_ok(&mut workspace, &source);
        assert_eq!(text(&workspace, "f.txt"), expected, "kind {kind}");
    }
}

#[test]
fn block_error_is_exit_two() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "delete {\n  file { f.txt }\n  target { block brace }\n  where { charlie }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: `block brace` finds no block for `where { charlie }` in f.txt@v1",
            " --> program:3",
            "  |",
            "3 |   target { block brace }",
            "  |                  ^^^^^ no opening '{' found on line 3",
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
    let top = "insert {\n  file { f.txt }\n  place { before first line }\n  with { top }\n}\n";
    let (response, _) = workspace.exec(top, "other", "above", false);
    assert_eq!(response.exit_code, 0);
    let source = "replace {\n  file { f.txt@v1 }\n  target { lines 5..5 }\n  first { echo }\n  last { echo }\n  with { ECHO }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nalpha\nbravo\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
    assert_eq!(workspace.tx_log.len(), 2);
}

const ECHO_SPAN: &str = "replace {\n  file { f.txt }\n  target { lines 5..5 }\n  first { echo }\n  last { echo }\n  with { ECHO }\n}\n";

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
    let top = "insert {\n  file { f.txt }\n  place { before first line }\n  with { top }\n}\n";
    let (response, _) = workspace.exec(top, "other", "above", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let response = run(&mut workspace, ECHO_SPAN);
    assert_eq!(response.exit_code, 2, "{}", response.output);
    assert!(
        response
            .output
            .starts_with("error: `lines N..N` needs a version\n --> program:2\n"),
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
        response.output.contains("  file { f.txt@vN }"),
        "{}",
        response.output
    );
    assert_eq!(marked_text(&response.output), "f.txt");
    assert_eq!(workspace.tx_log.len(), 1);
    assert!(!text(&workspace, "f.txt").contains("ECHO"));

    let versioned = ECHO_SPAN.replace("f.txt }", "f.txt@v1 }");
    run_ok(&mut workspace, &versioned);
    assert_eq!(
        text(&workspace, "f.txt"),
        "top\nalpha\nbravo\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn lines_without_a_version_in_one_program_use_the_pre_program_lines() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let drop = "delete {\n  file { f.txt }\n  target { lines 2..2 }\n  first { bravo }\n  last { bravo }\n}\n";
    run_ok(&mut workspace, &program(&[drop, ECHO_SPAN]));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ncharlie\ndelta\nECHO\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn a_move_to_lines_without_a_version_works_on_a_fresh_file() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "one\ntwo\n")]);
    let source = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { g.txt }\n    place { after lines 1..1 }\n    first { one }\n    last { one }\n  }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "g.txt"), "one\nbravo\ntwo\n");
    assert!(!text(&workspace, "f.txt").contains("bravo"));
}

#[test]
fn lines_target_conflicts_with_overlapping_earlier_edit() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let other = "replace {\n  file { f.txt }\n  target { line }\n  where { charlie }\n  with { CHARLIE }\n}\n";
    let (response, _) = workspace.exec(other, "other", "same line", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = "replace {\n  file { f.txt@v1 }\n  target { lines 3..4 }\n  first { charlie }\n  last { delta }\n  with { x }\n}\n";
    let response = run(&mut workspace, source);
    assert_eq!(response.exit_code, 2);
    assert!(
        response
            .output
            .starts_with("error: CONFLICT f.txt@v2 (tx#1 other)"),
        "{}",
        response.output
    );
    assert!(response.output.contains(" --> program:2\n"));
    assert_eq!(marked_text(&response.output), "@v1");
    assert_eq!(workspace.tx_log.len(), 1);
}

#[test]
fn lines_anchor_off_by_one_is_rejected_without_snapping() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "delete {\n  file { f.txt@v1 }\n  target { lines 3..3 }\n  first { delta }\n  last { delta }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: `first { delta }` is not in line 3 of f.txt@v1",
            " --> program:4",
            "  |",
            "4 |   first { delta }",
            "  |           ^^^^^ not in line 3",
            "note: `last { delta }` is not in line 3",
            "note: the checked lines read now",
            "3|charlie",
            "help: write text from these lines, or correct the line numbers",
            "",
            SUMMARY_ONE,
        ])
    );
    let wide = "delete {\n  file { f.txt@v1 }\n  target { lines 3..4 }\n  first { charlie }\n  last { echo }\n}\n";
    let output = assert_rejected(&mut workspace, wide, 2);
    assert!(
        output.starts_with("error: `last { echo }` is not in line 4 of f.txt@v1\n --> program:5\n"),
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
    let source = "delete {\n  file { f.txt@v1 }\n  target { lines 1..1 }\n  first {   indented }\n  last { ted }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "next\n");
}

#[test]
fn newer_version_than_current_is_a_conflict() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "delete {\n  file { f.txt@v9 }\n  target { lines 3..3 }\n  first { charlie }\n  last { charlie }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert!(
        output.starts_with(
            "error: CONFLICT f.txt@v1: requested version v9 is newer than current v1\n --> program:2\n"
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
    let above = "delete {\n  file { f.txt@v1 }\n  target { lines 1..2 }\n  first { alpha }\n  last { bravo }\n}\n";
    let (response, _) = workspace.exec(above, "bob", "trim top", false);
    assert_eq!(response.exit_code, 0);
    let source = "replace {\n  file { f.txt@v1 }\n  target { lines 6..7 }\n  first { foxtrot }\n  last { golf }\n  with { FG }\n}\n";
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
        "sub {\n  file { f.txt }\n  target { all lines }\n  find { name (?P<who>\\w+) }\n  with { ${who}! }\n  expect { 1 }\n}\n",
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "$ 5\nbob!\n");
}

#[test]
fn sub_count_mismatch_names_each_file() {
    let (mut workspace, _) = setup(&[("a.txt", "x\nx\n"), ("b.txt", "x\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 4), 2);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has 3 matches, not 4",
            " --> program:9",
            "  |",
            "9 |   expect { 4 }",
            "  |            ^ found 3: a.txt (2), b.txt (1)",
            "note: the lines with a match",
            "a.txt@v1",
            "1|x",
            "2|x",
            "b.txt@v1",
            "1|x",
            "help: write this if all 3 are intended, or narrow the scope or the pattern",
            "  expect { 3 }",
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
        2,
    );
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in b.txt",
            " --> program:4",
            "  |",
            "4 |     b.txt",
            "  |     ^^^^^ no match in this file",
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
            "  --> program:10",
            "   |",
            "10 |   find { ( }",
            "   |          ^ unclosed group",
            "help: for literal text write",
            "  find { \\( }",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn sub_scope_lines_span() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\nx\n")]);
    let source = "sub {\n  file { f.txt@v1 }\n  target { lines 2..3 }\n  first { x }\n  last { x }\n  find { x }\n  with { y }\n  expect { 2 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x\ny\ny\nx\n");
}

#[test]
fn sub_scope_one_line() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx two\nx\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  where { two }\n  find { x }\n  with { y }\n  expect { 1 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x\ny two\nx\n");
}

#[test]
fn sub_line_without_where_takes_the_one_line_that_find_matches() {
    let (mut workspace, _) = setup(&[("f.txt", "version: 1\nname: x\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  find { ^version: 1$ }\n  with { version: 2 }\n  expect { 1 }\n}\n";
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
    let source = "sub {\n  file { f.txt }\n  target { line }\n  find { x }\n  with { z }\n  expect { 2 }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert!(output.contains("2 lines"), "{output}");
    assert!(output.contains("1|x"), "{output}");
}

#[test]
fn sub_line_without_where_still_checks_expect() {
    let (mut workspace, _) = setup(&[("f.txt", "x x\ny\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  find { x }\n  with { z }\n  expect { 1 }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert!(output.contains("has 2 matches, not 1"), "{output}");
}

#[test]
fn sub_line_with_where_is_unchanged_by_the_find_rule() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx two\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  where { two }\n  find { x }\n  with { y }\n  expect { 1 }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(!response.output.contains("note:"), "{}", response.output);
}

#[test]
fn sub_span_of_one_line_may_leave_out_first_and_last() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\n")]);
    let source = "sub {\n  file { f.txt@v1 }\n  target { lines 2..2 }\n  find { x }\n  with { y }\n  expect { 1 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "x\ny\nx\n");
}

#[test]
fn sub_span_of_two_lines_still_needs_first_and_last() {
    let (mut workspace, _) = setup(&[("f.txt", "x\nx\nx\n")]);
    let source = "sub {\n  file { f.txt@v1 }\n  target { lines 2..3 }\n  find { x }\n  with { y }\n  expect { 2 }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("expected `first`"), "{output}");
}

#[test]
fn sub_line_without_where_refuses_to_drop_the_indent() {
    let (mut workspace, _) = setup(&[("f.txt", "  version: 1\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  find { ^  version: 1$ }\n  with { version: 2 }\n  expect { 1 }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert!(
        output.contains("drops the indent of line 1 of f.txt"),
        "{output}"
    );
}

#[test]
fn sub_line_without_where_accepts_a_with_that_keeps_the_indent() {
    let (mut workspace, _) = setup(&[("f.txt", "  version: 1\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  find { ^  version: 1$ }\n  with {   version: 2 }\n  expect { 1 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "  version: 2\n");
}

#[test]
fn sub_line_without_where_accepts_a_find_that_leaves_the_indent_out() {
    let (mut workspace, _) = setup(&[("f.txt", "\tversion: 1\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  find { version: 1$ }\n  with { version: 2 }\n  expect { 1 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "\tversion: 2\n");
}

#[test]
fn sub_line_with_where_may_still_drop_the_indent() {
    let (mut workspace, _) = setup(&[("f.txt", "  version: 1\n")]);
    let source = "sub {\n  file { f.txt }\n  target { line }\n  where { version }\n  find { ^  version: 1$ }\n  with { version: 2 }\n  expect { 1 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "version: 2\n");
}

#[test]
fn sub_scope_block() {
    let code = "def a():\n    k = 1\n\ndef b():\n    k = 1\n";
    let (mut workspace, _) = setup(&[("f.txt", code)]);
    let source = "sub {\n  file { f.txt }\n  target { block indent }\n  where { def b( }\n  find { k = 1 }\n  with { k = 2 }\n  expect { 1 }\n}\n";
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
    let source = "sub {\n  file { f.txt }\n  target { block indent }\n  where { def save( }\n  find { return None }\n  with { return x }\n  expect { 1 }\n}\n";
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
    let output = assert_rejected(&mut workspace, &source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: sub and replace change the same line, f.txt:2",
            " --> program:8",
            "  |",
            "8 | sub {",
            "  | ^^^^^ this statement",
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
        "insert {\n  file { f.txt }\n  place { before first line }\n  with { top }\n}\n",
    ]);
    run_ok(&mut workspace, &source);
    assert_eq!(text(&workspace, "f.txt"), "top\ny\ny\nz\nend\n");
}

#[test]
fn insert_before_first_and_after_last_line() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source = "insert {\n  file { f.txt }\n  place { before first line }\n  with {\n    top\n\n  }\n}\n\ninsert {\n  file { f.txt }\n  place { after last line }\n  with { end }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "top\n\na\nb\nend\n");
}

#[test]
fn a_blank_value_line_with_the_indent_of_its_block_is_an_empty_line() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source = "insert {\n  file { f.txt }\n  place { after last line }\n  with {\n    def c():\n        pass\n    \n    def d():\n        pass\n  }\n}\n";
    run_ok(&mut workspace, source);
    let expected = "a\nb\ndef c():\n    pass\n\ndef d():\n    pass\n";
    assert_eq!(text(&workspace, "f.txt"), expected);
}

#[test]
fn an_empty_first_or_last_checks_a_line_with_no_text() {
    let (mut workspace, _) = setup(&[("f.txt", "a\n\nb\n \t\nc\n")]);
    let source = "delete {\n  file { f.txt@v1 }\n  target { lines 1..2 }\n  first { a }\n  last { }\n}\n\ndelete {\n  file { f.txt@v1 }\n  target { lines 4..4 }\n  first { }\n  last { }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "b\nc\n");
}

#[test]
fn an_empty_last_on_a_line_with_text_is_refused() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let source =
        "delete {\n  file { f.txt@v1 }\n  target { lines 1..2 }\n  first { a }\n  last { }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    let head = "error: `last { }` stands for a line with no text, not for line 2 of f.txt@v1\n --> program:5\n";
    assert!(output.starts_with(head), "{output}");
}

#[test]
fn an_empty_with_is_one_empty_line_or_an_empty_replacement() {
    let (mut workspace, _) = setup(&[("f.txt", "ax\nb\n")]);
    let source = "insert {\n  file { f.txt }\n  place { after line }\n  where { b }\n  with { }\n}\n\nsub {\n  file { f.txt }\n  target { all lines }\n  find { x }\n  with { }\n  expect { 1 }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.txt"), "a\nb\n\n");
}

#[test]
fn the_help_of_a_pattern_with_a_brace_has_the_one_line_form() {
    let (mut workspace, _) = setup(&[("f.txt", "f() {\n")]);
    let source = sub_all("f.txt", "f() {", "y", 1);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("\n  find { f\\(\\) \\{ }\n"), "{output}");
}

#[test]
fn insert_into_an_empty_file_at_both_places() {
    for place in ["before first line", "after last line"] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let source = format!(
            "insert {{\n  file {{ f.txt }}\n  place {{ {place} }}\n  with {{\n    a\n    b\n  }}\n}}\n"
        );
        run_ok(&mut workspace, &source);
        assert_eq!(text(&workspace, "f.txt"), "a\nb\n", "{place}");
    }
}

#[test]
fn move_across_files_into_an_empty_file() {
    let (mut workspace, _) = setup(&[("a.txt", "one\ntwo\n"), ("b.txt", "")]);
    let source = "move {\n  file { a.txt }\n  target { line }\n  where { one }\n  to {\n    file { b.txt }\n    place { before first line }\n  }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "a.txt"), "two\n");
    assert_eq!(text(&workspace, "b.txt"), "one\n");
}

#[test]
fn move_within_one_file_up_and_down() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let down = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { f.txt }\n    place { after line }\n    where { echo }\n  }\n}\n";
    run_ok(&mut workspace, down);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ncharlie\ndelta\necho\nbravo\nfoxtrot\ngolf\nhotel\n"
    );
    let up = "move {\n  file { f.txt }\n  target { line }\n  where { golf }\n  to {\n    file { f.txt }\n    place { before first line }\n  }\n}\n";
    run_ok(&mut workspace, up);
    assert_eq!(
        text(&workspace, "f.txt"),
        "golf\nalpha\ncharlie\ndelta\necho\nbravo\nfoxtrot\nhotel\n"
    );
}

#[test]
fn two_moves_and_an_edit_in_one_file_are_order_free() {
    let parts = [
        "move {\n  file { f.txt }\n  target { line }\n  where { alpha }\n  to {\n    file { f.txt }\n    place { after last line }\n  }\n}\n"
            .to_string(),
        "move {\n  file { f.txt }\n  target { line }\n  where { hotel }\n  to {\n    file { f.txt }\n    place { before first line }\n  }\n}\n"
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
    let source = "replace {\n  file { f.txt }\n  target { line }\n  where { b }\n  with {\n\n      x | y } \"q\" 'z' {\n    }\n    trail  \n  }\n}\n";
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
    assert!(output.starts_with("error: unknown verb `frobnicate`\n --> program:1\n"));
    assert!(output.ends_with('\n'));
}

#[test]
fn missing_file_is_exit_three() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        &delete_line("alpha"),
        "delete {\n  file { nope.txt }\n  target { line }\n  where { x }\n}\n",
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            " --> program:8",
            "  |",
            "8 |   file { nope.txt }",
            "  |          ^^^^^^^^",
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
        "insert {\n  file { f.txt@v1 }\n  place { before first line }\n  with { top }\n}\n",
    );
    run_ok(
        &mut workspace,
        "insert {\n  file { f.txt@v1 }\n  place { after lines 2..2 }\n  with { new }\n}\n",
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
        "delete {\n  file { my dir/f.txt }\n  target { line }\n  where { alpha }\n}\n",
    );
    assert!(!text(&workspace, "my dir/f.txt").contains("alpha"));
    let source =
        "delete {\n  file { my dir/f.txt nope.txt }\n  target { line }\n  where { x }\n}\n";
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
        "replace {\n  file { g.txt }\n  target { line }\n  where { zzz }\n  with { x }\n}\n",
    ]);
    assert_rejected(&mut workspace, &source, 2);
    assert_eq!(text(&workspace, "f.txt"), WORDS);
}

#[test]
fn one_undo_reverts_the_whole_program_and_the_log_has_one_transaction() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", "q\n")]);
    let source = program(&[
        &replace_line("bravo", "BRAVO"),
        &delete_line("delta"),
        "move {\n  file { f.txt }\n  target { line }\n  where { golf }\n  to {\n    file { g.txt }\n    place { after last line }\n  }\n}\n",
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

const NEW_FILE: &str = "create {\n  file { src/new.txt }\n  with {\n    one\n    two\n  }\n}\n";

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
    let output = assert_rejected(&mut workspace, NEW_FILE, 2);
    assert!(output.contains("src/new.txt exists"), "{output}");
    let (mut workspace, _) = setup(&[]);
    run_ok(&mut workspace, NEW_FILE);
    let response = run(&mut workspace, NEW_FILE);
    assert_eq!(response.exit_code, 2, "{}", response.output);
    assert!(
        response.output.contains("src/new.txt exists"),
        "{}",
        response.output
    );
}

#[test]
fn a_program_that_creates_a_file_does_not_also_edit_it() {
    let (mut workspace, _) = setup(&[]);
    let edit =
        "insert {\n  file { src/new.txt }\n  place { after last line }\n  with { three }\n}\n";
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
        "insert {\n  file { src/new.txt }\n  place { after line }\n  where { one }\n  with { x }\n}\n",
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
        "move {\n  file { a.txt }\n  target { line }\n  where { two }\n  to {\n    file { b.txt }\n    place { after last line }\n  }\n}\n",
        &sub_all("b.txt", "x", "y", 2),
    ]);
    let response = run_ok(&mut workspace, &source);
    assert_eq!(
        response.output,
        "OK tx#1 line 1: move 1 lines a.txt@v2 -> b.txt@v3 3..3\n2|y2\n3|two\n\
         OK tx#1 line 11: sub 2 substitutions in b.txt@v3\n"
    );
    assert_eq!(text(&workspace, "a.txt"), "one\nthree\n");
    assert_eq!(text(&workspace, "b.txt"), "y1\ny2\ntwo\n");
}

#[test]
fn report_ranges_follow_the_edits_above_them() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = program(&[
        "insert {\n  file { f.txt }\n  place { after line }\n  where { alpha }\n  with {\n    n1\n    n2\n  }\n}\n",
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
         OK tx#1 line 11: replace f.txt@v4 6..6 (+1 -1)\n5|charlie\n6|D\n7|echo\n\
         OK tx#1 line 18: delete f.txt@v4 at 8 (-1)\n7|echo\n8|golf\n"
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
                 OK tx#1 line 8: delete f.txt@v3 at 7 (-1)\n";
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
    let output = assert_rejected(&mut workspace, &sub_all("f.txt g.txt", "foo", "foo", 2), 2);
    assert_eq!(
        output,
        reply(&[
            "error: sub changes nothing in f.txt, g.txt",
            " --> program:7",
            "  |",
            "7 |   find { foo }",
            "  |          ^^^ every match is replaced by the same text",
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
    let output = assert_rejected(&mut workspace, &source, 2);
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
    let source = "delete {\n  file { b.txt }\n  target { line }\n  where { red }\n}\n\nreplace {\n  file { a.txt }\n  target { line }\n  where { two }\n  with { 2 }\n}\n";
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
        "help: write this if all {total} are intended, or narrow the scope or the pattern\n  expect {{ {total} }}\n\n{SUMMARY_ONE}\n"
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
        "sub {{\n{}{scope}{}  with {{ x }}\n  expect {{ {expect} }}\n}}\n",
        files_field(files),
        field("find", find),
    )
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
    let output = assert_rejected(&mut workspace, &delete_line("a"), 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { a }` locates 4 lines of f.txt@v1",
            " --> program:4",
            "  |",
            "4 |   where { a }",
            "  |           ^ must locate exactly 1 line",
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
    assert_eq!(response.exit_code, 2);
    assert!(response.output.contains("locates 3 lines of f.txt@v2\n"));
}

#[test]
fn where_with_no_line_and_no_near_line_says_it_is_literal() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &delete_line("zulu"), 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { zulu }` locates no line of f.txt@v1",
            " --> program:4",
            "  |",
            "4 |   where { zulu }",
            "  |           ^^^^ no line contains this text",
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
    let output = assert_rejected(&mut workspace, &delete_line("BRAVO"), 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { BRAVO }` locates no line of f.txt@v1",
            " --> program:4",
            "  |",
            "4 |   where { BRAVO }",
            "  |           ^^^^^ no line contains this text",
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
    let output = assert_rejected(&mut workspace, &delete_line("  spaced out   LINE "), 2);
    assert!(output.contains("a different case or spacing"), "{output}");
    let tail = format!(
        "2|\t Spaced   Out\tline  \nhelp: write the text as the line has it\n\n{SUMMARY_ONE}\n"
    );
    assert!(output.ends_with(&tail), "{output}");
}

#[test]
fn where_near_match_lists_at_most_five_lines() {
    let (mut workspace, _) = setup(&[("f.txt", &"Same\n".repeat(7))]);
    let output = assert_rejected(&mut workspace, &delete_line("SAME"), 2);
    let tail = format!("5|Same\nhelp: write the text as the line has it\n\n{SUMMARY_ONE}\n");
    assert!(output.ends_with(&tail), "{output}");
    assert!(!output.contains("6|"), "{output}");
}

#[test]
fn where_near_match_is_absent_when_no_line_is_close() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &delete_line("brav0"), 2);
    assert!(!output.contains("different case"), "{output}");
    assert!(output.contains("note: the text is literal and case-sensitive\n"));
}

#[test]
fn where_that_is_only_blanks_offers_no_near_lines() {
    let (mut workspace, _) = setup(&[("f.txt", "a\nb\n")]);
    let output = assert_rejected(&mut workspace, &delete_line("   "), 2);
    assert!(
        output.contains("note: the text is literal and case-sensitive\n"),
        "{output}"
    );
    assert!(!output.contains("different case"), "{output}");
}

#[test]
fn reply_line_of_replace_delete_and_insert_fields() {
    let replace_block = "replace {\n  file { f.txt }\n  target { block indent }\n  where { zulu }\n  with { x }\n}\n";
    assert_reply_line(replace_block, 2, 4, "`where { zulu }` locates no line");
    let after = insert_line("after", "zulu", "x");
    assert_reply_line(&after, 2, 4, "`where { zulu }` locates no line");
    let second = program(&[&delete_line("alpha"), &replace_line("zulu", "x")]);
    assert_reply_line(&second, 2, 10, "`where { zulu }` locates no line");
    let brace = "delete {\n  file { f.txt }\n  target { block brace }\n  where { charlie }\n}\n";
    assert_reply_line(
        brace,
        2,
        3,
        "`block brace` finds no block for `where { charlie }`",
    );
    let place = "insert {\n  file { f.txt@v1 }\n  place { after lines 3..3 }\n  first { delta }\n  last { delta }\n  with { x }\n}\n";
    assert_reply_line(
        place,
        2,
        4,
        "`first { delta }` is not in line 3 of f.txt@v1",
    );
    let span = "replace {\n  file { f.txt@v1 }\n  target { lines 2..2 }\n  first { zulu }\n  last { bravo }\n  with { x }\n}\n";
    assert_reply_line(span, 2, 4, "`first { zulu }` is not in line 2");
}

#[test]
fn reply_line_of_a_version_conflict_is_the_file_line() {
    let stale = "delete {\n  file { f.txt@v9 }\n  target { lines 3..3 }\n  first { charlie }\n  last { charlie }\n}\n";
    assert_reply_line(stale, 2, 2, "CONFLICT f.txt@v1");
    let beyond =
        "delete {\n  file { f.txt@v1 }\n  target { lines 9..9 }\n  first { x }\n  last { x }\n}\n";
    assert_reply_line(beyond, 2, 2, "CONFLICT f.txt@v1");
}

#[test]
fn reply_line_of_move_fields() {
    let source = "move {\n  file { f.txt }\n  target { line }\n  where { zulu }\n  to {\n    file { g.txt }\n    place { after last line }\n  }\n}\n";
    assert_reply_line(source, 2, 4, "`where { zulu }` locates no line of f.txt@v1");
    let dest = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { g.txt }\n    place { after line }\n    where { zulu }\n  }\n}\n";
    assert_reply_line(
        dest,
        2,
        8,
        "`where { zulu }` of `to` locates no line of g.txt@v1",
    );
    let span = "move {\n  file { f.txt@v1 }\n  target { lines 2..2 }\n  first { zulu }\n  last { bravo }\n  to {\n    file { g.txt }\n    place { after last line }\n  }\n}\n";
    assert_reply_line(span, 2, 4, "`first { zulu }` is not in line 2 of f.txt@v1");
    let stale = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { g.txt@v9 }\n    place { after lines 1..1 }\n    first { one }\n    last { one }\n  }\n}\n";
    assert_reply_line(stale, 2, 6, "CONFLICT g.txt@v1");
    let mismatch = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { g.txt@v1 }\n    place { after lines 1..1 }\n    first { zulu }\n    last { one }\n  }\n}\n";
    assert_reply_line(
        mismatch,
        2,
        8,
        "`first { zulu }` of `to` is not in line 1 of g.txt@v1",
    );
}

#[test]
fn reply_line_of_a_missing_file_is_the_file_line() {
    let gone = "does not exist\n";
    let source = "move {\n  file { nope.txt }\n  target { line }\n  where { x }\n  to {\n    file { g.txt }\n    place { after last line }\n  }\n}\n";
    assert_reply_line(source, 3, 2, &format!("file nope.txt {gone}"));
    let dest = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { nope.txt }\n    place { after last line }\n  }\n}\n";
    assert_reply_line(dest, 3, 6, &format!("file nope.txt {gone}"));
    let span = "move {\n  file { f.txt@v1 }\n  target { lines 2..2 }\n  first { bravo }\n  last { bravo }\n  to {\n    file { nope.txt }\n    place { after last line }\n  }\n}\n";
    assert_reply_line(span, 3, 7, &format!("file nope.txt {gone}"));
    let many = sub_with_scope("f.txt nope.txt", "  target { all lines }\n", "a", 1);
    assert_reply_line(&many, 3, 4, &format!("file nope.txt {gone}"));
    let escape = "delete {\n  file { ../x.txt }\n  target { line }\n  where { x }\n}\n";
    assert_reply_line(escape, 3, 2, "escapes workspace root");
}

#[test]
fn reply_line_of_sub_fields() {
    let scope_block = sub_with_scope(
        "f.txt",
        "  target { block indent }\n  where { zulu }\n",
        "a",
        1,
    );
    assert_reply_line(&scope_block, 2, 4, "`where { zulu }` locates no line");
    let scope_line = sub_with_scope("f.txt", "  target { line }\n  where { zulu }\n", "a", 1);
    assert_reply_line(&scope_line, 2, 4, "`where { zulu }` locates no line");
    let anchors = "  target { lines 2..3 }\n  first { zulu }\n  last { charlie }\n";
    let scope_span = sub_with_scope("f.txt@v1", anchors, "a", 1);
    assert_reply_line(&scope_span, 2, 4, "`first { zulu }` is not in line 2");
    let counted = sub_with_scope(
        "f.txt@v1",
        "  target { lines 2..3 }\n  first { bravo }\n  last { charlie }\n",
        "a",
        5,
    );
    assert_reply_line(&counted, 2, 8, "the pattern has 2 matches, not 5");
    let one_line = sub_with_scope("f.txt", "  target { line }\n  where { bravo }\n", "a", 3);
    assert_reply_line(&one_line, 2, 7, "the pattern has 1 match, not 3");
    let all = sub_with_scope("f.txt", "  target { all lines }\n", "a", 1);
    assert_reply_line(&all, 2, 6, "the pattern has 5 matches, not 1");
}

#[test]
fn reply_line_of_sub_pattern_and_file_checks() {
    let invalid = sub_with_scope(
        "f.txt",
        "  target { block indent }\n  where { bravo }\n",
        "(",
        1,
    );
    assert_reply_line(
        &invalid,
        3,
        5,
        "the pattern is not a valid regular expression",
    );
    let several = sub_with_scope("f.txt g.txt", "  target { all lines }\n", "alpha", 1);
    assert_reply_line(&several, 2, 4, "the pattern has no match in g.txt");
    let late = program(&[
        &delete_line("alpha"),
        &sub_with_scope("f.txt g.txt", "  target { all lines }\n", "one", 1),
    ]);
    assert_reply_line(&late, 2, 9, "the pattern has no match in f.txt");
    let nothing = "sub {\n  file { f.txt }\n  target { block indent }\n  where { bravo }\n  find { bravo }\n  with { bravo }\n  expect { 1 }\n}\n";
    assert_reply_line(nothing, 2, 5, "sub changes nothing in f.txt");
}

#[test]
fn expect_mismatch_lists_the_lines_with_a_match() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "a", "x", 1), 2);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has 5 matches, not 1",
            " --> program:6",
            "  |",
            "6 |   expect { 1 }",
            "  |            ^ found 5 in f.txt",
            "note: the lines with a match",
            "f.txt@v1",
            "1|alpha",
            "2|bravo",
            "3|charlie",
            "4|delta",
            "help: write this if all 5 are intended, or narrow the scope or the pattern",
            "  expect { 5 }",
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
    assert_eq!(response.exit_code, 2);
    assert_eq!(
        response.output,
        reply(&[
            "error: the pattern has 3 matches, not 1",
            " --> program:6",
            "  |",
            "6 |   expect { 1 }",
            "  |            ^ found 3 in f.txt",
            "note: the lines with a match",
            "f.txt@v2",
            "2|bravo",
            "3|charlie",
            "4|delta",
            "help: write this if all 3 are intended, or narrow the scope or the pattern",
            "  expect { 3 }",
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
        2,
    );
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has 3 matches, not 9",
            "  --> program:10",
            "   |",
            "10 |   expect { 9 }",
            "   |            ^ found 3: a.txt (2), b.txt (1), c.txt (0)",
            "note: the lines with a match",
            "a.txt@v1",
            "1|x",
            "2|x",
            "b.txt@v1",
            "1|x",
            "help: write this if all 3 are intended, or narrow the scope or the pattern",
            "  expect { 3 }",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn expect_listing_cap_is_for_all_files_together() {
    let (mut workspace, _) = setup(&[("a.txt", &"x\n".repeat(8)), ("b.txt", &"x\n".repeat(5))]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 1), 2);
    let tail = format!("b.txt@v1\n1|x\n2|x\n... and 3 more\n{}", expect_tail(13));
    assert!(output.ends_with(&tail), "{output}");
    assert!(output.contains("a.txt@v1\n1|x\n"));
    let (mut workspace, _) = setup(&[("a.txt", &"x\n".repeat(10)), ("b.txt", &"x\n".repeat(2))]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "x", "y", 1), 2);
    let tail = format!("10|x\n... and 2 more\n{}", expect_tail(12));
    assert!(output.ends_with(&tail), "{output}");
    assert!(!output.contains("b.txt@v1"), "{output}");
}

#[test]
fn expect_listing_is_capped_with_one_file() {
    let (mut workspace, _) = setup(&[("f.txt", &"x\n".repeat(13))]);
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "x", "y", 1), 2);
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
    let output = assert_rejected(&mut workspace, &sub_all("f.txt", "zulu", "x", 1), 2);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in f.txt",
            " --> program:4",
            "  |",
            "4 |   find { zulu }",
            "  |          ^^^^ matches nothing",
            "note: `find` is a regular expression and is case-sensitive",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn expect_with_no_match_gives_the_literal_repair() {
    let (mut workspace, _) = setup(&[("h.txt", "call foo(bar)\nfoo(bar) end\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("h.txt", "foo(bar)", "x", 1), 2);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in h.txt",
            " --> program:4",
            "  |",
            "4 |   find { foo(bar) }",
            "  |          ^^^^^^^^ matches nothing as a regular expression",
            "note: the same characters occur 2 times as literal text",
            "help: for literal text write these two fields",
            "  find { foo\\(bar\\) }",
            "  expect { 2 }",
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
    let output = assert_rejected(&mut workspace, &sub_all("a.txt b.txt", "f(x)", "y", 1), 2);
    assert_eq!(
        output,
        reply(&[
            "error: the pattern has no match in a.txt, b.txt",
            " --> program:7",
            "  |",
            "7 |   find { f(x) }",
            "  |          ^^^^ matches nothing as a regular expression",
            "note: the same characters occur 3 times as literal text",
            "help: for literal text write these two fields",
            "  find { f\\(x\\) }",
            "  expect { 3 }",
            "",
            SUMMARY_ONE,
        ])
    );
    let (mut workspace, _) = setup(&[("a.txt", "f(x)\n")]);
    let output = assert_rejected(&mut workspace, &sub_all("a.txt", "f(x)", "y", 1), 2);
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
    let output = assert_rejected(&mut workspace, &sub_all("h.txt", "q.z", "x", 1), 2);
    assert!(output.ends_with(&base), "{output}");
    let output = assert_rejected(&mut workspace, &sub_all("h.txt", "zzz", "x", 1), 2);
    assert!(output.ends_with(&base), "{output}");
    let outside = "a\nb\nfoo(bar)\n";
    let (mut workspace, _) = setup(&[("h.txt", outside)]);
    let scoped = sub_with_scope(
        "h.txt@v1",
        "  target { lines 1..2 }\n  first { a }\n  last { b }\n",
        "foo(bar)",
        1,
    );
    let output = assert_rejected(&mut workspace, &scoped, 2);
    assert!(
        output.starts_with("error: the pattern has no match in h.txt\n --> program:6\n"),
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
            " --> program:4",
            "  |",
            "4 |   find { (bravo }",
            "  |          ^^^^^^ unclosed group",
            "help: for literal text write",
            "  find { \\(bravo }",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn missing_file_says_it_does_not_exist() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = "delete {\n  file { nope.txt }\n  target { line }\n  where { x }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            " --> program:2",
            "  |",
            "2 |   file { nope.txt }",
            "  |          ^^^^^^^^",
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
            " --> program:2",
            "  |",
            "2 |   file { f.txt }",
            "  |          ^^^^^",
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
    let output = assert_rejected(&mut workspace, &source, 2);
    let expected = reply(&[
        "error: `where { zulu }` locates no line of f.txt@v1",
        " --> program:4",
        "  |",
        "4 |   where { zulu }",
        "  |           ^^^^ no line contains this text",
        "note: the text is literal and case-sensitive",
        "help: write text that one line of the file contains",
        "",
        "error: the pattern has 5 matches, not 1",
        "  --> program:13",
        "   |",
        "13 |   expect { 1 }",
        "   |            ^ found 5 in f.txt",
        "note: the lines with a match",
        "f.txt@v1",
        "1|alpha",
        "2|bravo",
        "3|charlie",
        "4|delta",
        "help: write this if all 5 are intended, or narrow the scope or the pattern",
        "  expect { 5 }",
        "",
        "error: `where { a }` locates 4 lines of f.txt@v1",
        "  --> program:25",
        "   |",
        "25 |   where { a }",
        "   |           ^ must locate exactly 1 line",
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
            .starts_with("error: the pattern is not a valid regular expression\n --> program:4\n")
    );
    assert!(
        output
            .contains("\nerror: `where { zulu }` locates no line of f.txt@v1\n  --> program:12\n")
    );
    assert!(output.ends_with("\n\nerror: program rejected with 2 errors; nothing staged\n"));
    let output = assert_rejected(&mut workspace, &program(&[&missing, &invalid]), 2);
    assert!(
        output.starts_with("error: `where { zulu }` locates no line of f.txt@v1\n --> program:4\n")
    );
    assert!(
        output
            .contains("\nerror: the pattern is not a valid regular expression\n  --> program:11\n")
    );
}

#[test]
fn several_failures_are_recorded_once_with_the_first_path() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let second = "delete {\n  file { g.txt }\n  target { line }\n  where { zulu }\n}\n";
    let source = program(&[&replace_line("zulu", "x"), second]);
    let (response, events) = workspace.exec(&source, "agent", "two", false);
    assert_eq!(response.exit_code, 2);
    let mut conflicts = Vec::new();
    for event in &events {
        if let Event::Conflict { path, reason, .. } = event {
            conflicts.push((path.clone(), reason.clone()));
        }
    }
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].0, "f.txt");
    assert_eq!(
        conflicts[0].1,
        "error: `where { zulu }` locates no line of f.txt@v1"
    );
}

#[test]
fn a_missing_file_does_not_hide_the_other_failures() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let gone = "delete {\n  file { nope.txt }\n  target { line }\n  where { x }\n}\n";
    let source = program(&[
        gone,
        &delete_line("zulu"),
        "delete {\n  file { g.txt }\n  target { line }\n  where { one }\n}\n",
    ]);
    let output = assert_rejected(&mut workspace, &source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: file nope.txt does not exist",
            " --> program:2",
            "  |",
            "2 |   file { nope.txt }",
            "  |          ^^^^^^^^",
            "note: a path is relative to the workspace root",
            "",
            "error: `where { zulu }` locates no line of f.txt@v1",
            "  --> program:10",
            "   |",
            "10 |   where { zulu }",
            "   |           ^^^^ no line contains this text",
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
    let output = assert_rejected(&mut workspace, &source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { zulu }` locates no line of f.txt@v1",
            "  --> program:17",
            "   |",
            "17 |   where { zulu }",
            "   |           ^^^^ no line contains this text",
            "note: the text is literal and case-sensitive",
            "help: write text that one line of the file contains",
            "",
            SUMMARY_ONE,
        ])
    );
    let source = program(&[&replace_line("bravo", "x"), &delete_line("bravo")]);
    let output = assert_rejected(&mut workspace, &source, 2);
    assert!(output.contains("change the same line"), "{output}");
}

#[test]
fn a_failing_program_stages_nothing_of_its_valid_statements() {
    let (mut workspace, disk) = setup(&[("f.txt", FOUR)]);
    let source = program(&[&replace_line("alpha", "A"), &delete_line("zulu")]);
    assert_rejected(&mut workspace, &source, 2);
    assert_eq!(text(&workspace, "f.txt"), FOUR);
    assert_eq!(disk.lock().unwrap()[Path::new("f.txt")], FOUR.as_bytes());
}

#[test]
fn the_carets_mark_the_wrong_text_of_each_kind() {
    assert_marks(&delete_line("zulu"), 2, 4, "zulu");
    assert_marks(&delete_line("zülu"), 2, 4, "zülu");
    assert_marks(&delete_line("a"), 2, 4, "a");
    let missing = "delete {\n  file { nope.txt }\n  target { line }\n  where { x }\n}\n";
    assert_marks(missing, 3, 2, "nope.txt");
    let several = sub_with_scope("f.txt nope.txt", "  target { all lines }\n", "a", 1);
    assert_marks(&several, 3, 4, "nope.txt");
    assert_marks(&sub_all("f.txt", "a", "x", 7), 2, 6, "7");
    assert_marks(&sub_all("f.txt", "zulu", "x", 1), 2, 4, "zulu");
    assert_marks(&sub_all("f.txt", "(", "x", 1), 3, 4, "(");
    let stale = "delete {\n  file { f.txt@v9 }\n  target { lines 3..3 }\n  first { charlie }\n  last { charlie }\n}\n";
    assert_marks(stale, 2, 2, "@v9");
    let anchor = "delete {\n  file { f.txt@v1 }\n  target { lines 3..3 }\n  first { charlie }\n  last { zulu }\n}\n";
    assert_marks(anchor, 2, 5, "zulu");
    let block = "delete {\n  file { f.txt }\n  target { block brace }\n  where { charlie }\n}\n";
    assert_marks(block, 2, 3, "brace");
    let destination = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { g.txt }\n    place { after line }\n    where { zulu }\n  }\n}\n";
    assert_marks(destination, 2, 8, "zulu");
}

#[test]
fn a_destination_where_names_the_to_line_in_the_headline() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR), ("g.txt", "one\ntwo\n")]);
    let source = "move {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  to {\n    file { g.txt }\n    place { after line }\n    where { zulu }\n  }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: `where { zulu }` of `to` locates no line of g.txt@v1",
            " --> program:8",
            "  |",
            "8 |     where { zulu }",
            "  |             ^^^^ no line contains this text",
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
    let source = "delete {\n  file { ../x.txt }\n  target { line }\n  where { x }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert_eq!(
        output,
        reply(&[
            "error: path '../x.txt' escapes workspace root",
            " --> program:2",
            "  |",
            "2 |   file { ../x.txt }",
            "  |          ^^^^^^^^",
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
    let source = "delete {\n  file { bin.dat }\n  target { line }\n  where { x }\n}\n";
    let response = run(&mut workspace, source);
    assert_eq!(response.exit_code, 3, "{}", response.output);
    assert_eq!(
        response.output,
        reply(&[
            "error: file bin.dat cannot be loaded",
            " --> program:2",
            "  |",
            "2 |   file { bin.dat }",
            "  |          ^^^^^^^",
            "note: bin.dat is not valid UTF-8",
            "",
            SUMMARY_ONE,
        ])
    );
}

#[test]
fn a_stale_version_gives_the_headline_the_viewport_and_the_help() {
    let (mut workspace, _) = setup(&[("f.txt", FOUR)]);
    let source = "delete {\n  file { f.txt@v9 }\n  target { lines 3..3 }\n  first { charlie }\n  last { charlie }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert_eq!(
        output,
        reply(&[
            "error: CONFLICT f.txt@v1: requested version v9 is newer than current v1",
            " --> program:2",
            "  |",
            "2 |   file { f.txt@v9 }",
            "  |               ^^^",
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
    let other =
        "replace {\n  file { f.txt }\n  target { line }\n  where { bravo }\n  with { BRAVO }\n}\n";
    let (response, _) = workspace.exec(other, "other", "same line", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = "delete {\n  file { f.txt@v1 }\n  target { lines 2..3 }\n  first { bravo }\n  last { charlie }\n}\n";
    let response = run(&mut workspace, source);
    assert_eq!(response.exit_code, 2, "{}", response.output);
    let head = "error: CONFLICT f.txt@v2 (tx#1 other)";
    assert!(response.output.starts_with(head), "{}", response.output);
    assert!(
        response
            .output
            .contains("\n  |               ^^^\nnote: the lines of the file now\nf.txt@v2"),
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
        "delete {\n  file { g.txt }\n  target { line }\n  where { two }\n}\n",
    ]);
    assert_rejected(&mut workspace, &source, 2);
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
            " --> program:5",
            "  |",
            "5 |   with { $2_bar }",
            "  |          ^^^^^^ no group `$2_bar`",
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
    let output = assert_rejected(&mut workspace, &source, 2);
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
                "insert {{\n  file {{ f.txt }}\n  place {{ {place} }}\n  with {{ {word} }}\n}}\n"
            ));
        }
        run_ok(&mut workspace, &parts.join("\n"));
        assert_eq!(text(&workspace, "f.txt"), "before\nafter\n", "{order:?}");
    }
}

#[test]
fn empty_file_rejects_two_inserts_at_the_same_end() {
    for place in ["before first line", "after last line"] {
        let (mut workspace, _) = setup(&[("f.txt", "")]);
        let one =
            format!("insert {{\n  file {{ f.txt }}\n  place {{ {place} }}\n  with {{ a }}\n}}\n");
        let other = one.replace("with { a }", "with { b }");
        let output = assert_rejected(&mut workspace, &program(&[&one, &other]), 2);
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
                "insert {{\n  file {{ f.txt }}\n  place {{ {place} }}\n  with {{ {word} }}\n}}\n"
            ));
        }
        let output = run_ok(&mut workspace, &parts.join("\n")).output;
        for (index, place) in order.iter().enumerate() {
            let line = 1 + index * 6;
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
        "{verb} {{\n  file {{ f.txt }}\n  target {{ region }}\n{}{}{rest}}}\n",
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
    let source = region("replace", "charlie", "delta", "  with { CHARLIE }\n");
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
        "  to {\n    file { f.txt }\n    place { after last line }\n  }\n",
    );
    let sub = "sub {\n  file { f.txt }\n  target { region }\n  from { echo }\n  until { hotel }\n  find { o }\n  with { 0 }\n  expect { 4 }\n}\n";
    run_ok(&mut workspace, &program(&[&moved, sub]));
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\ndelta\nech0\nf0xtr0t\ng0lf\nhotel\nbravo\ncharlie\n"
    );
}

#[test]
fn insert_after_a_region_lands_above_the_until_line() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let source = "insert {\n  file { f.txt }\n  place { after region }\n  from { bravo }\n  until { delta }\n  with { new }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.txt"),
        "alpha\nbravo\ncharlie\nnew\ndelta\necho\nfoxtrot\ngolf\nhotel\n"
    );
}

#[test]
fn region_from_must_locate_exactly_one_line() {
    let (mut workspace, _) = setup(&[("f.txt", "one a\ntwo\nthree a\nend\n")]);
    let output = assert_rejected(&mut workspace, &region("delete", "a", "end", ""), 2);
    assert!(
        output.starts_with("error: `from { a }` locates 2 lines of f.txt@v1\n"),
        "{output}"
    );
    let output = assert_rejected(&mut workspace, &region("delete", "nothing", "end", ""), 2);
    assert!(
        output.starts_with("error: `from { nothing }` locates no line of f.txt@v1\n"),
        "{output}"
    );
}

#[test]
fn region_until_above_the_from_line_is_rejected() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let output = assert_rejected(&mut workspace, &region("delete", "echo", "bravo", ""), 2);
    assert_eq!(
        output,
        reply(&[
            "error: `until { bravo }` locates no line below line 5 of f.txt@v1",
            " --> program:5",
            "  |",
            "5 |   until { bravo }",
            "  |           ^^^^^ no line below the `from` line contains this text",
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
    let output = assert_rejected(&mut workspace, &region("delete", "echo", "zulu", ""), 2);
    assert!(
        output.starts_with("error: `until { zulu }` locates no line below line 5 of f.txt@v1\n"),
        "{output}"
    );
    assert!(
        output.contains("note: the text is literal and case-sensitive"),
        "{output}"
    );
}

const QUERY: &str = "fn query() {\n    let a = 1;\n    let b = 2;\n}\n\nfn other() {}\n";
const BOB_ADDS_C: &str = "replace {\n  file { f.rs }\n  target { line }\n  where {     let a = 1; }\n  with {\n        let a = 1;\n        let c = 3;\n  }\n}\n";
const BODY_FROM_V1: &str = "replace {\n  file { f.rs }\n  target { block brace }\n  where { fn query() { }\n  with {\n    fn query() {\n        let a = 1;\n        let b = 20;\n    }\n  }\n}\n";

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
    assert_eq!(stale.exit_code, 2, "{}", stale.output);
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
    assert_eq!(stale.exit_code, 2, "{}", stale.output);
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
    let far = "replace {\n  file { f.rs }\n  target { line }\n  where { fn other() {} }\n  with { fn other() { 1 } }\n}\n";
    assert_eq!(workspace.exec(far, "bob", "far", false).0.exit_code, 0);

    let (response, _) = workspace.exec(BODY_FROM_V1, "alice", "b", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

const FUNC: &str = "def f():\n    a = 1\n    b = 2\n    return a + b\n\nx = 1\ny = 2\n";
const REWRITE_FUNC: &str = "replace {\n  file { f.py }\n  target { block indent }\n  where { def f(): }\n  with {\n    def f():\n        a = 1\n        b = 2\n        return a + b + 1\n  }\n}\n";

fn delete_in_func(word: &str) -> String {
    format!("delete {{\n  file {{ f.py }}\n  target {{ line }}\n  where {{ {word} }}\n}}\n")
}

#[test]
fn a_block_edit_conflicts_with_the_deletion_of_its_last_line() {
    let (mut workspace, _) = setup(&[("f.py", FUNC)]);
    let (response, _) = workspace.peek("f.py", None, None, None, "alice");
    assert_eq!(response.exit_code, 0, "{}", response.output);
    let source = delete_in_func("return a + b");
    assert_eq!(workspace.exec(&source, "bob", "cut", false).0.exit_code, 0);

    let (stale, _) = workspace.exec(REWRITE_FUNC, "alice", "grow", false);
    assert_eq!(stale.exit_code, 2, "{}", stale.output);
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
    let from_v1 = BODY_FROM_V1.replace("file { f.rs }", "file { f.rs@v1 }");
    let (stale, _) = workspace.exec(&from_v1, "alice", "b", false);
    assert_eq!(stale.exit_code, 2, "{}", stale.output);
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
    let from_v1 = BODY_FROM_V1.replace("file { f.rs }", "file { f.rs@v1 }");
    let (response, _) = workspace.exec(&from_v1, "alice", "b", false);
    assert_eq!(response.exit_code, 0, "{}", response.output);
}

#[test]
fn a_version_in_file_checks_the_located_lines_of_an_insert_and_a_sub() {
    let (mut workspace, _) = setup(&[("f.rs", QUERY)]);
    assert_eq!(workspace.exec(BOB_ADDS_C, "bob", "c", false).0.exit_code, 0);
    let insert = "insert {\n  file { f.rs@v1 }\n  place { after line }\n  where {     let a = 1; }\n  with {\n        let d = 4;\n  }\n}\n";
    let sub = "sub {\n  file { f.rs@v1 }\n  target { all lines }\n  find { query }\n  with { ask }\n  expect { 1 }\n}\n";
    for source in [insert, sub] {
        let (stale, _) = workspace.exec(source, "alice", "x", false);
        assert_eq!(stale.exit_code, 2, "{}", stale.output);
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
    let delete = "delete {\n  file { f.txt@v9 }\n  target { line }\n  where { charlie }\n}\n";
    let edge = "insert {\n  file { f.txt@v9 }\n  place { after last line }\n  with { india }\n}\n";
    for source in [delete, edge] {
        let output = assert_rejected(&mut workspace, source, 2);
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
    format!("{verb} {{\n{}{rest}}}\n", files_field("a.txt b.txt c.txt"))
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
        "  target { line }\n  where { mark }\n  with { MARK }\n",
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
    let source = many_files("delete", "  target { line }\n  where { mark }\n");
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
        "  place { after line }\n  where { mark }\n  with { new }\n",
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
    let output = assert_rejected(&mut workspace, &wrong, 2);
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
        "  target { line }\n  where { mark }\n  with { MARK }\n",
    );
    let output = assert_rejected(&mut workspace, &source, 2);
    assert!(
        output.starts_with("error: `where { mark }` locates no line of b.txt@v1\n --> program:8\n"),
        "{output}"
    );
    assert_eq!(text(&workspace, "a.txt"), "one\nmark\n");
    assert_eq!(text(&workspace, "c.txt"), "mark\n");
}

#[test]
fn one_file_with_two_matches_fails_the_whole_program_and_names_it() {
    let (mut workspace, _) = setup(&[("a.txt", "mark\n"), ("b.txt", "mark\nmark\n")]);
    let source = format!(
        "delete {{\n{}  target {{ line }}\n  where {{ mark }}\n}}\n",
        files_field("a.txt b.txt")
    );
    let output = assert_rejected(&mut workspace, &source, 2);
    assert!(
        output.starts_with("error: `where { mark }` locates 2 lines of b.txt@v1\n"),
        "{output}"
    );
}

#[test]
fn a_missing_file_in_the_list_is_named_with_its_own_line() {
    let (mut workspace, _) = setup(&[("a.txt", "mark\n")]);
    let source = format!(
        "delete {{\n{}  target {{ line }}\n  where {{ mark }}\n}}\n",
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
        "delete {{\n{}  target {{ line }}\n  where {{ mark }}\n}}\n",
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
        "move {{\n{}  target {{ line }}\n  where {{ mark }}\n  to {{\n    file {{ c.txt }}\n    place {{ after last line }}\n  }}\n}}\n",
        files_field("a.txt b.txt")
    );
    let output = assert_rejected(&mut workspace, &source, 3);
    assert!(output.contains("one source file"), "{output}");
}

fn replace_block(file: &str, with: &str) -> String {
    format!(
        "replace {{\n  file {{ {file} }}\n  target {{ line }}\n  where {{ let x }}\n  with {{\n{with}  }}\n}}\n"
    )
}

#[test]
fn replace_aligns_dedented_lines_and_adds_a_note() {
    let (mut workspace, _) = setup(&[("f.rs", "fn main() {\n    let x = 1;\n}\n")]);
    let source = replace_block("f.rs", "    let y = 2;\n    let z = 3;\n");
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .contains("(+2 -1)\nnote: tx aligned 2 new lines to the indent of line 2: 4 spaces\n"),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn main() {\n    let y = 2;\n    let z = 3;\n}\n"
    );
}

#[test]
fn replace_with_the_right_indent_has_no_note() {
    let (mut workspace, _) = setup(&[("f.rs", "fn main() {\n    let x = 1;\n}\n")]);
    let source = replace_block("f.rs", "        let y = 2;\n        let z = 3;\n");
    let response = run_ok(&mut workspace, &source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn main() {\n    let y = 2;\n    let z = 3;\n}\n"
    );
}

#[test]
fn replace_drops_shared_spaces_against_tabs() {
    let (mut workspace, _) = setup(&[("f.rs", "fn main() {\n\tlet x = 1;\n}\n")]);
    let source = replace_block("f.rs", "        let y = 2;\n        let z = 3;\n");
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .contains("tx aligned 2 new lines to the indent of line 2: 1 tab"),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn main() {\n\tlet y = 2;\n\tlet z = 3;\n}\n"
    );
}

#[test]
fn replace_refuses_tabs_against_spaces() {
    let (mut workspace, _) = setup(&[("f.rs", "fn main() {\n\tlet x = 1;\n}\n")]);
    let source = replace_block("f.rs", "        let y = 2;\n    let z = 3;\n");
    let output = assert_rejected(&mut workspace, &source, 2);
    assert!(
        output.contains("does not fit the indent of line 2"),
        "{output}"
    );
    assert!(
        output.contains("the first new line has 4 spaces and the target line has 1 tab"),
        "{output}"
    );
    assert!(
        output.contains("with the indent of line 2: 1 tab"),
        "{output}"
    );
}

fn insert_with(file: &str, place: &str, with: &[&str]) -> String {
    let mut body = String::new();
    for line in with {
        if !line.is_empty() {
            body.push_str("    ");
            body.push_str(line);
        }
        body.push('\n');
    }
    if let [only] = with
        && !needs_block(only)
    {
        return format!("insert {{\n  file {{ {file} }}\n{place}  with {{ {only} }}\n}}\n");
    }
    format!("insert {{\n  file {{ {file} }}\n{place}  with {{\n{body}  }}\n}}\n")
}

const BEFORE_A: &str = "  place { before line }\n  where { fun a() }\n";

#[test]
fn insert_before_aligns_a_dropped_indent_and_keeps_the_shape() {
    let (mut workspace, _) = setup(&[("f.kt", "class T {\n  @Test fun a() {\n  }\n}\n")]);
    let source = insert_with(
        "f.kt",
        BEFORE_A,
        &["@Test fun b() {", "    check()", "", "}", ""],
    );
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .contains("\nnote: tx aligned 3 new lines to the indent of line 2: 2 spaces\n"),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.kt"),
        "class T {\n  @Test fun b() {\n      check()\n\n  }\n\n  @Test fun a() {\n  }\n}\n"
    );
}

#[test]
fn insert_drops_shared_spaces_against_tabs() {
    let (mut workspace, _) = setup(&[("f.c", "void f(void)\n{\n\tint a;\n}\n")]);
    let after_a = "  place { after line }\n  where { int a; }\n";
    let source = insert_with("f.c", after_a, &["  int b;", "  if (b)", "  \tb++;"]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.c"),
        "void f(void)\n{\n\tint a;\n\tint b;\n\tif (b)\n\t\tb++;\n}\n"
    );
}

#[test]
fn insert_drops_the_margin_and_trusts_the_tabs_left() {
    // The anchor is `}` at column 0; the file still indents with tabs.
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let before_close = "  place { before line }\n  where { } }\n";
    let source = insert_with("f.go", before_close, &["  \tb()"]);
    let response = run_ok(&mut workspace, &source);
    assert!(
        response.output.contains("tx dropped the spaces"),
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "f.go"), "func f() {\n\ta()\n\tb()\n}\n");
}

#[test]
fn insert_keeps_spaces_with_no_tab_after_them() {
    // Usage text inside a Go raw string, in a file indented with tabs.
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\tv := 1\n\tu := `\n  -a\n`\n}\n")]);
    let after_a = "  place { after line }\n  where { -a }\n";
    let source = insert_with("f.go", after_a, &["    -b"]);
    run_ok(&mut workspace, &source);
    assert_eq!(
        text(&workspace, "f.go"),
        "func f() {\n\tv := 1\n\tu := `\n  -a\n    -b\n`\n}\n"
    );
}

#[test]
fn insert_after_a_block_uses_its_first_line_as_the_reference() {
    let (mut workspace, _) = setup(&[("f.py", "class T:\n    def a(self):\n        run()\n")]);
    let place = "  place { after block indent }\n  where { def a(self): }\n";
    let source = insert_with("f.py", place, &["def b(self): pass"]);
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .contains("note: tx aligned 1 new line to the indent of line 2: 4 spaces\n"),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.py"),
        "class T:\n    def a(self):\n        run()\n    def b(self): pass\n"
    );
}

#[test]
fn insert_aligns_to_a_tab_indent() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\tx := 1\n}\n")]);
    let place = "  place { before line }\n  where { x := 1 }\n";
    let response = run_ok(&mut workspace, &insert_with("f.go", place, &["y := 2"]));
    assert!(
        response
            .output
            .contains("note: tx aligned 1 new line to the indent of line 2: 1 tab\n"),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.go"),
        "func f() {\n\ty := 2\n\tx := 1\n}\n"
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
    let place = "  place { before line }\n  where { b() }\n";
    assert_insert_unchanged(
        "f() {\n    b()\n}\n",
        place,
        &["    a()"],
        "f() {\n    a()\n    b()\n}\n",
    );
}

#[test]
fn insert_after_an_opener_keeps_the_deeper_lines() {
    let place = "  place { after line }\n  where { def f(): }\n";
    assert_insert_unchanged(
        "def f():\n    pass\n",
        place,
        &["    x = 1"],
        "def f():\n    x = 1\n    pass\n",
    );
}

#[test]
fn insert_trusts_a_writer_who_gives_another_indent() {
    let place = "  place { before line }\n  where { b() }\n";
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
        "  place { before first line }\n",
        &["x"],
        "x\n    a\n    b\n",
    );
    assert_insert_unchanged(
        "    a\n    b\n",
        "  place { after last line }\n",
        &["x"],
        "    a\n    b\nx\n",
    );
}

#[test]
fn insert_next_to_a_line_with_no_indent_keeps_the_lines() {
    let place = "  place { before line }\n  where { b() }\n";
    assert_insert_unchanged("a()\nb()\n", place, &["x()"], "a()\nx()\nb()\n");
}

#[test]
fn move_keeps_its_lines_next_to_an_indented_line() {
    let (mut workspace, _) = setup(&[("f.txt", "top\nf() {\n    b()\n}\n")]);
    let source = "move {\n  file { f.txt }\n  target { line }\n  where { top }\n  to {\n    file { f.txt }\n    place { before line }\n    where { b() }\n  }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(text(&workspace, "f.txt"), "f() {\ntop\n    b()\n}\n");
}

#[test]
fn a_block_of_raw_tab_lines_is_aligned_by_replace_with_a_note() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "replace {\n  file { f.go }\n  target { line }\n  where { a() }\n  with {\n\t\tb()\n\t\tc()\n  }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(
        response
            .output
            .starts_with("note: tx kept 2 lines of `with` as written, from line 6"),
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "f.go"), "func f() {\n\tb()\n\tc()\n}\n");
}

#[test]
fn an_insert_of_raw_tab_lines_is_staged_when_its_depth_fits_the_place() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert {\n  file { f.go }\n  place { after line }\n  where { a() }\n  with {\n\tb()\n  }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(
        response
            .output
            .starts_with("note: tx kept 1 line of `with` as written, from line 6"),
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "f.go"), "func f() {\n\ta()\n\tb()\n}\n");
}

#[test]
fn an_insert_of_raw_tab_lines_before_a_line_keeps_the_depth_of_that_line() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert {\n  file { f.go }\n  place { before line }\n  where { a() }\n  with {\n\tif x {\n\t\tb()\n\t}\n  }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.go"),
        "func f() {\n\tif x {\n\t\tb()\n\t}\n\ta()\n}\n"
    );
}

#[test]
fn an_insert_of_raw_tab_lines_after_an_opener_may_go_one_tab_deeper() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n}\n")]);
    let source = "insert {\n  file { f.go }\n  place { after line }\n  where { func f() { }\n  with {\n\tb()\n  }\n}\n";
    run_ok(&mut workspace, source);
    assert_eq!(text(&workspace, "f.go"), "func f() {\n\tb()\n}\n");
}

#[test]
fn an_insert_of_raw_lines_at_column_0_stays_refused() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert {\n  file { f.go }\n  place { after line }\n  where { a() }\n  with {\nb()\nc()\n  }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("too little indent"), "{output}");
}

#[test]
fn an_insert_of_raw_tab_lines_at_the_wrong_depth_stays_refused() {
    let one = "func f() {\n\ta()\n}\n";
    let two = "func f() {\n\tif x {\n\t\ta()\n\t}\n}\n";
    let deeper = "insert {\n  file { f.go }\n  place { after line }\n  where { a() }\n  with {\n\t\tb()\n  }\n}\n";
    let shallower = "insert {\n  file { f.go }\n  place { before line }\n  where { a() }\n  with {\n\tb()\n  }\n}\n";
    for (content, source) in [(one, deeper), (two, shallower)] {
        let (mut workspace, _) = setup(&[("f.go", content)]);
        let output = assert_rejected(&mut workspace, source, 2);
        assert!(output.contains("too little indent"), "{output}");
        assert_eq!(text(&workspace, "f.go"), content);
    }
}

#[test]
fn an_insert_of_raw_tab_lines_in_a_file_with_space_indent_stays_refused() {
    let (mut workspace, _) = setup(&[("f.py", "def f():\n    a()\n")]);
    let source = "insert {\n  file { f.py }\n  place { after line }\n  where { a() }\n  with {\n\tb()\n  }\n}\n";
    let output = assert_rejected(&mut workspace, source, 2);
    assert!(output.contains("too little indent"), "{output}");
}

#[test]
fn an_insert_whose_first_raw_line_starts_with_spaces_stays_refused() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert {\n  file { f.go }\n  place { after line }\n  where { a() }\n  with {\n  b()\n\tc()\n  }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("too little indent"), "{output}");
}

#[test]
fn a_block_line_short_of_the_margin_with_no_tab_stays_refused() {
    let (mut workspace, _) = setup(&[("f.go", "func f() {\n\ta()\n}\n")]);
    let source = "insert {\n  file { f.go }\n  place { after line }\n  where { a() }\n  with {\n    b()\n  c()\n  }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("too little indent"), "{output}");
}

#[test]
fn a_value_with_no_closing_brace_stages_with_a_note() {
    let (mut workspace, _) = setup(&[("f.rs", "fn len(&self) -> usize {\n    1\n}\n")]);
    let source = "replace {\n  file { f.rs }\n  target { line }\n  where { fn len(&self) -> usize {\n  with { fn size(&self) -> usize { }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(
        response.output.starts_with(
            "note: line 4: the value of `where` had no closing ` }`, so tx took the rest of the line"
        ),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn size(&self) -> usize {\n    1\n}\n"
    );
}

#[test]
fn a_closing_brace_that_may_end_the_text_stays_refused() {
    let (mut workspace, _) = setup(&[("f.sh", "echo ${var}\n")]);
    let source = "replace {\n  file { f.sh }\n  target { line }\n  where { echo ${var}\n  with { echo x }\n}\n";
    let output = assert_rejected(&mut workspace, source, 3);
    assert!(output.contains("has a bad value in braces"), "{output}");
}

#[test]
fn a_close_below_a_one_line_value_stages_with_a_note() {
    let (mut workspace, _) = setup(&[("f.gradle", "library(\"A\", \"1\") {\n}\n")]);
    let source = "replace {\n  file { f.gradle }\n  target { line }\n  where { library(\"A\", \"1\") {\n  }\n  with { library(\"A\", \"2\") {\n  }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(
        response.output.starts_with("note: line 4:"),
        "{}",
        response.output
    );
    assert!(
        response.output.contains("note: line 6:"),
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "f.gradle"), "library(\"A\", \"2\") {\n}\n");
}

const SLIP_PLACE: &str = "  place { after line }\n  where { a(); }\n";

#[test]
fn insert_drops_a_margin_slip_in_a_file_indented_by_four() {
    // The writer put the value 4 spaces past `with`, so every line has 2 extra.
    let (mut workspace, _) = setup(&[("f.rs", "fn f() {\n    a();\n}\n")]);
    let source = insert_with("f.rs", SLIP_PLACE, &["      b();", "        c();"]);
    let response = run_ok(&mut workspace, &source);
    assert!(
        response
            .output
            .contains("note: tx moved 2 new lines 2 spaces left"),
        "{}",
        response.output
    );
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn f() {\n    a();\n    b();\n      c();\n}\n"
    );
}

#[test]
fn insert_slips_then_aligns_to_the_reference_line() {
    // A slip and a dropped base indent can happen together: the slip leaves the
    // first line at column 0, then align adds the indent of the target line.
    let (mut workspace, _) = setup(&[("f.rs", "a\n    b\n")]);
    let source = "insert {\n  file { f.rs }\n  place { before line }\n  where { b }\n  with {\n      c\n  }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(
        response
            .output
            .contains("note: tx aligned 1 new line to the indent of line 2: 4 spaces"),
        "{}",
        response.output
    );
    assert_eq!(text(&workspace, "f.rs"), "a\n    c\n    b\n");
}

#[test]
fn insert_keeps_mixed_white_space_and_does_not_slip() {
    // A tab in the leading white space is not a space-only indent, so the
    // space-slip rule leaves the line as written.
    let (mut workspace, _) = setup(&[("f.rs", "a\n    b\n")]);
    let source = "insert {\n  file { f.rs }\n  place { before line }\n  where { b }\n  with {\n      \tc\n  }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert!(!response.output.contains("note:"), "{}", response.output);
    assert_eq!(text(&workspace, "f.rs"), "a\n  \tc\n    b\n");
}

#[test]
fn insert_drops_a_margin_slip_after_a_block_opener() {
    // The child of `fn f() {` has 4 spaces; the writer gave it 6.
    let (mut workspace, _) = setup(&[("f.rs", "fn f() {\n    a();\n}\n")]);
    let place = "  place { after line }\n  where { fn f() { }\n";
    run_ok(&mut workspace, &insert_with("f.rs", place, &["      b();"]));
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn f() {\n    b();\n    a();\n}\n"
    );
}

#[test]
fn insert_keeps_the_depth_when_two_spaces_may_be_a_nesting_step() {
    // Two spaces past a line that opens a block, in a file indented by four.
    assert_insert_unchanged(
        "fn f() {\n    a();\n}\n",
        "  place { after line }\n  where { fn f() { }\n",
        &["  b();"],
        "fn f() {\n  b();\n    a();\n}\n",
    );
    // A file indented by two: two spaces are a normal step.
    assert_insert_unchanged(
        "a:\n  b: 1\n  c: 2\n",
        "  place { after line }\n  where { b: 1 }\n",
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
        "  place { after line }\n  where { - name: start }\n",
        &["      become: true"],
        "tasks:\n    - name: start\n      become: true\n",
    );
}

#[test]
fn insert_keeps_a_block_scalar_line_in_a_file_with_a_six_space_indent() {
    // Six spaces are no multiple of four, so the file is not indented by four.
    assert_insert_unchanged(
        "tasks:\n    - name: start\n      command: >\n        echo one\n",
        "  place { after line }\n  where { command: > }\n",
        &["        echo two"],
        "tasks:\n    - name: start\n      command: >\n        echo two\n        echo one\n",
    );
}

#[test]
fn replace_reads_a_body_one_level_deep_and_aligns_its_value() {
    // Fields on four spaces and the value two levels past `with`: the value
    // lines keep two extra spaces, and tx aligns them to the target.
    let (mut workspace, _) = setup(&[("f.rs", "fn f() {\n    a();\n}\n")]);
    let source = "replace {\n    file { f.rs }\n    target { line }\n    where { a(); }\n    with {\n        b();\n        c();\n    }\n}\n";
    let response = run_ok(&mut workspace, source);
    assert_eq!(
        text(&workspace, "f.rs"),
        "fn f() {\n    b();\n    c();\n}\n",
        "{}",
        response.output
    );
}

#[test]
fn insert_reads_the_indent_unit_of_a_file_with_star_comment_lines() {
    // Lines of a block comment that start with `*` have 1 space; they do not set the unit.
    let (mut workspace, _) = setup(&[("f.php", "/**\n * doc\n */\nfn f() {\n    a();\n}\n")]);
    run_ok(
        &mut workspace,
        &insert_with("f.php", SLIP_PLACE, &["      b();"]),
    );
    assert_eq!(
        text(&workspace, "f.php"),
        "/**\n * doc\n */\nfn f() {\n    a();\n    b();\n}\n"
    );
}

#[test]
fn rejection_names_the_line_of_the_text_after_files_were_joined() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS), ("g.txt", WORDS)]);
    let program = "replace {\n  file { f.txt }\n  file { g.txt }\n  target { line }\n  where { nomatch }\n  with { x }\n}\n";
    let output = assert_rejected(&mut workspace, program, 2);
    assert!(output.contains(" --> program:5\n"), "{output}");
    assert!(output.contains("5 |   where { nomatch }"), "{output}");
    assert!(
        output.contains("note: line 3: tx read the `file` fields"),
        "{output}"
    );
}

#[test]
fn rejection_names_the_line_of_the_text_after_a_line_was_dropped() {
    let (mut workspace, _) = setup(&[("f.txt", WORDS)]);
    let program = "sub {\n  file { f.txt }\n  target { all lines }\n  find { alpha\n  }\n  with { z }\n  expect { 5 }\n}\n";
    let output = assert_rejected(&mut workspace, program, 2);
    assert!(output.contains(" --> program:7\n"), "{output}");
    assert!(output.contains("7 |   expect { 5 }"), "{output}");
    assert!(
        output.contains("note: line 4: the value of `find`"),
        "{output}"
    );
}
