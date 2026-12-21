#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Replay the programs of a bench run against the current tx build. No agent, no cost.

Measures a parser or alignment change in minutes instead of a new agent run.
Builds tx, replays each task, writes one row per task to --out, prints a summary.

  uv run --no-project --python 3.14 --script bench/replay.py RUN_DIR --out /tmp/replay.yml

The summary:
  first-try before/now  first-try in the run, and with this build, over the replayed tasks
  regressed             a task that worked before fails now; must be 0
  misread               tx accepts a program but the result is wrong; must be 0
  gain                  a rejected first program is now accepted and right
  as_intended           accepted, and equal to the agent's own fix
  partial               accepted; each line it adds or removes is in after/
  still rejected        the first errors left, by count: the next thing to fix
  unsupported           a recorded command that is not a plain tx call; it is never run,
                        and the task counts in neither first-try rate

Limit: a change to help or error text needs a real run (bench/run.py run --tasks ...).
"""

from __future__ import annotations

import argparse
import dataclasses
import gzip
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from collections.abc import Generator
from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import run
import strict_yaml


@dataclass(frozen=True)
class Settings:
    repo: Path
    run_dir: Path
    out: Path
    tasks: frozenset[str]  # empty means every row of the run
    jobs: int
    patterns: run.Patterns = field(default_factory=run.Patterns)
    timeout_s: int = 60
    # Reads (peek, find, diff, status) change nothing; only these calls are replayed.
    writes: re.Pattern[str] = re.compile(r"\btx\s+(?:--\S+(?:\s+\S+)?\s+)*(exec|commit|undo|reload)\b")

    @property
    def tasks_dir(self) -> Path:
        return self.repo / "bench" / "corpus" / "tasks"

    @property
    def tx(self) -> Path:
        return self.repo / "target" / "release" / "tx"


@dataclass(frozen=True)
class Call:
    """One tx shell call of the agent that ran."""

    command: str
    program: bool  # a tx exec that sends a program
    accepted: bool  # tx accepted the program in the original run; False for other calls
    ran: bool = True  # False when the harness refused the tool call, so tx never saw it


@dataclass(frozen=True)
class Transcript:
    cwd: str  # the workspace of the original run, as the agent wrote it in commands
    calls: tuple[Call, ...]

    @property
    def programs(self) -> tuple[Call, ...]:
        return tuple(c for c in self.calls if c.program)


@dataclass(frozen=True)
class Outcome:
    task: str
    round: int
    group: str  # first_ok, first_rejected, no_exec, harness
    outcome: str
    first_error: str  # the first error line of the first program now, when tx rejects it
    problems: tuple[str, ...]


def result_text(block: dict[str, Any]) -> str:
    content = block.get("content")
    if isinstance(content, str):
        return content
    return "\n".join(b.get("text", "") for b in content or [] if isinstance(b, dict))


def read_transcript(p: run.Patterns, lines: list[str]) -> Transcript:
    """The tx calls of a Claude stream-json transcript, in order. Denied and help calls
    are dropped: a denied call never ran, and a help call changes nothing."""
    cwd = ""
    commands: dict[str, str] = {}
    calls: list[Call] = []
    for ln in lines:
        try:
            ev = json.loads(ln)
        except json.JSONDecodeError:
            continue
        if ev.get("type") == "system" and ev.get("subtype") == "init":
            cwd = ev.get("cwd", "")
        content = ev.get("message", {}).get("content") if ev.get("type") in ("assistant", "user") else None
        for b in content if isinstance(content, list) else []:
            if b.get("type") == "tool_use":
                commands[b["id"]] = (b.get("input") or {}).get("command", "")
            elif b.get("type") == "tool_result" and b.get("tool_use_id") in commands:
                cmd, text = commands[b["tool_use_id"]], result_text(b)
                exit_code = p.exit_code.search(text)
                if b.get("is_error") and not exit_code and p.denied.search(text):
                    continue
                program = bool(p.program.search(cmd)) and "exec" in p.tx_call.findall(cmd)
                if not p.tx_only.match(cmd) or (p.help_call.search(cmd) and not program):
                    continue
                code = (int(exit_code.group(1)) if exit_code else 1) if b.get("is_error") else 0
                ran = "<tool_use_error>" not in text
                calls.append(Call(cmd, program, ran and program and not p.exec_failed(code, text), ran))
    return Transcript(cwd, tuple(calls))


def rewrite(command: str, cwd: str, ws: Path) -> str:
    """Point the paths of the original workspace at the replay workspace."""
    if not cwd:
        return command
    # macOS: the agent may write /private/var/... or /var/... for the same folder.
    for old in sorted({cwd, cwd.removeprefix("/private")}, key=len, reverse=True):
        command = command.replace(old, str(ws))
    return command


def env(s: Settings, ws: Path) -> dict[str, str]:
    e = {**os.environ, "PATH": f"{s.tx.parent}:{os.environ['PATH']}", "TX_ROOT": str(ws), "TX_AGENT": "bench"}
    e.pop("TX_ENFORCE", None)
    return e


@contextmanager
def workspace(s: Settings, task_dir: Path) -> Generator[Path]:
    """A fresh copy of before/ with .tx/, removed on exit."""
    with tempfile.TemporaryDirectory(prefix="txreplay-") as tmp:
        ws = Path(tmp)
        if (task_dir / "before").is_dir():  # a task that only creates files has no before/
            shutil.copytree(task_dir / "before", ws, dirs_exist_ok=True)
        subprocess.run([s.tx, "init"], cwd=ws, env=env(s, ws), capture_output=True, check=True)
        yield ws



class Unsupported(Exception):
    """A recorded command that is not a plain tx call. It is never run."""


HEREDOC = re.compile(r"(?P<head>[^\n]*?)<<(?P<dash>-?)[ \t]*(?P<quote>['\"]?)(?P<tag>\w+)(?P=quote)[ \t]*\n(?P<body>.*?\n)?(?P=tag)",
                     re.DOTALL)
CD = re.compile(r"\s*cd\s+(\S+)\s*(?:&&|;)\s*")
OPERATOR_CHARS = frozenset("();<>|&")
WRITE_COMMANDS = frozenset({"exec", "commit", "undo", "reload"})


def parse_call(command: str, ws: Path) -> tuple[list[str], str | None]:
    """The tx arguments and the stdin text of a recorded command. The command is data
    from an untrusted transcript: only 'cd WS &&', 'TX_AGENT=x', 'tx ARGS', an optional
    '2>&1' and one heredoc are understood. Anything else raises Unsupported."""
    command, stdin = command.strip(), None
    if heredoc := HEREDOC.fullmatch(command):
        command, stdin = heredoc["head"], heredoc["body"] or ""
        if heredoc["dash"]:  # bash strips the leading tabs of each body line for <<-
            stdin = re.sub(r"(?m)^\t+", "", stdin)
        # Text after an early closing line would be a second shell command.
        if re.search(rf"^{heredoc['tag']}[ \t]*$", stdin, re.MULTILINE):
            raise Unsupported("text after the heredoc")
        if heredoc["quote"] != "'" and re.search(r"[$`\\]", stdin):
            raise Unsupported("unquoted heredoc with shell expansion")
    if cd := CD.match(command):
        if cd[1] != str(ws):
            raise Unsupported("cd outside the replay workspace")
        command = command[cd.end():]
    if "$(" in command or "`" in command or "\n" in command:
        raise Unsupported("command substitution or several lines")
    try:
        lexer = shlex.shlex(command, posix=True, punctuation_chars=True)
        lexer.whitespace_split = True
        words = list(lexer)
    except ValueError as e:
        raise Unsupported(str(e)) from e
    if words[-3:] == ["2", ">&", "1"]:  # stderr is captured with stdout anyway
        del words[-3:]
    while words and re.fullmatch(r"TX_AGENT=[\w.-]+", words[0]):
        words.pop(0)  # replay sets its own actor
    for index, word in enumerate(words):  # the workspace is set by the replay already
        if word == "--root" and words[index + 1 : index + 2] in ([str(ws)], ["."]):
            del words[index : index + 2]
            break
    if not words or words[0] != "tx" or any(set(w) <= OPERATOR_CHARS or w.startswith("--root") for w in words):
        raise Unsupported("not a plain tx call")
    if words[1:2] == ["--agent"]:  # replay sets its own actor
        del words[1:3]
    if not words[1:2] or words[1] not in WRITE_COMMANDS:
        raise Unsupported("only exec, commit, undo and reload are replayed")
    return words, stdin


def shell(s: Settings, ws: Path, command: str) -> tuple[int, str]:
    words, stdin = parse_call(command, ws)
    try:
        r = subprocess.run([s.tx, *words[1:]], input=stdin or "", cwd=ws, env=env(s, ws), capture_output=True,
                           text=True, timeout=s.timeout_s, check=False)
    except subprocess.TimeoutExpired:
        return 124, "error: replay timeout"
    return r.returncode, r.stdout + r.stderr


def replay_calls(s: Settings, ws: Path, t: Transcript, calls: tuple[Call, ...]) -> list[tuple[bool, str]]:
    """Run calls in ws; for each program, whether tx accepted it and what it said."""
    said = []
    for c in (call for call in calls if call.ran and s.writes.search(call.command)):
        code, text = shell(s, ws, rewrite(c.command, t.cwd, ws))
        if c.program:
            said.append((not s.patterns.exec_failed(code, text), text))
    return said


@contextmanager
def program_alone(s: Settings, task_dir: Path, t: Transcript, call: Call) -> Generator[tuple[bool, str, Path]]:
    """Replay one program on before/, then tx commit; yields whether tx accepted it,
    what tx said and the workspace."""
    with workspace(s, task_dir) as ws:
        [(ok, text)] = replay_calls(s, ws, t, (call,))
        shell(s, ws, "tx commit")
        yield ok, text, ws


def lines_of(path: Path) -> Counter[str]:
    return Counter(path.read_text(errors="replace").splitlines()) if path.is_file() else Counter()


def changes_within(before: Path, after: Path, ws: Path) -> bool:
    """True when every line the program added or removed is added or removed in
    after/ too: a correct part of the change. Where the lines go is not checked."""
    names = set(run.files_under(after)) | {k for k in run.files_under(ws) if not k.startswith(".tx/")}
    for rel in names:
        b, a, w = lines_of(before / rel), lines_of(after / rel), lines_of(ws / rel)
        if not (w - b <= a - b and b - w <= b - a):
            return False
    return True


def tree_problems(ws: Path, want: Path) -> list[str]:
    """run.compare_trees, with .tx/ left out on both sides."""
    return [p for p in run.compare_trees(ws, want) if not p.split(" ", 1)[1].startswith(".tx/")]


def decide_first_ok(passed_before: bool, first_ok_now: bool, passed_now: bool) -> str:
    if not first_ok_now or (passed_before and not passed_now):
        return "regressed"
    if passed_now and not passed_before:
        return "fixed"
    return "pass" if passed_now else "fail"


def replay_task(s: Settings, row: dict[str, Any]) -> Outcome:
    tid, round_no = row["task"], row.get("round", 1)
    slug, sha = tid.rsplit("-", 1)
    task_dir = s.tasks_dir / slug / sha
    after = task_dir / "after"

    def outcome(group: str, verdict: str, first_error: str = "", problems: list[str] | None = None) -> Outcome:
        return Outcome(tid, round_no, group, verdict, first_error, tuple((problems or [])[:5]))

    try:
        with gzip.open(run.transcript_path(s.run_dir, tid, round_no), "rt") as f:
            t = read_transcript(s.patterns, f.read().splitlines())
        if not t.programs:
            return outcome("no_exec", "no_exec")
        first = t.programs[0]
        if not first.ran:
            return outcome("first_rejected", "rejected", "error: the tool call never reached tx")
        if first.accepted:
            with workspace(s, task_dir) as ws:
                said = replay_calls(s, ws, t, t.calls)
                problems = tree_problems(ws, after)
            ok, text = said[0]
            verdict = decide_first_ok(bool(row["pass"]), ok, not problems)
            return outcome("first_ok", verdict, "" if ok else s.patterns.first_line(text), problems)
        with program_alone(s, task_dir, t, first) as (ok, text, ws):
            if not ok:
                return outcome("first_rejected", "rejected", s.patterns.first_line(text))
            problems = tree_problems(ws, after)
            if not problems:
                return outcome("first_rejected", "gain")
            if changes_within(task_dir / "before", after, ws):
                return outcome("first_rejected", "partial", problems=problems)
            intended = next((c for c in t.programs if c.accepted), None)
            if intended is None:
                return outcome("first_rejected", "misread", problems=problems)
            with program_alone(s, task_dir, t, intended) as (_, _, intent_ws):
                verdict = "misread" if tree_problems(ws, intent_ws) else "as_intended"
            return outcome("first_rejected", verdict, problems=problems)
    except Unsupported as e:
        return outcome("harness", "unsupported", problems=[str(e)])
    except Exception as e:  # noqa: BLE001 - one broken task must not stop the replay
        return outcome("harness", "harness", problems=[f"{type(e).__name__}: {e}"])


def pct(a: int, b: int) -> str:
    return f"{100 * a / b:.1f}% ({a}/{b})" if b else "n/a"


def summarize(s: Settings, rows: list[dict[str, Any]], outcomes: list[Outcome], version: str) -> str:
    # A task that was not replayed has no result now, so it counts in neither rate.
    left_out = {(o.task, o.round) for o in outcomes if o.group == "harness"}
    counted = [r for r in rows if (r["task"], r.get("round", 1)) not in left_out]
    n = len(counted)
    by = Counter((o.group, o.outcome) for o in outcomes)
    before = sum(bool(r["pass"] and r["first_exec_ok"]) for r in counted)
    now = by["first_ok", "pass"] + by["first_ok", "fixed"] + by["first_rejected", "gain"]
    out = [f"replay of {s.run_dir} with {version}", f"tasks: {len(outcomes)}",
           f"not replayed, left out: {len(left_out)}",
           f"first-try before: {pct(before, n)}", f"first-try now:    {pct(now, n)}", ""]
    for group in ("first_ok", "first_rejected", "no_exec", "harness"):
        counts = {o: c for (g, o), c in sorted(by.items()) if g == group}
        if counts:
            out.append(f"{group}: {sum(counts.values())}: " + ", ".join(f"{o} {c}" for o, c in counts.items()))
    for verdict in ("regressed", "fixed", "misread", "as_intended", "unsupported", "harness"):
        ids = [f"{o.task}" for o in outcomes if o.outcome == verdict]
        if ids:
            out += ["", f"{verdict} ({len(ids)}):", *(f"  {i}" for i in ids[:40])]
    errors = Counter(o.first_error for o in outcomes if o.first_error)
    if errors:
        out += ["", "first program still rejected, by first error:", *(f"  {c}x {e}" for e, c in errors.most_common(15))]
    return "\n".join(out) + "\n"


def parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("run_dir", type=Path, help="a run folder with results.yml and transcripts/")
    ap.add_argument("--out", type=Path, required=True, help="YAML file for the rows, one per task")
    ap.add_argument("--tasks", nargs="*", help="only these task ids, e.g. ghostty-5bc6588e43")
    ap.add_argument("--jobs", type=int, default=os.cpu_count() or 4, help="tasks in parallel (default: CPU count)")
    return ap


def main() -> None:
    args = parser().parse_args()
    s = Settings(repo=BENCH_DIR.parent, run_dir=args.run_dir, out=args.out, tasks=frozenset(args.tasks or ()),
                 jobs=args.jobs)
    subprocess.run(["cargo", "build", "--release", "-p", "tx-cli"], cwd=s.repo, check=True)
    version = subprocess.run([s.tx, "--version"], capture_output=True, text=True, check=True).stdout.strip()
    rows: list[dict[str, Any]] = strict_yaml.read(s.run_dir / "results.yml")
    rows = [r for r in rows if not s.tasks or r["task"] in s.tasks]
    outcomes: list[Outcome] = []
    with ThreadPoolExecutor(s.jobs) as ex:
        for done, job in enumerate(as_completed([ex.submit(replay_task, s, r) for r in rows]), 1):
            outcomes.append(job.result())
            if done % 1000 == 0:
                print(f"[{done}/{len(rows)}]", file=sys.stderr, flush=True)
    outcomes.sort(key=lambda o: (o.task, o.round))
    strict_yaml.write(s.out, [dataclasses.asdict(o) for o in outcomes])
    print(summarize(s, rows, outcomes, version), end="")


if __name__ == "__main__":
    main()
