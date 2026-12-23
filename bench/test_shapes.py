#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Unit tests for the edit shape counter (bench/shapes.py). No network, no corpus."""

from __future__ import annotations

import contextlib
import gzip
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import shapes  # noqa: E402
import strict_yaml  # noqa: E402


def lines(*rows: str) -> str:
    return "\n".join(rows) + "\n"


def task(root: Path, repo: str, sha: str, before: dict[str, str], after: dict[str, str]) -> None:
    base = root / repo / sha
    base.mkdir(parents=True, exist_ok=True)
    (base / "meta.yml").write_text("{}\n")
    for side, files in (("before", before), ("after", after)):
        for rel, text in files.items():
            p = base / side / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text)


def report(before: str, after: str) -> dict:
    with tempfile.TemporaryDirectory() as t:
        task(Path(t), "r", "s1", {"f.txt": before}, {"f.txt": after})
        return shapes.corpus_report(Path(t))


def hit(rep: dict, key: str) -> int:
    return rep[key][0]


class ScopeTest(unittest.TestCase):
    BEFORE = lines("def a():", "    return 1", "def b():", "    return 1")

    def test_line_twice_in_file_once_in_block_counts(self):
        rep = report(self.BEFORE, lines("def a():", "    return 2", "def b():", "    return 1"))
        self.assertEqual(hit(rep, "scope_helps"), 1)
        self.assertEqual(rep["ids"]["scope"], ["r-s1"])

    def test_line_unique_in_file_does_not_count(self):
        before = lines("def a():", "    return 1", "def b():", "    return 3")
        rep = report(before, lines("def a():", "    return 1", "def b():", "    return 4"))
        self.assertEqual(hit(rep, "scope_amb"), 0)
        self.assertEqual(hit(rep, "scope_helps"), 0)


class InnerTest(unittest.TestCase):
    def test_insert_at_block_end_without_unique_neighbour(self):
        before = lines("def a():", "    x = 1", "}", "def b():", "    x = 1", "}")
        after = lines("def a():", "    x = 1", "    y = 2", "}", "def b():", "    x = 1", "}")
        rep = report(before, after)
        self.assertEqual(hit(rep, "inner_any"), 1)
        self.assertEqual(hit(rep, "inner_hard"), 1)


BLOCK = ("alpha = f(1)", "beta = g(2)", "gamma = h(3)")


class CopyTest(unittest.TestCase):
    def test_new_block_repeating_existing_block_counts(self):
        before = lines(*BLOCK, "marker = 0")
        rep = report(before, lines(*BLOCK, "marker = 0", *BLOCK))
        self.assertEqual(hit(rep, "copy"), 1)
        self.assertEqual(rep["ids"]["copy"], ["r-s1"])

    def test_moved_block_does_not_count(self):
        tail = ("m1 = 1", "m2 = 2", "m3 = 3", "m4 = 4")
        rep = report(lines(*BLOCK, *tail), lines(*tail, *BLOCK))
        self.assertEqual(hit(rep, "copy"), 0)

    def test_block_of_trivial_lines_does_not_count(self):
        before = lines("}", "}", "}", "last = 1")
        rep = report(before, lines("}", "}", "}", "last = 1", "}", "}", "}"))
        self.assertEqual(hit(rep, "copy"), 0)


class EachTest(unittest.TestCase):
    def test_same_block_deleted_twice_counts(self):
        before = lines("a = f(1)", "b = g(2)", "keep one", "a = f(1)", "b = g(2)", "keep two")
        rep = report(before, lines("keep one", "keep two"))
        self.assertEqual(hit(rep, "each"), 1)
        self.assertEqual(rep["ids"]["each"], ["r-s1"])

    def test_two_different_blocks_do_not_count(self):
        before = lines("a = f(1)", "b = g(2)", "keep one", "c = h(3)", "d = k(4)", "keep two")
        rep = report(before, lines("keep one", "keep two"))
        self.assertEqual(hit(rep, "each"), 0)


def write_run(root: Path, name: str, events: list[str]) -> None:
    d = root / name / "transcripts"
    d.mkdir(parents=True)
    with gzip.open(d / "a.jsonl.gz", "wt", encoding="utf-8") as f:
        f.write("\n".join(events) + "\n")


def use(i: str, cmd: str) -> str:
    block = {"type": "tool_use", "id": i, "name": "Bash", "input": {"command": cmd}}
    return json.dumps({"type": "assistant", "message": {"content": [block]}})


def res(i: str, text: str, err: bool = True) -> str:
    block = {"type": "tool_result", "tool_use_id": i, "content": text, "is_error": err}
    return json.dumps({"type": "user", "message": {"content": [block]}})


CMD = "tx exec <<'EOF'\nedit f { target { line } place { before line } }\nEOF"


class RefusalTest(unittest.TestCase):
    def run_report(self, results: list[str]) -> dict:
        events = []
        for n, text in enumerate(results):
            events += [use(str(n), CMD), res(str(n), text)]
        with tempfile.TemporaryDirectory() as t:
            write_run(Path(t), "x-r1", events)
            return shapes.transcripts_report(Path(t))

    def test_classes_and_denied_skip(self):
        rep = self.run_report(
            [
                "error: the line locates 3 lines",
                "error: this edit needs a version",
                "The tool call has been denied",
                "error: something odd",
            ]
        )
        self.assertEqual(rep["execs_sent"], 3)
        self.assertEqual(rep["refusals"], {"ambiguous where": 1, "version": 1, "other": 1})
        self.assertEqual(rep["by_run"], {"x-r1": rep["refusals"]})
        self.assertEqual(rep["other_top"], [("something odd", 1)])
        self.assertEqual(rep["forms"]["target line"], 3)
        self.assertEqual(rep["forms"]["place line"], 3)

    def test_pipe_forms_are_counted(self):
        cmd = "tx exec <<'EOF'\nreplace\n  file\n    | f\n  target\n    | line\n  where\n    | x\n  with\n    | y\nend\nEOF"
        with tempfile.TemporaryDirectory() as t:
            write_run(Path(t), "x-r1", [use("0", cmd), res("0", "OK tx#1", False)])
            rep = shapes.transcripts_report(Path(t))
        self.assertEqual(rep["execs_sent"], 1)
        self.assertEqual(rep["forms"]["target line"], 1)

    def test_call_forms_are_counted(self):
        cmd = (
            "tx exec <<'EOF'\n"
            'move(\n    file="f",\n    start=r"""\na\n""",\n    end=r"""\nb\n""",\n    at="bottom",\n)\n'
            'insert(\n    file="f",\n    after=r"""\nc\n""",\n    new=r"""\nd\n""",\n)\n'
            "stage()\nEOF"
        )
        with tempfile.TemporaryDirectory() as t:
            write_run(Path(t), "x-r1", [use("0", cmd), res("0", "OK tx#1", False)])
            forms = shapes.transcripts_report(Path(t))["forms"]
        self.assertEqual((forms["call old lines"], forms["call span"]), (0, 1))
        self.assertEqual((forms["call place lines"], forms["call file edge"]), (1, 1))


class PatternTest(unittest.TestCase):
    def test_pattern_replace_is_its_own_shape(self):
        cmd = (
            "tx exec <<'EOF'\n"
            'replace(\n    files=["f"],\n    find=r"""a""",\n    new=r"""b""",\n)\n'
            'replace(\n    file="f",\n    old=r"""\nc\n""",\n    new=r"""\nd\n""",\n)\n'
            "stage()\nEOF"
        )
        with tempfile.TemporaryDirectory() as t:
            write_run(Path(t), "x-r1", [use("0", cmd), res("0", "OK tx#1", False)])
            forms = shapes.transcripts_report(Path(t))["forms"]
        self.assertEqual((forms["call pattern"], forms["call old lines"]), (1, 1))


class ChainTest(unittest.TestCase):
    def test_chained_command_and_safety_denial(self):
        events = [
            use("1", CMD + "\ntx diff"),
            res("1", "error: the line locates 3 lines\n\nerror: program rejected with 1 error; nothing staged", False),
            use("2", CMD + "\nfalse"), res("2", "Exit code 1\nOK tx#1 line 1: insert f"),
            use("3", CMD), res("3", "Permission for this command was denied by a built-in safety check"),
        ]
        with tempfile.TemporaryDirectory() as t:
            write_run(Path(t), "x-r1", events)
            rep = shapes.transcripts_report(Path(t))
        self.assertEqual((rep["execs_sent"], rep["refusals"]), (2, {"ambiguous where": 1}))


class CliTest(unittest.TestCase):
    def test_corpus_subcommand_prints_share_and_ids(self):
        with tempfile.TemporaryDirectory() as t:
            task(Path(t), "r", "s1", {"f": ScopeTest.BEFORE}, {"f": lines("def a():", "    return 2", "def b():", "    return 1")})
            task(Path(t), "r", "s2", {"f": "one\n"}, {"f": "one\n"})
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                shapes.main(["corpus", "--tasks-dir", t])
        rep = strict_yaml.load(out.getvalue())
        self.assertEqual(rep["tasks"], 2)
        self.assertEqual(rep["tasks_with_modified_files"], 2)
        self.assertEqual(rep["repos"], 1)
        self.assertEqual(rep["scope_helps"], [1, 2, 50.0])
        self.assertEqual(rep["ids"]["scope"], ["r-s1"])
        self.assertEqual(rep["ids"]["copy"], [])


if __name__ == "__main__":
    unittest.main()
