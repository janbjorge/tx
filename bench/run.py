#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Mode A runner (T7, D12): the agent gets the real diff of a corpus task and
must make it with the tx CLI. Only the edit language is measured.

  uv run --no-project --python 3.14 --script bench/run.py --sample 3 --out /tmp/x
"""

from __future__ import annotations

import argparse
import gzip
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parent.parent
TASKS = REPO / "bench" / "corpus" / "tasks"
TX_BIN_DIR = REPO / "target" / "release"
TIMEOUT_S = 900
LEAK_MARKERS = ("rekal", "caveman", "ponytail")
# Read-only commands that default permission mode would auto-allow; the arm is tx only.
DENY = "Bash(ls:*) Bash(cat:*)    Bash(rg:*) Bash(find:*)  Bash(sed:*) Bash(awk:*) Bash(diff:*) Bash(git:*)  Bash(echo:*) Bash(printf:*) Bash(python3:*) Bash(cp:*) Bash(mv:*) Bash(rm:*)"
BT = chr(96)

PROMPT = f"""Apply this change to the files in the current directory.
Use only the tx CLI to read and edit files: run {BT}tx --help{BT} and {BT}tx exec --help{BT} to learn it.
Run {BT}tx commit{BT} when you are done.
Each shell call may hold only tx commands: the harness denies a call that holds any other command, such as echo, sed, grep, cat or a loop.

The change, as a unified diff:

""" + "{diff}"

# Arms differ by prompt and tools only; tx is the only one for now.
ARMS = {"tx": {"tools": "Bash", "allowed": "Bash(tx:*)"}}


def discover() -> list[Path]:
    return sorted(p.parent for p in TASKS.glob("*/*/meta.json"))


def task_id(d: Path) -> str:
    return f"{d.parent.name}-{d.name}"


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


def write_diff(before: Path, after: Path) -> str:
    """Unified diff before -> after with workspace-relative a/ b/ paths."""
    with tempfile.TemporaryDirectory(prefix="txbench-diff-") as tmp:
        shutil.copytree(before, Path(tmp) / "a")
        shutil.copytree(after, Path(tmp) / "b")
        env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
        r = subprocess.run(
            ["git", "-c", "core.quotepath=false", "diff", "--no-index", "--no-color", "a", "b"],
            cwd=tmp, capture_output=True, env=env,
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


TX_CALL = re.compile(r"(?:^|[;&|(\s])tx\s+(?:--\S+(?:\s+\S+)?\s+)*(exec|commit)\b")
EXIT_CODE = re.compile(r"Exit code:? (\d+)")
DENIED = re.compile(r"permission|denied|not allowed|requires approval|haven't granted", re.I)
HELP_CALL = re.compile(r"\btx\b[^\n]*?(?:--help|\s-h\b)|\btx\s+help\b")
PROGRAM = re.compile(r"<<|<\s*[^<\s]|\|\s*tx\b")  # shortcut: a program on stdin, found by shell shape; fine for agent calls
REJECTED = re.compile(r"^error: program rejected with \d+ errors?; nothing staged", re.M)
ERROR_LINE = re.compile(r"^error: ", re.M)


@dataclass
class Metrics:
    tool_calls: int = 0
    exec_calls: int = 0  # tx exec calls that send a program; help calls do not count
    exec_rejects: int = 0
    help_calls: int = 0
    denied_calls: int = 0
    non_tx_calls: int = 0
    committed: bool = False
    first_exec_ok: bool = False  # tx accepted the first exec that sent a program
    result: dict | None = None
    init: dict | None = None
    reject_texts: list[str] = field(default_factory=list)


def _text(content) -> str:
    if isinstance(content, str):
        return content
    return "\n".join(b.get("text", "") for b in content or [] if isinstance(b, dict))


def first_line(text: str) -> str:
    """First line of a reject that says what went wrong (not the exit code line)."""
    for ln in text.splitlines():
        ln = ln.strip()
        if ln and not EXIT_CODE.match(ln):
            return ln[:120]
    return ""


def exec_failed(code: int, text: str) -> bool:
    """True when tx refused the program. The exit code alone misleads: after a
    chained command such as tx diff, the shell exits with the code of that command."""
    if REJECTED.search(text):
        return True
    return "OK tx#" not in text and (code != 0 or bool(ERROR_LINE.search(text)))


def _record_shell_cmd(m: Metrics, cmd: str, code: int, text: str, seen_first_exec: bool) -> bool:
    if not re.match(r"\s*(cd [^;&|]*(&&|;)\s*)?tx\b", cmd):
        m.non_tx_calls += 1
    sends_program = bool(PROGRAM.search(cmd))
    if HELP_CALL.search(cmd) and not sends_program:
        m.help_calls += 1
        return seen_first_exec
    kinds = set(TX_CALL.findall(cmd))
    if "exec" in kinds and sends_program:
        m.exec_calls += 1
        failed = exec_failed(code, text)
        if not seen_first_exec:
            seen_first_exec, m.first_exec_ok = True, not failed
        if failed:
            m.exec_rejects += 1
            m.reject_texts.append(text.strip()[:300])
    if "commit" in kinds and code == 0:
        m.committed = True
    return seen_first_exec


def _parse_cursor_tool_call(ev: dict, m: Metrics, seen_first_exec: bool) -> bool:
    sub = ev.get("subtype")
    if sub == "started":
        m.tool_calls += 1
        return seen_first_exec
    if sub != "completed":
        return seen_first_exec
    tc = ev.get("tool_call") or {}
    shell = tc.get("shellToolCall")
    if shell is None:
        m.non_tx_calls += 1
        return seen_first_exec
    cmd = (shell.get("args") or {}).get("command", "")
    res = shell.get("result") or {}
    if "success" in res:
        payload = res["success"] or {}
        code = payload.get("exitCode", 0)
    elif "failure" in res:
        payload = res["failure"] or {}
        code = payload.get("exitCode", 1)
    else:
        payload = {}
        code = 1
    text = payload.get("interleavedOutput") or (
        (payload.get("stdout") or "") + (payload.get("stderr") or "")
    )
    if not text and res:
        text = json.dumps(res)
    if "success" not in res and "failure" not in res and ("rejected" in res or DENIED.search(text)):
        m.denied_calls += 1
        return seen_first_exec
    return _record_shell_cmd(m, cmd, code, text, seen_first_exec)


def parse_transcript(lines: list[str]) -> Metrics:
    """Metrics from stream-json lines (Claude and Cursor formats)."""
    uses: dict[str, dict] = {}
    m = Metrics()
    seen_first_exec = False
    for ln in lines:
        try:
            ev = json.loads(ln)
        except json.JSONDecodeError:
            continue
        t = ev.get("type")
        if t == "system" and ev.get("subtype") == "init":
            m.init = ev
        elif t == "result":
            m.result = ev
        elif t == "tool_call":
            seen_first_exec = _parse_cursor_tool_call(ev, m, seen_first_exec)
        elif t == "assistant":
            for b in ev.get("message", {}).get("content", []):
                if b.get("type") == "tool_use":
                    m.tool_calls += 1
                    uses[b["id"]] = b
        elif t == "user":
            c = ev.get("message", {}).get("content")
            if not isinstance(c, list):
                continue
            for b in c:
                if b.get("type") != "tool_result" or b.get("tool_use_id") not in uses:
                    continue
                cmd = (uses[b["tool_use_id"]].get("input") or {}).get("command", "")
                text = _text(b.get("content"))
                code = 0
                if b.get("is_error"):
                    mm = EXIT_CODE.search(text)
                    code = int(mm.group(1)) if mm else 1
                    if not mm and DENIED.search(text):
                        m.denied_calls += 1
                        continue
                seen_first_exec = _record_shell_cmd(m, cmd, code, text, seen_first_exec)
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


def metric_fields(m: Metrics) -> dict[str, Any]:
    return dict(
        first_exec_ok=m.first_exec_ok, exec_calls=m.exec_calls, exec_rejects=m.exec_rejects,
        help_calls=m.help_calls, tool_calls=m.tool_calls, denied_calls=m.denied_calls,
        non_tx_calls=m.non_tx_calls, committed=m.committed, reject_texts=m.reject_texts[:3],
        reject_lines=[first_line(t) for t in m.reject_texts],
    )


def run_task(d: Path, args, out: Path) -> dict:
    tid = task_id(d)
    meta = json.loads((d / "meta.json").read_text())
    row: dict[str, Any] = dict(task=tid, repo=meta["slug"], file_types=meta.get("file_types"),
               edit_shape=meta.get("edit_shape"), runner=args.runner, arm=args.arm, model=args.model)
    ws = Path(tempfile.mkdtemp(prefix=f"txbench-{tid}-"))
    env = {**os.environ, "PATH": f"{TX_BIN_DIR}:{os.environ['PATH']}",
           "TX_ROOT": str(ws), "TX_AGENT": "bench"}
    env.pop("TX_ENFORCE", None)
    lines: list[str] = []
    timed_out, harness_err, problems = False, None, []
    t0 = time.time()
    try:
        shutil.copytree(d / "before", ws, dirs_exist_ok=True)
        # tx works only inside a folder with .tx/, so the workspace starts with one.
        subprocess.run([str(TX_BIN_DIR / "tx"), "init"], cwd=ws, env=env, capture_output=True, check=True)
        diff = write_diff(d / "before", d / "after")
        prompt = PROMPT.format(diff=diff)
        if args.runner == "claude":
            arm = ARMS[args.arm]
            cmd = ["claude", "-p", "--model", args.model, "--safe-mode", "--strict-mcp-config",
                   "--tools", arm["tools"], "--allowedTools", arm["allowed"],
                   "--permission-prompts", "none", "--permission-mode", args.permission_mode,
                   "--disallowedTools", DENY, "--disable-slash-commands", "--no-session-persistence",
                   "--output-format", "stream-json", "--verbose", "--max-budget-usd", "1"]
            run_kwargs: dict[str, Any] = dict(input=prompt)
        else:
            cmd = ["agent", "-p", "--output-format", "stream-json", "--model", args.model,
                   "--trust", "--force", "--workspace", str(ws), prompt]
            run_kwargs = {}
        try:
            p = subprocess.run(cmd, cwd=ws, env=env, capture_output=True, text=True,
                               timeout=TIMEOUT_S, **run_kwargs)
            lines = p.stdout.splitlines()
            if p.returncode != 0 and not any('"type":"result"' in x.replace(" ", "") for x in lines):
                harness_err = f"{args.runner} exit {p.returncode}: {p.stderr[-300:]}"
        except subprocess.TimeoutExpired as e:
            timed_out = True
            out_b = e.stdout or ""
            lines = (out_b.decode(errors="replace") if isinstance(out_b, bytes) else out_b).splitlines()
        problems = compare_trees(ws, d / "after")
    except Exception as e:  # noqa: BLE001
        harness_err = f"{type(e).__name__}: {e}"
    finally:
        shutil.rmtree(ws, ignore_errors=True)
    m = parse_transcript(lines)
    r = m.result or {}
    if m.result is None and not timed_out and harness_err is None:
        harness_err = "no result event"
    passed = not problems and harness_err is None and not timed_out
    init = m.init or {}
    # init lists installed plugin names as metadata; scan everything after it.
    blob = "\n".join(x for x in lines if '"subtype":"init"' not in x.replace(" ", "")).lower()
    leaks = [k for k in LEAK_MARKERS if k in blob]
    if args.runner == "claude":
        leaks += [f"init.{k}" for k in ("skills", "mcp_servers") if init.get(k)]
        if init.get("permissionMode") != args.permission_mode:
            leaks.append(f"init.permissionMode={init.get('permissionMode')}")
        if init and sorted(init.get("tools", [])) != ["Bash"]:
            leaks.append(f"init.tools={init.get('tools')}")
    row.update(
        metric_fields(m),
        cost_usd=r.get("total_cost_usd"),
        duration_s=(r.get("duration_ms") or (time.time() - t0) * 1000) / 1000,
        num_turns=r.get("num_turns"), failure=classify(m, passed, timed_out, harness_err),
        problems=problems[:5], harness_err=harness_err, leaks=leaks,
    )
    row["pass"] = passed
    (out / "transcripts").mkdir(parents=True, exist_ok=True)
    with gzip.open(out / "transcripts" / f"{tid}.jsonl.gz", "wt") as f:
        f.write("\n".join(lines) + "\n")
    return row


def pct(a: int, b: int) -> str:
    return f"{100 * a / b:.0f}% ({a}/{b})" if b else "n/a"


def summarize(rows: list[dict]) -> str:
    n = len(rows)
    ok = sum(r["pass"] for r in rows)
    first = sum(r["pass"] and r["first_exec_ok"] for r in rows)
    cost = sum(r["cost_usd"] or 0 for r in rows)
    dur = sum(r["duration_s"] or 0 for r in rows)
    out = ["# Mode A trial summary", "",
           f"- tasks: {n}", f"- final pass: {pct(ok, n)}",
           f"- first-try pass (pass and first exec ok): {pct(first, n)}",
           f"- pass with no reject: {pct(sum(r['pass'] and not r['exec_rejects'] for r in rows), n)}",
           f"- cost total: USD {cost:.2f}", f"- duration total: {dur:.0f}s",
           f"- exec calls: {sum(r['exec_calls'] for r in rows)}, rejects: {sum(r['exec_rejects'] for r in rows)}, "
           f"help calls: {sum(r['help_calls'] for r in rows)}, "
           f"tool calls: {sum(r['tool_calls'] for r in rows)}, denied: {sum(r['denied_calls'] for r in rows)}",
           f"- isolation leaks: {sum(bool(r['leaks']) for r in rows)} task(s)", ""]

    def table(title: str, key) -> None:
        g = defaultdict(list)
        for r in rows:
            for k in key(r):
                g[k].append(r)
        out.extend([f"## {title}", "", "| key | n | pass | first-try | cost USD |", "|---|---|---|---|---|"])
        for k, rs in sorted(g.items()):
            out.append(f"| {k} | {len(rs)} | {pct(sum(x['pass'] for x in rs), len(rs))} | "
                       f"{pct(sum(x['pass'] and x['first_exec_ok'] for x in rs), len(rs))} | "
                       f"{sum(x['cost_usd'] or 0 for x in rs):.2f} |")
        out.append("")

    table("By repo", lambda r: [r["repo"]])
    table("By file type", lambda r: r["file_types"] or ["?"])
    rej = Counter(x for r in rows for x in r["reject_lines"])
    out += ["## Rejects by error text", ""]
    out += [f"- {c}x {t}" for t, c in rej.most_common()] or ["none"]
    out.append("")
    out += ["## Failures", ""]
    fails = [r for r in rows if not r["pass"]]
    for r in fails:
        why = (r["reject_texts"] or r["problems"] or [r["harness_err"] or ""])[0]
        out.append(f"- {r['task']}: {r['failure']}: {' '.join(str(why).split())[:160]}")
    if not fails:
        out.append("none")
    return "\n".join(out) + "\n"


def rescore(d: Path) -> None:
    """Recompute metrics from saved transcripts; the old rows stay in results.v1.jsonl."""
    v1 = d / "results.v1.jsonl"
    if not v1.exists():
        shutil.copy(d / "results.jsonl", v1)
    rows = []
    for ln in v1.read_text().splitlines():
        row = json.loads(ln)
        with gzip.open(d / "transcripts" / f"{row['task']}.jsonl.gz", "rt") as f:
            m = parse_transcript(f.read().splitlines())
        row.update(metric_fields(m), failure=classify(m, row["pass"], row["failure"] == "timeout", row["harness_err"]))
        rows.append(row)
    (d / "results.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    (d / "summary.md").write_text(summarize(rows))


def main() -> int:
    if sys.argv[1:2] == ["rescore"]:
        rescore(Path(sys.argv[2]))
        return 0
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--runner", default="claude", choices=("claude", "cursor"))
    ap.add_argument("--arm", default="tx", choices=sorted(ARMS))
    ap.add_argument("--model", default=None)
    ap.add_argument("--sample", type=int)
    ap.add_argument("--per-repo", type=int, help="at most N tasks per repo")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--tasks", nargs="*", help="task ids, e.g. ghostty-5bc6588e43")
    ap.add_argument("--permission-mode", default="default", help="default or auto")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()
    if args.model is None:
        args.model = "sonnet" if args.runner == "claude" else "cursor-grok-4.6-high"

    subprocess.run(["cargo", "build", "--release", "-p", "tx-cli"], cwd=REPO, check=True,
                   capture_output=True)
    dirs = discover()
    if args.tasks:
        dirs = [d for d in dirs if task_id(d) in set(args.tasks)]
    dirs = sample(dirs, args.sample, args.seed, args.per_repo)
    args.out.mkdir(parents=True, exist_ok=True)
    rows, lock = [], threading.Lock()
    res = args.out / "results.jsonl"
    res.write_text("")

    def work(d: Path) -> None:
        row = run_task(d, args, args.out)
        with lock:
            rows.append(row)
            with res.open("a") as f:
                f.write(json.dumps(row) + "\n")
            print(f"{row['task']}: {'PASS' if row['pass'] else 'FAIL ' + str(row['failure'])}", flush=True)

    with ThreadPoolExecutor(args.jobs) as ex:
        list(ex.map(work, dirs))
    (args.out / "summary.md").write_text(summarize(rows))
    return 0


if __name__ == "__main__":
    sys.exit(main())
