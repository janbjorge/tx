#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Unit tests for the mode A runner (bench/run.py). No network, no claude call."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import unittest

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import run  # noqa: E402


def put(root: Path, rel: str, data: bytes) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(data)


def use(i: str, cmd: str) -> str:
    block = {"type": "tool_use", "id": i, "name": "Bash", "input": {"command": cmd}}
    return json.dumps({"type": "assistant", "message": {"content": [block]}})


def res(i: str, text: str, err: bool = False) -> str:
    block = {"type": "tool_result", "tool_use_id": i, "content": text, "is_error": err}
    return json.dumps({"type": "user", "message": {"content": [block]}})


class DiffTest(unittest.TestCase):
    def test_paths_are_workspace_relative_and_cover_new_files(self):
        with tempfile.TemporaryDirectory() as t:
            b, a = Path(t, "b"), Path(t, "a")
            put(b, "src/x.c", b"one\ntwo\n")
            put(a, "src/x.c", b"one\n2\n")
            put(a, "new.txt", b"hi\n")
            d = run.write_diff(b, a)
        self.assertIn("--- a/src/x.c\n+++ b/src/x.c", d)
        self.assertIn("-two\n+2", d)
        self.assertIn("+++ b/new.txt", d)
        self.assertNotIn("a/a/", d)


class CompareTest(unittest.TestCase):
    def test_equal_missing_extra_different(self):
        with tempfile.TemporaryDirectory() as t:
            ws, af = Path(t, "ws"), Path(t, "af")
            for root in (ws, af):
                put(root, "same.c", b"x\n")
            self.assertEqual(run.compare_trees(ws, af), [])
            put(af, "gone.c", b"y")
            put(ws, "extra.c", b"z")
            put(af, "d.c", b"a\n")
            put(ws, "d.c", b"a\r\n")
            put(ws, ".tx/state", b"ignored")
            self.assertEqual(run.compare_trees(ws, af),
                             ["missing gone.c", "extra extra.c", "different d.c"])


class TranscriptTest(unittest.TestCase):
    def sample(self) -> list[str]:
        return [
            json.dumps({"type": "system", "subtype": "init", "tools": ["Bash"]}),
            use("1", "tx --help"), res("1", "usage"),
            use("2", "tx exec <<'TX'\nreplace {\nTX"), res("2", "Exit code 3\nerror: bad", True),
            use("3", "tx exec <<'TX'\nok\nTX"), res("3", "OK tx#1"),
            use("4", "cat file"), res("4", "Permission to use Bash has been denied", True),
use("6", "ls"), res("6", "a.c"),
use("5", "tx commit"), res("5", "COMMITTED 1 files"),
            json.dumps({"type": "result", "subtype": "success", "total_cost_usd": 0.1,
                        "duration_ms": 5000, "num_turns": 6}),
            "not json",
        ]

    def test_counts(self):
        m = run.parse_transcript(run.Patterns(), self.sample())
        self.assertEqual((m.tool_calls, m.exec_calls, m.exec_rejects), (6, 2, 1))
        self.assertEqual((m.denied_calls, m.committed, m.first_exec_ok), (1, True, False))
        self.assertEqual((m.non_tx_calls, m.help_calls), (1, 1))
        self.assertIn("error: bad", m.reject_texts[0])
        self.assertEqual((m.result or {})["num_turns"], 6)

    def test_help_exec_is_not_the_first_exec(self):
        m = run.parse_transcript(run.Patterns(), [
            use("1", "tx exec --help"), res("1", "usage"),
            use("2", "tx exec <<'TX'\nbad\nTX"), res("2", "Exit code 3\nerror: bad value", True),
            use("3", "tx exec <<'TX'\nok\nTX"), res("3", "OK tx#1"),
        ])
        self.assertEqual((m.help_calls, m.exec_calls, m.exec_rejects, m.first_exec_ok), (1, 2, 1, False))
        self.assertEqual(run.Patterns().first_line(m.reject_texts[0]), "error: bad value")

    def test_a_chained_command_does_not_hide_a_refusal(self):
        m = run.parse_transcript(run.Patterns(), [
            use("1", "tx exec <<'TX'\nbad\nTX\ntx diff"),
            res("1", "error: the value of `where` has braces that do not match\n\n"
                     "error: program rejected with 1 error; nothing staged\n"),
            use("2", "tx exec <<'TX'\nok\nTX\ntx diff | head -5"), res("2", "OK tx#1 line 1: replace a.c"),
            use("3", "tx exec <<'TX'\nok\nTX\nfalse"), res("3", "Exit code 1\nOK tx#2 line 1: replace a.c", True),
            use("4", "tx exec <<'TX' 2>&1 | head -2\nbad\nTX"), res("4", "error: bad value\n  --> program:2"),
        ])
        self.assertEqual((m.exec_calls, m.exec_rejects, m.first_exec_ok), (4, 2, False))
        self.assertIn("nothing staged", m.reject_texts[0])

    def test_classify(self):
        m = run.parse_transcript(run.Patterns(), self.sample())
        self.assertIsNone(run.classify(m, True, False, None))
        self.assertEqual(run.classify(m, False, False, None), "wrong_result")
        self.assertEqual(run.classify(m, False, True, None), "timeout")
        self.assertEqual(run.classify(m, False, False, "boom"), "harness")
        m.committed = False
        self.assertEqual(run.classify(m, False, False, None), "tool_denied")


def cursor(sub: str, cmd: str, result: dict) -> str:
    call = {"shellToolCall": {"args": {"command": cmd}, "result": result}}
    return json.dumps({"type": "tool_call", "subtype": sub, "tool_call": call})


class CursorTranscriptTest(unittest.TestCase):
    def test_counts(self):
        bad, ok = "tx exec <<'TX'\nbad\nTX", "tx exec <<'TX'\nok\nTX"
        m = run.parse_transcript(run.Patterns(), [
            cursor("started", bad, {}),
            cursor("completed", bad, {"failure": {"exitCode": 3, "stderr": "error: bad value"}}),
            cursor("started", ok, {}),
            cursor("completed", ok, {"success": {"stdout": "OK tx#1"}}),
            cursor("started", "cat a.c", {}),
            cursor("completed", "cat a.c", {"rejected": {"reason": "denied"}}),
            json.dumps({"type": "tool_call", "subtype": "completed", "tool_call": {"readToolCall": {}}}),
            cursor("started", "tx commit", {}),
            cursor("completed", "tx commit", {"success": {"exitCode": 0, "stdout": "COMMITTED"}}),
        ])
        self.assertEqual((m.tool_calls, m.exec_calls, m.exec_rejects, m.first_exec_ok), (4, 2, 1, False))
        self.assertEqual((m.denied_calls, m.non_tx_calls, m.committed), (1, 1, True))
        self.assertIn("error: bad value", m.reject_texts[0])


class SampleTest(unittest.TestCase):
    def test_per_repo_cap_and_seed(self):
        dirs = [Path(f"/x/{r}/{i}") for r in "ab" for i in range(4)]
        s = run.sample(dirs, 10, 1, 2)
        self.assertEqual(len(s), 4)
        self.assertEqual(s, run.sample(dirs, 10, 1, 2))


class DenyTest(unittest.TestCase):
    def test_pipe_targets_allowed_and_mutators_denied(self):
        s = run.make_settings(run.parser().parse_args(["run", "--out", "x"]))
        self.assertEqual(s.model, "sonnet")
        denied = {t[len("Bash("):-len(":*)")] for t in s.deny.split()}
        for c in ("head", "tail", "grep", "wc", "sort"):
            self.assertNotIn(c, denied)
        for c in ("cat", "sed", "rg", "find", "git", "cp", "mv", "rm", "python3"):
            self.assertIn(c, denied)


if __name__ == "__main__":
    unittest.main()
