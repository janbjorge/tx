#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Mode A runner (T7, D12): the agent gets the real diff of a corpus task and
must make it with the tx CLI. Only the edit language is measured.

Run the same command again to resume: rows already in results.yml are skipped.

  uv run --no-project --python 3.14 --script bench/run.py run --sample 3 --repeat 2 --out /tmp/x
  uv run --no-project --python 3.14 --script bench/run.py rescore /tmp/x
"""

from __future__ import annotations

import argparse
import gzip
import json
import os
import random
import re
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, NamedTuple

import strict_yaml

# Ctrl-C sets STOP and kills the agents in LIVE; a task cut off that way saves no row.
STOP = threading.Event()
LIVE: set[subprocess.Popen] = set()

# Settings


@dataclass(frozen=True)
class Patterns:
    """How the runner reads agent shell calls and tx output."""

    tx_call: re.Pattern[str] = re.compile(r"(?:^|[;&|(\s])tx\s+(?:--\S+(?:\s+\S+)?\s+)*(exec|commit)\b")
    tx_only: re.Pattern[str] = re.compile(r"\s*(cd [^;&|]*(&&|;)\s*)?tx\b")
    exit_code: re.Pattern[str] = re.compile(r"Exit code:? (\d+)")
    denied: re.Pattern[str] = re.compile(r"permission|denied|not allowed|requires approval|haven't granted",
                                         re.IGNORECASE)
    help_call: re.Pattern[str] = re.compile(r"\btx\b[^\n]*?(?:--help|\s-h\b)|\btx\s+help\b")
    # shortcut: a program on stdin, found by shell shape; fine for agent calls
    program: re.Pattern[str] = re.compile(r"<<|<\s*[^<\s]|\|\s*tx\b")
    rejected: re.Pattern[str] = re.compile(r"^error: program rejected with \d+ errors?; nothing staged",
                                           re.MULTILINE)
    error_line: re.Pattern[str] = re.compile(r"^error: ", re.MULTILINE)

    def exec_failed(self, code: int, text: str) -> bool:
        """True when tx refused the program. The exit code alone misleads: after a
        chained command such as tx diff, the shell exits with the code of that command."""
        if self.rejected.search(text):
            return True
        return "OK tx#" not in text and (code != 0 or bool(self.error_line.search(text)))

    def first_line(self, text: str) -> str:
        """First line of a reject that says what went wrong (not the exit code line)."""
        for ln in text.splitlines():
            ln = ln.strip()
            if ln and not self.exit_code.match(ln):
                return ln[:120]
        return ""


class Selection(NamedTuple):
    """Which corpus tasks a run takes."""

    tasks: tuple[str, ...]  # task ids; empty means all
    sample: int | None
    per_repo: int | None
    seed: int


@dataclass(frozen=True)
class Settings:
    repo: Path
    out: Path
    selection: Selection
    runner: str
    model: str
    permission_mode: str
    jobs: int
    repeat: int
    patterns: Patterns = field(default_factory=Patterns)
    timeout_s: int = 900
    # Plugins of the host setup: a transcript that names one was not isolated.
    leak_markers: tuple[str, ...] = ("rekal", "caveman", "ponytail")
    # Read-only commands that default permission mode would auto-allow; the agent gets tx only.
    denied_commands: tuple[str, ...] = ("ls", "cat", "rg", "find", "sed", "awk", "diff", "git", "echo",
                                        "printf", "python3", "cp", "mv", "rm")
    prompt: str = """Apply this change to the files in the current directory.
Use only the tx CLI to read and edit files: run `tx --help` and `tx exec --help` to learn it.
Run `tx commit` when you are done.
Each shell call may hold only tx commands: the harness denies a call that holds any other command, such as echo, sed, grep, cat or a loop.

The change, as a unified diff:

{diff}"""

    @property
    def tasks_dir(self) -> Path:
        return self.repo / "bench" / "corpus" / "tasks"

    @property
    def tx_bin_dir(self) -> Path:
        return self.repo / "target" / "release"

    @property
    def deny(self) -> str:
        return " ".join(f"Bash({c}:*)" for c in self.denied_commands)


def make_settings(args: argparse.Namespace) -> Settings:
    """The settings of one run, read once from the command line."""
    return Settings(
        repo=Path(__file__).resolve().parent.parent,
        out=args.out,
        selection=Selection(tasks=tuple(args.tasks or ()), sample=args.sample, per_repo=args.per_repo,
                            seed=args.seed),
        runner=args.runner,
        model=args.model or {"claude": "haiku", "cursor": "cursor-grok-4.6-high", "pi": "deepseek-flash"}[args.runner],
        permission_mode=args.permission_mode,
        jobs=args.jobs,
        repeat=args.repeat,
    )


# Tasks


def discover(tasks_dir: Path) -> list[Path]:
    return sorted(p.parent for p in tasks_dir.glob("*/*/meta.yml"))


def task_id(d: Path) -> str:
    return f"{d.parent.name}-{d.name}"


def transcript_path(out: Path, task: str, round_no: int | None) -> Path:
    name = f"{task}-r{round_no}" if round_no else task  # rows from before --repeat have no round
    return out / "transcripts" / f"{name}.jsonl.gz"


def sample(dirs: list[Path], n: int | None, seed: int, per_repo: int | None) -> list[Path]:
    dirs = list(dirs)
    random.Random(seed).shuffle(dirs)
    out, seen = [], defaultdict(int)
    for d in dirs:
        if per_repo is not None and seen[d.parent.name] >= per_repo:
            continue
        seen[d.parent.name] += 1
        out.append(d)
    return sorted(out[:n] if n else out)


def select(dirs: list[Path], sel: Selection) -> list[Path]:
    if sel.tasks:
        unknown = set(sel.tasks) - {task_id(d) for d in dirs}
        if unknown:
            raise SystemExit(f"unknown task ids: {' '.join(sorted(unknown))}")
        dirs = [d for d in dirs if task_id(d) in sel.tasks]
    return sample(dirs, sel.sample, sel.seed, sel.per_repo)


def write_diff(before: Path, after: Path) -> str:
    """Unified diff before -> after with workspace-relative a/ b/ paths."""
    with tempfile.TemporaryDirectory(prefix="txbench-diff-") as tmp:
        (Path(tmp) / "a").mkdir()
        if before.is_dir():  # a task that only creates files has no before/
            shutil.copytree(before, Path(tmp) / "a", dirs_exist_ok=True)
        shutil.copytree(after, Path(tmp) / "b")
        env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
        r = subprocess.run(
            ["git", "-c", "core.quotepath=false", "diff", "--no-index", "--no-color", "a", "b"],
            cwd=tmp, capture_output=True, env=env, check=False,
        )
    if r.returncode not in (0, 1):
        raise RuntimeError(r.stderr.decode(errors="replace"))
    # shortcut: header rewrite is by prefix on header lines only; fine for this corpus.
    lines = []
    for ln in r.stdout.decode(errors="replace").split("\n"):
        if ln.startswith(("diff --git ", "--- ", "+++ ", "rename ", "copy ")):
            ln = ln.replace("a/a/", "a/").replace("b/b/", "b/")
        lines.append(ln)
    return "\n".join(lines)


def files_under(root: Path) -> dict[str, Path]:
    return {p.relative_to(root).as_posix(): p for p in root.rglob("*") if p.is_file()}


def compare_trees(workspace: Path, after: Path, ignore: tuple[str, ...] = (".tx",)) -> list[str]:
    """Byte-for-byte compare; returns problems (missing, extra, different)."""
    got = {k: v for k, v in files_under(workspace).items() if k.split("/")[0] not in ignore}
    want = files_under(after)
    problems = [f"missing {k}" for k in sorted(want.keys() - got.keys())]
    problems += [f"extra {k}" for k in sorted(got.keys() - want.keys())]
    problems += [f"different {k}" for k in sorted(want.keys() & got.keys())
                 if want[k].read_bytes() != got[k].read_bytes()]
    return problems


# Transcripts

@dataclass
class Metrics:
    tool_calls: int = 0
    exec_calls: int = 0  # tx exec calls that send a program; help calls do not count
    exec_rejects: int = 0
    help_calls: int = 0
    denied_calls: int = 0
    non_tx_calls: int = 0
    committed: bool = False
    first_exec_ok: bool | None = None  # None until the first exec that sends a program
    result: dict | None = None
    init: dict | None = None
    reject_texts: list[str] = field(default_factory=list)
    cost_usd: float = 0.0  # pi: sum of assistant message costs
    turns: int = 0  # pi: assistant turns, from turn_end events

    def shell(self, p: Patterns, cmd: str, code: int, text: str) -> None:
        """Count one shell call that ran."""
        if not p.tx_only.match(cmd):
            self.non_tx_calls += 1
        sends_program = bool(p.program.search(cmd))
        if p.help_call.search(cmd) and not sends_program:
            self.help_calls += 1
            return
        kinds = set(p.tx_call.findall(cmd))
        if "exec" in kinds and sends_program:
            self.exec_calls += 1
            failed = p.exec_failed(code, text)
            if self.first_exec_ok is None:
                self.first_exec_ok = not failed
            if failed:
                self.exec_rejects += 1
                self.reject_texts.append(text.strip()[:300])
        if "commit" in kinds and code == 0:
            self.committed = True


def claude_result(p: Patterns, m: Metrics, cmd: str, block: dict) -> None:
    content = block.get("content")
    text = content if isinstance(content, str) else "\n".join(
        b.get("text", "") for b in content or [] if isinstance(b, dict))
    code = 0
    if block.get("is_error"):
        exit_code = p.exit_code.search(text)
        if not exit_code and p.denied.search(text):
            m.denied_calls += 1
            return
        code = int(exit_code.group(1)) if exit_code else 1
    m.shell(p, cmd, code, text)


def cursor_tool_call(p: Patterns, m: Metrics, ev: dict) -> None:
    if ev.get("subtype") == "started":
        m.tool_calls += 1
    if ev.get("subtype") != "completed":
        return
    shell = (ev.get("tool_call") or {}).get("shellToolCall")
    if shell is None:
        m.non_tx_calls += 1
        return
    res = shell.get("result") or {}
    outcome = next((k for k in ("success", "failure") if k in res), None)
    payload = (res[outcome] or {}) if outcome else {}
    text = payload.get("interleavedOutput") or (payload.get("stdout") or "") + (payload.get("stderr") or "")
    if not text and res:
        text = json.dumps(res)
    if outcome is None and ("rejected" in res or p.denied.search(text)):
        m.denied_calls += 1
        return
    code = payload.get("exitCode", 0 if outcome == "success" else 1)
    m.shell(p, (shell.get("args") or {}).get("command", ""), code, text)


def pi_tool_call(p: Patterns, m: Metrics, cmd: str, ev: dict) -> None:
    """One pi bash execution, read from its command, exit code and output."""
    m.tool_calls += 1
    if ev.get("toolName") != "bash":
        m.non_tx_calls += 1
        return
    res = ev.get("result") or {}
    structured = res.get("structuredContent") or {}
    text = structured.get("output") or "".join(
        b.get("text", "") for b in (res.get("content") or []) if isinstance(b, dict))
    m.shell(p, cmd, structured.get("exit_code", 0), text)


def parse_transcript(p: Patterns, lines: list[str]) -> Metrics:
    """Metrics from stream-json lines (Claude, Cursor and pi formats)."""
    m = Metrics()
    commands: dict[str, str] = {}  # Claude tool_use id -> shell command
    pi_commands: dict[str, str] = {}  # pi toolCallId -> bash command
    for ln in lines:
        try:
            ev = json.loads(ln)
        except json.JSONDecodeError:
            continue
        match ev.get("type"):
            case "system" if ev.get("subtype") == "init":
                m.init = ev
            case "result":
                m.result = ev
            case "tool_call":
                cursor_tool_call(p, m, ev)
            case "assistant":
                for b in ev.get("message", {}).get("content", []):
                    if b.get("type") == "tool_use":
                        m.tool_calls += 1
                        commands[b["id"]] = (b.get("input") or {}).get("command", "")
            case "user":
                content = ev.get("message", {}).get("content")
                for b in content if isinstance(content, list) else []:
                    if b.get("type") == "tool_result" and b.get("tool_use_id") in commands:
                        claude_result(p, m, commands[b["tool_use_id"]], b)
            case "tool_execution_start":
                if ev.get("toolName") == "bash":
                    pi_commands[ev.get("toolCallId")] = (ev.get("args") or {}).get("command", "")
            case "tool_execution_end":
                pi_tool_call(p, m, pi_commands.get(ev.get("toolCallId"), ""), ev)
            case "message_end":
                if ev.get("message", {}).get("role") == "assistant":
                    usage = (ev.get("message") or {}).get("usage") or {}
                    m.cost_usd += (usage.get("cost") or {}).get("total") or 0
            case "turn_end":
                m.turns += 1
            case "agent_end":
                m.result = m.result or {"total_cost_usd": m.cost_usd, "num_turns": m.turns}
    return m


def classify(m: Metrics, passed: bool, timed_out: bool, harness_err: str | None) -> str | None:
    if passed:
        return None
    if harness_err:
        return "harness"
    if timed_out:
        return "timeout"
    if "budget" in str((m.result or {}).get("subtype", "")):
        return "budget"
    if not m.committed:
        if m.denied_calls:
            return "tool_denied"
        return "notation" if m.exec_rejects else "no_commit"
    return "wrong_result"


def metric_fields(p: Patterns, m: Metrics) -> dict[str, Any]:
    return {
        "first_exec_ok": bool(m.first_exec_ok), "exec_calls": m.exec_calls, "exec_rejects": m.exec_rejects,
        "help_calls": m.help_calls, "tool_calls": m.tool_calls, "denied_calls": m.denied_calls,
        "non_tx_calls": m.non_tx_calls, "committed": m.committed, "reject_texts": m.reject_texts[:3],
        "reject_lines": [p.first_line(t) for t in m.reject_texts],
    }


# One task


def agent_command(s: Settings, ws: Path, prompt: str) -> tuple[list[str], str | None]:
    """The agent command line and its stdin."""
    if s.runner == "cursor":
        return ["agent", "-p", "--output-format", "stream-json", "--model", s.model,
                "--trust", "--force", "--workspace", str(ws), prompt], None
    if s.runner == "pi":
        return ["pi", "-p", "--provider", "deepseek", "--model", s.model, "--mode", "json",
                "--tools", "bash", "--no-skills", "--no-extensions", "--no-context-files",
                "--thinking", "off", "--no-mcp", "--no-session"], prompt
    return ["claude", "-p", "--model", s.model, "--safe-mode", "--strict-mcp-config",
            "--tools", "Bash", "--allowedTools", "Bash(tx:*)",
            "--permission-prompts", "none", "--permission-mode", s.permission_mode,
            "--disallowedTools", s.deny, "--disable-slash-commands", "--no-session-persistence",
            "--output-format", "stream-json", "--verbose", "--max-budget-usd", "1"], prompt


def isolation_leaks(lines: list[str], init: dict, s: Settings) -> list[str]:
    # init lists installed plugin names as metadata; scan everything after it.
    blob = "\n".join(x for x in lines if '"subtype":"init"' not in x.replace(" ", "")).lower()
    leaks = [k for k in s.leak_markers if k in blob]
    if s.runner == "claude":
        leaks += [f"init.{k}" for k in ("skills", "mcp_servers") if init.get(k)]
        if init.get("permissionMode") != s.permission_mode:
            leaks.append(f"init.permissionMode={init.get('permissionMode')}")
        if init and sorted(init.get("tools", [])) != ["Bash"]:
            leaks.append(f"init.tools={init.get('tools')}")
    return leaks


def kill(p: subprocess.Popen) -> None:
    """Kill the agent and every command it started (its own process group)."""
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def run_task(d: Path, s: Settings, round_no: int) -> dict:
    tid = task_id(d)
    meta = strict_yaml.read(d / "meta.yml")
    ws = Path(tempfile.mkdtemp(prefix=f"txbench-{tid}-"))
    env = {**os.environ, "PATH": f"{s.tx_bin_dir}:{os.environ['PATH']}", "TX_ROOT": str(ws), "TX_AGENT": "bench"}
    env.pop("TX_ENFORCE", None)
    lines: list[str] = []
    problems: list[str] = []
    harness_err = exit_err = None
    timed_out = False
    t0 = time.time()
    try:
        if (d / "before").is_dir():  # a task that only creates files has no before/
            shutil.copytree(d / "before", ws, dirs_exist_ok=True)
        # tx works only inside a folder with .tx/, so the workspace starts with one.
        subprocess.run([s.tx_bin_dir / "tx", "init"], cwd=ws, env=env, capture_output=True, check=True)
        cmd, stdin = agent_command(s, ws, s.prompt.format(diff=write_diff(d / "before", d / "after")))
        p = subprocess.Popen(cmd, cwd=ws, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True, start_new_session=True)
        LIVE.add(p)
        try:
            out, err = p.communicate(stdin, timeout=s.timeout_s)
        except subprocess.TimeoutExpired:
            timed_out = True
            kill(p)
            out, err = p.communicate()
        finally:
            LIVE.discard(p)
        lines = out.splitlines()
        if p.returncode != 0 and not timed_out:
            exit_err = f"{s.runner} exit {p.returncode}: {err[-300:]}"
        problems = compare_trees(ws, d / "after")
    except Exception as e:  # noqa: BLE001 - one broken task must not stop the run
        harness_err = f"{type(e).__name__}: {e}"
    finally:
        shutil.rmtree(ws, ignore_errors=True)

    m = parse_transcript(s.patterns, lines)
    if m.result is None and not timed_out and harness_err is None:
        harness_err = exit_err or "no result event"
    passed = not problems and harness_err is None and not timed_out
    r = m.result or {}
    row = {
        "task": tid, "round": round_no, "repo": meta["slug"], "file_types": meta.get("file_types"),
        "edit_shape": meta.get("edit_shape"), "runner": s.runner, "model": s.model,
        **metric_fields(s.patterns, m),
        "cost_usd": r.get("total_cost_usd"),
        "duration_s": r["duration_ms"] / 1000 if r.get("duration_ms") else time.time() - t0,
        "num_turns": r.get("num_turns"), "failure": classify(m, passed, timed_out, harness_err),
        "problems": problems[:5], "harness_err": harness_err,
        "leaks": isolation_leaks(lines, m.init or {}, s), "pass": passed,
    }
    path = transcript_path(s.out, tid, round_no)
    path.parent.mkdir(parents=True, exist_ok=True)
    with gzip.open(path, "wt") as f:
        f.write("\n".join(lines) + "\n")
    return row


# Summary


def pct(a: int, b: int) -> str:
    return f"{100 * a / b:.0f}% ({a}/{b})" if b else "n/a"


def why(r: dict) -> str:
    """The first reject, tree difference or harness error of a run, on one line."""
    return " ".join(str((r["reject_texts"] or r["problems"] or [r["harness_err"] or ""])[0]).split())[:160]


def progress(row: dict, rows: list[dict], n_done: int, n_todo: int, elapsed_s: float) -> str:
    """One line per finished run: the run, the totals over all rows so far, and the time left."""
    verdict = ("PASS first-try" if row["first_exec_ok"] else "PASS") if row["pass"] else f"FAIL {row['failure']}"
    left_min = elapsed_s / n_done * (n_todo - n_done) / 60
    line = (f"[{n_done}/{n_todo}] {row['task']} r{row['round']}: {verdict} | exec {row['exec_calls']} "
            f"rej {row['exec_rejects']} {row['duration_s']:.0f}s ${row['cost_usd'] or 0:.3f} | "
            f"pass {pct(sum(r['pass'] for r in rows), len(rows))} "
            f"first-try {pct(sum(r['pass'] and r['first_exec_ok'] for r in rows), len(rows))} "
            f"${sum(r['cost_usd'] or 0 for r in rows):.2f} | {left_min:.0f}m left")
    return line + f"\n    {why(row)}" if not row["pass"] or row["exec_rejects"] else line


def summarize(rows: list[dict]) -> str:
    faults = sum(r["failure"] == "harness" for r in rows)
    rows = [r for r in rows if r["failure"] != "harness"]
    n = len(rows)

    def total(k: str) -> float:
        return sum(r[k] or 0 for r in rows)

    out = ["# Mode A trial summary", "",
           f"- tasks: {n}", f"- harness faults, left out: {faults}",
           f"- final pass: {pct(sum(r['pass'] for r in rows), n)}",
           f"- first-try pass (pass and first exec ok): {pct(sum(r['pass'] and r['first_exec_ok'] for r in rows), n)}",
           f"- pass with no reject: {pct(sum(r['pass'] and not r['exec_rejects'] for r in rows), n)}",
           f"- cost total: USD {total('cost_usd'):.2f}", f"- duration total: {total('duration_s'):.0f}s",
           (f"- exec calls: {total('exec_calls')}, rejects: {total('exec_rejects')}, "
            f"help calls: {total('help_calls')}, tool calls: {total('tool_calls')}, denied: {total('denied_calls')}"),
           f"- isolation leaks: {sum(bool(r['leaks']) for r in rows)} task(s)", ""]

    def table(title: str, keys) -> None:
        groups = defaultdict(list)
        for r in rows:
            for k in keys(r):
                groups[k].append(r)
        out.extend([f"## {title}", "", "| key | n | pass | first-try | cost USD |", "|---|---|---|---|---|"])
        for k, rs in sorted(groups.items()):
            out.append(f"| {k} | {len(rs)} | {pct(sum(x['pass'] for x in rs), len(rs))} | "
                       f"{pct(sum(x['pass'] and x['first_exec_ok'] for x in rs), len(rs))} | "
                       f"{sum(x['cost_usd'] or 0 for x in rs):.2f} |")
        out.append("")

    table("By repo", lambda r: [r["repo"]])
    table("By file type", lambda r: r["file_types"] or ["?"])
    rejects = Counter(x for r in rows for x in r["reject_lines"])
    out += ["## Rejects by error text", ""]
    out += [f"- {c}x {t}" for t, c in rejects.most_common()] or ["none"]
    out += ["", "## Failures", ""]
    fails = [r for r in rows if not r["pass"]]
    for r in fails:
        out.append(f"- {r['task']}: {r['failure']}: {why(r)}")
    if not fails:
        out.append("none")
    return "\n".join(out) + "\n"


# Commands


def stop_like_ctrl_c(signum: int, frame: Any) -> None:
    raise KeyboardInterrupt


def run_all(s: Settings, dirs: list[Path]) -> None:
    """Run each task s.repeat times; rows already in results.yml are kept and not run again."""
    STOP.clear()
    for sig in (signal.SIGTERM, signal.SIGHUP):  # a kill or a closed terminal must not leave agents running
        signal.signal(sig, stop_like_ctrl_c)
    s.out.mkdir(parents=True, exist_ok=True)
    results = s.out / "results.yml"
    rows = strict_yaml.read(results) if results.exists() and results.stat().st_size else []
    if any(r["failure"] == "harness" for r in rows):  # the harness failed, not the agent: run those again
        rows = [r for r in rows if r["failure"] != "harness"]
        strict_yaml.write(results, rows)
    done = {(r["task"], r.get("round", 1)) for r in rows}
    if done:
        print(f"resume: {len(done)} row(s) already in {results}", flush=True)
    lock = threading.Lock()
    todo = [(d, k) for k in range(1, s.repeat + 1) for d in dirs if (task_id(d), k) not in done]
    t0, n_done = time.time(), 0

    def work(d: Path, round_no: int) -> None:
        nonlocal n_done
        if STOP.is_set():
            return
        row = run_task(d, s, round_no)
        with lock:
            if STOP.is_set():
                return
            rows.append(row)
            n_done += 1
            with results.open("a") as f:
                f.write(strict_yaml.dump([row]))
            print(progress(row, rows, n_done, len(todo), time.time() - t0), flush=True)

    with ThreadPoolExecutor(s.jobs) as ex:
        jobs = [ex.submit(work, d, k) for d, k in todo]
        try:
            for j in jobs:
                j.result()
        except KeyboardInterrupt:
            with lock:
                STOP.set()
            for p in list(LIVE):
                kill(p)
            print("stopped: tasks cut off are not saved; run the same command again to resume", flush=True)
            raise
    (s.out / "summary.md").write_text(summarize(rows))


def rescore(p: Patterns, d: Path) -> None:
    """Recompute metrics from saved transcripts; the rows of the first rescore stay in results.v1.yml."""
    v1 = d / "results.v1.yml"
    if not v1.exists():
        shutil.copy(d / "results.yml", v1)
    rows = strict_yaml.read(d / "results.yml")
    for row in rows:
        with gzip.open(transcript_path(d, row["task"], row.get("round")), "rt") as f:
            m = parse_transcript(p, f.read().splitlines())
        row.update(metric_fields(p, m), failure=classify(m, row["pass"], row["failure"] == "timeout", row["harness_err"]))
    strict_yaml.write(d / "results.yml", rows)
    (d / "summary.md").write_text(summarize(rows))


def parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run", help="run the agent on corpus tasks")
    run.add_argument("--out", type=Path, required=True)
    run.add_argument("--tasks", nargs="*", help="task ids, e.g. ghostty-5bc6588e43")
    run.add_argument("--sample", type=int)
    run.add_argument("--per-repo", type=int, help="at most N tasks per repo")
    run.add_argument("--seed", type=int, default=1)
    run.add_argument("--repeat", type=int, default=1, help="run each task N times")
    run.add_argument("--runner", default="claude", choices=("claude", "cursor", "pi"))
    run.add_argument("--model")
    run.add_argument("--permission-mode", default="auto", choices=("default", "auto"), help="default denies a heredoc that holds { and a quote")
    run.add_argument("--jobs", type=int, default=4)
    sub.add_parser("rescore", help="recompute metrics from saved transcripts").add_argument("dir", type=Path)
    return ap


def main() -> None:
    args = parser().parse_args()
    if args.command == "rescore":
        rescore(Patterns(), args.dir)
        return
    s = make_settings(args)
    dirs = select(discover(s.tasks_dir), s.selection)
    subprocess.run(["cargo", "build", "--release", "-p", "tx-cli"], cwd=s.repo, check=True)
    run_all(s, dirs)


if __name__ == "__main__":
    main()
