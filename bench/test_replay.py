#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Unit tests for the offline replay (bench/replay.py). No agent call; the end-to-end
test uses target/release/tx and is skipped without it."""

from __future__ import annotations

import gzip
import json
import sys
import tempfile
import unittest
from pathlib import Path

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import replay
import run

TX = BENCH_DIR.parent / "target" / "release" / "tx"
OLD_WS = "/private/var/folders/old-ws"
REJECTED = "Exit code 3\nerror: expected `where`"
PROGRAM = """tx exec --intent "two to 2" <<'TX'
sub
  file
    | a.txt
  target
    | all lines
  find
    | two
  with
    | 2
  expect
    | 1
end
TX"""


def init() -> str:
    return json.dumps({"type": "system", "subtype": "init", "cwd": OLD_WS})


def use(i: str, cmd: str, **extra: str) -> str:
    block = {"type": "tool_use", "id": i, "name": "Bash", "input": {"command": cmd, **extra}}
    return json.dumps({"type": "assistant", "message": {"content": [block]}})


def res(i: str, text: str, err: bool = False) -> str:
    block = {"type": "tool_result", "tool_use_id": i, "content": text, "is_error": err}
    return json.dumps({"type": "user", "message": {"content": [block]}})


def put(root: Path, rel: str, data: bytes) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(data)


class ReadTranscriptTest(unittest.TestCase):
    def test_keeps_tx_calls_in_order_and_reads_the_verdict(self) -> None:
        lines = [
            init(),
            use("h", "tx exec --help"), res("h", "notation ..."),
            use("d", "tx exec <<'TX'\nx\nTX"), res("d", "This command requires approval", err=True),
            use("v", PROGRAM, intent="x"), res("v", "<tool_use_error>InputValidationError: unexpected parameter", err=True),
            use("r", PROGRAM), res("r", REJECTED, err=True),
            use("a", f"cd {OLD_WS} && {PROGRAM}"), res("a", "OK tx#1 line 1: sub 1 substitution in a.txt@v1"),
            use("c", "tx commit"), res("c", "COMMITTED 1 files: a.txt"),
        ]
        t = replay.read_transcript(run.Patterns(), lines)
        self.assertEqual(t.cwd, OLD_WS)
        self.assertEqual([(c.program, c.accepted, c.ran) for c in t.calls],
                         [(True, False, False), (True, False, True), (True, True, True), (False, False, True)])
        self.assertEqual(len(t.programs), 3)

    def test_rewrite_covers_both_spellings_of_the_macos_temp_folder(self) -> None:
        ws = Path("/tmp/new")
        self.assertEqual(replay.rewrite(f"cd {OLD_WS} && cd /var/folders/old-ws", OLD_WS, ws),
                         "cd /tmp/new && cd /tmp/new")


class DecideTest(unittest.TestCase):
    def test_first_ok_verdicts(self) -> None:
        self.assertEqual(replay.decide_first_ok(True, True, True), "pass")
        self.assertEqual(replay.decide_first_ok(False, True, False), "fail")
        self.assertEqual(replay.decide_first_ok(False, True, True), "fixed")
        self.assertEqual(replay.decide_first_ok(True, True, False), "regressed")
        self.assertEqual(replay.decide_first_ok(True, False, True), "regressed")


class ParseCallTest(unittest.TestCase):
    def test_only_the_write_subcommands_are_parsed(self) -> None:
        ws = Path("/tmp/new")
        for command in ("tx status", "tx init /tmp/x", "tx watch", "tx --agent x hook"):
            with self.subTest(command=command), self.assertRaises(replay.Unsupported):
                replay.parse_call(command, ws)
        self.assertEqual(replay.parse_call("tx --agent x commit a.txt", ws)[0], ["tx", "commit", "a.txt"])

    def test_dash_heredoc_strips_leading_tabs_like_bash(self) -> None:
        ws = Path("/tmp/new")
        command = "tx exec <<-'TX'\n\treplace\n\t\t  file\n  keep\nTX"
        self.assertEqual(replay.parse_call(command, ws)[1], "replace\n  file\n  keep\n")
        plain = "tx exec <<'TX'\n\treplace\nTX"
        self.assertEqual(replay.parse_call(plain, ws)[1], "\treplace\n")


class SummarizeTest(unittest.TestCase):
    def summary(self, third: replay.Outcome) -> str:
        s = replay.Settings(repo=Path("."), run_dir=Path("run"), out=Path("out.yml"), tasks=frozenset(), jobs=1)
        rows = [{"task": "a-1", "round": 1, "pass": True, "first_exec_ok": True},
                {"task": "b-2", "round": 1, "pass": True, "first_exec_ok": False},
                {"task": "c-3", "round": 1, "pass": True, "first_exec_ok": True}]
        outcomes = [replay.Outcome("a-1", 1, "first_ok", "pass", "", ()),
                    replay.Outcome("b-2", 1, "first_rejected", "rejected", "error: expected `where`", ()),
                    third]
        return replay.summarize(s, rows, outcomes, "tx 0.0.0")

    def test_every_replayed_task_counts_in_both_rates(self) -> None:
        text = self.summary(replay.Outcome("c-3", 1, "first_ok", "pass", "", ()))
        self.assertIn("tasks: 3\nnot replayed, left out: 0\n", text)
        self.assertIn("first-try before: 66.7% (2/3)\nfirst-try now:    66.7% (2/3)\n", text)

    def test_a_task_that_was_not_replayed_counts_in_neither_rate(self) -> None:
        text = self.summary(replay.Outcome("c-3", 1, "harness", "unsupported", "", ("not a plain tx call",)))
        self.assertIn("tasks: 3\nnot replayed, left out: 1\n", text)
        self.assertIn("first-try before: 50.0% (1/2)\nfirst-try now:    50.0% (1/2)\n", text)


@unittest.skipUnless(TX.exists(), "needs target/release/tx")
class ReplayTaskTest(unittest.TestCase):
    def outcome(self, first_result: str, err: bool, passed: bool, commit: str = "tx commit") -> replay.Outcome:
        with tempfile.TemporaryDirectory() as tmp:
            repo, run_dir = Path(tmp, "repo"), Path(tmp, "run")
            task = repo / "bench" / "corpus" / "tasks" / "demo" / "abc1234567"
            put(task, "before/a.txt", b"one\ntwo\n")
            put(task, "after/a.txt", b"one\n2\n")
            (repo / "target" / "release").mkdir(parents=True)
            (repo / "target" / "release" / "tx").symlink_to(TX)
            transcript = run.transcript_path(run_dir, "demo-abc1234567", 1)
            transcript.parent.mkdir(parents=True)
            lines = [init(), use("e", f"cd {OLD_WS} && {PROGRAM}"), res("e", first_result, err),
                     use("c", commit), res("c", "COMMITTED 1 files: a.txt")]
            with gzip.open(transcript, "wt") as f:
                f.write("\n".join(lines) + "\n")
            s = replay.Settings(repo=repo, run_dir=run_dir, out=Path(tmp, "out.yml"), tasks=frozenset(), jobs=1)
            return replay.replay_task(s, {"task": "demo-abc1234567", "round": 1, "pass": passed})

    def test_accepted_first_program_still_passes(self) -> None:
        o = self.outcome("OK tx#1 line 1: sub 1 substitution in a.txt@v1", False, True)
        self.assertEqual((o.group, o.outcome), ("first_ok", "pass"))

    def test_a_program_rejected_before_and_right_now_is_a_gain(self) -> None:
        o = self.outcome(REJECTED, True, False)
        self.assertEqual((o.group, o.outcome), ("first_rejected", "gain"))

    def test_a_command_with_a_tail_is_not_run_and_counts_as_unsupported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            pwned = Path(tmp, "pwned")
            o = self.outcome("OK tx#1 line 1: sub 1 substitution in a.txt@v1", False, True, f"tx commit; touch {pwned}")
            self.assertFalse(pwned.exists())
        self.assertEqual((o.group, o.outcome), ("harness", "unsupported"))


if __name__ == "__main__":
    unittest.main()
