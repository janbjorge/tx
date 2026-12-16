#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Unit tests for the mode A runner (bench/run.py). No network, no claude call."""

from __future__ import annotations

import dataclasses
import json
import os
import signal
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import run
import strict_yaml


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


def pi_bash(cmd: str, code: int, out: str) -> list[str]:
    start = {"type": "tool_execution_start", "toolCallId": cmd, "toolName": "bash",
             "args": {"command": cmd}}
    end = {"type": "tool_execution_end", "toolCallId": cmd, "toolName": "bash",
           "result": {"structuredContent": {"exit_code": code, "output": out},
                      "content": [{"type": "text", "text": out}]}, "isError": code != 0}
    return [json.dumps(start), json.dumps(end)]


class PiTranscriptTest(unittest.TestCase):
    def test_counts(self):
        lines: list[str] = []
        for cmd, code, out in [("tx --help", 0, "usage"),
                               ("tx exec <<'TX'\nbad\nTX", 3, "error: bad value"),
                               ("tx exec <<'TX'\nok\nTX", 0, "OK tx#1"),
                               ("cat a.c", 0, "a.c"),
                               ("tx commit", 0, "COMMITTED")]:
            lines += pi_bash(cmd, code, out)
        lines += [json.dumps({"type": "message_end", "message": {"role": "assistant",
                             "usage": {"cost": {"total": 0.001}}}}),
                  json.dumps({"type": "turn_end"}),
                  json.dumps({"type": "turn_end"}),
                  json.dumps({"type": "agent_end"})]
        m = run.parse_transcript(run.Patterns(), lines)
        self.assertEqual((m.tool_calls, m.exec_calls, m.exec_rejects, m.first_exec_ok), (5, 2, 1, False))
        self.assertEqual((m.non_tx_calls, m.help_calls, m.committed), (1, 1, True))
        self.assertEqual((m.cost_usd, m.turns), (0.001, 2))
        self.assertEqual(m.result, {"total_cost_usd": 0.001, "num_turns": 2})


class SampleTest(unittest.TestCase):
    def test_per_repo_cap_and_seed(self):
        dirs = [Path(f"/x/{r}/{i}") for r in "ab" for i in range(4)]
        s = run.sample(dirs, 10, 1, 2)
        self.assertEqual(len(s), 4)
        self.assertEqual(s, run.sample(dirs, 10, 1, 2))


class DenyTest(unittest.TestCase):
    def test_pipe_targets_allowed_and_mutators_denied(self):
        s = run.make_settings(run.parser().parse_args(["run", "--out", "x"]))
        self.assertEqual((s.model, s.permission_mode), ("haiku", "auto"))
        denied = {t[len("Bash("):-len(":*)")] for t in s.deny.split()}
        for c in ("head", "tail", "grep", "wc", "sort"):
            self.assertNotIn(c, denied)
        for c in ("cat", "sed", "rg", "find", "git", "cp", "mv", "rm", "python3"):
            self.assertIn(c, denied)


FAKE_CLAUDE = """#!/usr/bin/env python3
import json, pathlib, sys
sys.stdin.read()
with open(pathlib.Path(__file__).with_name("calls"), "a") as f:
    f.write("call\\n")
print(json.dumps({"type": "result", "total_cost_usd": 0.01, "duration_ms": 5, "num_turns": 1}))
"""


class RunAllTest(unittest.TestCase):
    """run_all with a fake claude and a fake tx: no network, no build."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        task = self.root / "bench" / "corpus" / "tasks" / "demo" / "t1"
        put(task, "before/a.txt", b"x\n")
        put(task, "after/a.txt", b"x\n")
        put(task, "meta.yml", b'slug: "demo"\n')
        bin_dir = self.root / "target" / "release"
        put(bin_dir, "tx", b"#!/bin/sh\nexit 0\n")
        put(bin_dir, "claude", FAKE_CLAUDE.encode())
        for name in ("tx", "claude"):
            (bin_dir / name).chmod(0o755)
        self.calls = bin_dir / "calls"
        self.s = run.Settings(repo=self.root, out=self.root / "out", selection=run.Selection((), None, None, 1),
                              runner="claude", model="m", permission_mode="default", jobs=2, repeat=2)

    def run_all(self, s: run.Settings) -> list[dict]:
        run.run_all(s, run.discover(s.tasks_dir))
        return strict_yaml.read(s.out / "results.yml")

    def test_repeat_runs_each_task_n_times(self):
        rows = self.run_all(self.s)
        self.assertEqual(sorted((r["task"], r["round"], r["pass"]) for r in rows),
                         [("demo-t1", 1, True), ("demo-t1", 2, True)])
        for k in (1, 2):
            self.assertTrue((self.s.out / "transcripts" / f"demo-t1-r{k}.jsonl.gz").exists())

    def test_task_without_before_runs(self):
        task = self.root / "bench" / "corpus" / "tasks" / "demo" / "t2"
        put(task, "after/new.txt", b"y\n")
        put(task, "meta.yml", b'slug: "demo"\n')
        rows = self.run_all(dataclasses.replace(self.s, repeat=1))
        row = next(r for r in rows if r["task"] == "demo-t2")
        self.assertEqual((row["harness_err"], row["failure"]), (None, "no_commit"))

    def test_resume_runs_only_missing_rounds(self):
        self.run_all(dataclasses.replace(self.s, repeat=1))
        rows = self.run_all(self.s)
        self.assertEqual(sorted(r["round"] for r in rows), [1, 2])
        self.assertEqual(self.calls.read_text().count("call"), 2)

    def test_ctrl_c_kills_the_agents_and_saves_no_cut_off_row(self):
        claude = self.root / "target" / "release" / "claude"
        claude.write_bytes(b"#!/bin/sh\nsleep 30\n")
        # A real signal, as Ctrl-C sends: interrupt_main does not wake a blocked wait.
        main = threading.main_thread().ident
        threading.Timer(1, signal.pthread_kill, (main, signal.SIGINT)).start()
        t0 = time.monotonic()
        with self.assertRaises(KeyboardInterrupt):
            self.run_all(self.s)
        self.assertLess(time.monotonic() - t0, 10)
        self.assertFalse((self.s.out / "results.yml").exists())

    def test_sigterm_and_sighup_kill_the_agents_like_ctrl_c(self):
        claude = self.root / "target" / "release" / "claude"
        claude.write_bytes(b"#!/bin/sh\necho $$ >> " + str(self.root / "pids").encode() + b"\nsleep 30\n")
        main = threading.main_thread().ident
        for sig in (signal.SIGTERM, signal.SIGHUP):
            with self.subTest(sig=sig.name):
                (self.root / "pids").unlink(missing_ok=True)
                threading.Timer(1, signal.pthread_kill, (main, sig)).start()
                with self.assertRaises(KeyboardInterrupt):
                    self.run_all(self.s)
                for pid in (self.root / "pids").read_text().split():
                    with self.assertRaises(ProcessLookupError):
                        os.kill(int(pid), 0)

    def test_resume_reruns_harness_rows_but_not_real_failures(self):
        task = self.root / "bench" / "corpus" / "tasks" / "demo" / "t2"
        put(task, "after/new.txt", b"y\n")
        put(task, "meta.yml", b'slug: "demo"\n')
        once = dataclasses.replace(self.s, repeat=1)
        rows = self.run_all(once)
        for row in rows:
            if row["task"] == "demo-t1":
                row.update(failure="harness", harness_err="boom", **{"pass": False})
        strict_yaml.write(once.out / "results.yml", rows)
        rows = self.run_all(once)
        self.assertEqual(self.calls.read_text().count("call"), 3)
        self.assertEqual(sorted((r["task"], r["failure"]) for r in rows),
                         [("demo-t1", None), ("demo-t2", "no_commit")])

    def test_rescore_keeps_rows_added_after_the_first_rescore(self):
        out = self.s.out
        rows = self.run_all(dataclasses.replace(self.s, repeat=1))
        run.rescore(run.Patterns(), out)
        backup = (out / "results.v1.yml").read_text()
        later = rows[0] | {"round": 2}
        transcripts = out / "transcripts"
        (transcripts / "demo-t1-r2.jsonl.gz").write_bytes((transcripts / "demo-t1-r1.jsonl.gz").read_bytes())
        with (out / "results.yml").open("a") as f:
            f.write(strict_yaml.dump([later]))
        run.rescore(run.Patterns(), out)
        self.assertEqual([r["round"] for r in strict_yaml.read(out / "results.yml")], [1, 2])
        self.assertEqual((out / "results.v1.yml").read_text(), backup)


class ProgressTest(unittest.TestCase):
    def row(self, **kw) -> dict:
        return {"task": "demo-t1", "round": 1, "pass": True, "first_exec_ok": True, "failure": None,
                "exec_calls": 1, "exec_rejects": 0, "duration_s": 12.0, "cost_usd": 0.004,
                "reject_texts": [], "problems": [], "harness_err": None} | kw

    def test_line_has_run_totals_time_left_and_first_error(self):
        ok = self.row()
        bad = self.row(task="demo-t2", first_exec_ok=False, failure="wrong_result", exec_rejects=1,
                       reject_texts=["error: expected `where`\n  --> program:3"], **{"pass": False})
        self.assertEqual(run.progress(ok, [ok], 1, 4, 30.0),
                         "[1/4] demo-t1 r1: PASS first-try | exec 1 rej 0 12s $0.004 | "
                         "pass 100% (1/1) first-try 100% (1/1) $0.00 | 2m left")
        self.assertEqual(run.progress(bad, [ok, bad], 2, 4, 60.0),
                         "[2/4] demo-t2 r1: FAIL wrong_result | exec 1 rej 1 12s $0.004 | "
                         "pass 50% (1/2) first-try 50% (1/2) $0.01 | 1m left\n"
                         "    error: expected `where` --> program:3")

    def test_summary_leaves_harness_rows_out_of_the_pass_rate(self):
        extra = {"reject_lines": [], "leaks": [], "help_calls": 0, "tool_calls": 0, "denied_calls": 0,
                 "repo": "demo", "file_types": ["txt"]}
        ok = self.row(**extra)
        fault = self.row(**extra, failure="harness", harness_err="boom", **{"pass": False})
        text = run.summarize([ok, fault])
        self.assertIn("- final pass: 100% (1/1)", text)
        self.assertIn("- harness faults, left out: 1", text)


if __name__ == "__main__":
    unittest.main()
