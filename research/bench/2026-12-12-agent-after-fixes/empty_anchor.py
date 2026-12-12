#!/usr/bin/env python3
"""The empty first or last in the agent runs of this folder, and a replay on the tx of the working tree.

  python3 -I empty_anchor.py            the counts from the transcripts
  python3 -I empty_anchor.py replay     also run the first exec call of each run again on target/release/tx"""
import collections, gzip, json, re, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
RUNS = [HERE / "r1", HERE / "r2"]
TX = REPO / "target" / "release" / "tx"
EMPTY_ONE = re.compile(r"^  (first|last|with) \{ *\}$")
MSG = re.compile(r"error: (\x60(?:first|last)\x60 has a bad value in braces|an empty value goes in a block|the text of \x60(?:first|last)\x60 is empty)\n\s*--> program:(\d+)")


def calls(path):
    """The tx exec calls of one run, in order: (programs, result text)."""
    out, cmds = [], {}
    for raw in gzip.open(path, "rt").read().splitlines():
        try:
            d = json.loads(raw)
        except ValueError:
            continue
        m = d.get("message") if isinstance(d, dict) else None
        c = m.get("content") if isinstance(m, dict) else None
        for x in c if isinstance(c, list) else []:
            if x.get("type") == "tool_use":
                cmds[x.get("id")] = str((x.get("input") or {}).get("command", ""))
            if x.get("type") == "tool_result":
                cmd = cmds.get(x.get("tool_use_id"), "")
                progs = [m.group(1) + "\n" for m in re.finditer(r"tx exec[^\n]*<<\s*'?TX'?\n(.*?)\nTX", cmd, re.S)]
                if progs:
                    t = x.get("content")
                    out.append((progs, t if isinstance(t, str) else " ".join(y.get("text", "") for y in t if isinstance(y, dict))))
    return out


def runs():
    for d in RUNS:
        for p in sorted((d / "transcripts").iterdir()):
            yield d.name, p.name.split(".")[0], calls(p)


def statements(prog):
    out, cur = [], None
    for line in prog.splitlines():
        if re.match(r"^(insert|replace|delete|move|sub) \{$", line):
            cur = []
            out.append(cur)
        if cur is not None:
            cur.append(line)
    return out


def before(task, path):
    repo, sha = task.rsplit("-", 1)
    p = REPO / "bench/corpus/tasks" / repo / sha / "before" / path
    return p.read_text(errors="replace").splitlines() if p.exists() else None


def empty_anchor_refusal(progs, text):
    lines = progs[-1].splitlines()
    return any(int(n) <= len(lines) and re.match(r"^  (first|last) \{ *\}?$", lines[int(n) - 1]) for _, n in MSG.findall(text))


ALL = list(runs())
refused = hit = total = 0
hit_runs, first_call = set(), 0
kinds, one, block = collections.Counter(), collections.Counter(), collections.Counter()
for run, task, cs in ALL:
    for k, (progs, text) in enumerate(cs):
        total += 1
        bad = "nothing staged" in text
        refused += bad
        if bad and empty_anchor_refusal(progs, text):
            hit += 1
            hit_runs.add((run, task))
            first_call += k == 0
        for prog in progs:
            for st in statements(prog):
                f = next((l for l in st if l.startswith("  file {")), "")
                span = re.search(r"lines (\d+)\.\.(\d+)", next((l for l in st if l.startswith("  target { lines ")), ""))
                for i, line in enumerate(st):
                    m = EMPTY_ONE.match(line)
                    b = re.match(r"^  (first|last|with) \{$", line)
                    if b and i + 2 < len(st) and st[i + 1].strip() == "" and st[i + 2] == "  }":
                        block[b.group(1)] += 1
                    if not m:
                        continue
                    one[m.group(1)] += 1
                    ver = re.search(r"@v(\d+)", f)
                    if m.group(1) == "with" or not span or k or (ver and ver.group(1) != "1"):
                        continue
                    src = before(task, re.sub(r"@v\d+$", "", f[len("  file { "):-2].strip()))
                    n = int(span.group(1) if m.group(1) == "first" else span.group(2))
                    kinds["?" if not src or n > len(src) else "no text" if not src[n - 1].strip() else "text"] += 1
print(f"exec calls {total}, refused {refused}, refused with an empty first or last {hit} ({100 * hit / refused:.1f}% of the refused calls)")
print(f"runs with such a refusal {len(hit_runs)} of {len(ALL)}, tasks {len({t for _, t in hit_runs})}, in the first exec call of the run {first_call}")
print("one-line spellings of an empty value, by field:", dict(one))
print("blocks of one empty line, by field:", dict(block))
print("the file line of an empty first or last, first exec call of a run only:", dict(kinds))

def replay(task, prog):
    """Run one program on a copy of before/ of the task. Returns the exit code and the first error line."""
    repo, sha = task.rsplit("-", 1)
    with tempfile.TemporaryDirectory(prefix="txreplay-") as tmp:
        ws = Path(tmp) / "ws"
        shutil.copytree(REPO / "bench/corpus/tasks" / repo / sha / "before", ws)
        subprocess.run([TX, "init"], cwd=ws, capture_output=True, check=True)
        p = subprocess.run([TX, "exec"], cwd=ws, input=prog, capture_output=True, text=True)
    return p.returncode, next((l for l in (p.stdout + p.stderr).splitlines() if l.startswith("error: ")), "")


if sys.argv[1:] == ["replay"]:
    flips = collections.Counter()
    for run, task, cs in ALL:
        if not cs or len(cs[0][0]) != 1:
            continue
        code, first = replay(task, cs[0][0][0])
        then = "refused" if "nothing staged" in cs[0][1] else "accepted"
        now = "refused" if code else "accepted"
        flips[(then, now)] += 1
        if then != now:
            print(f"  {run} {task}: {then} -> {now} {first[:90]}")
    print("first exec call of a run with one program, in the run and now:", {f"{a} -> {b}": n for (a, b), n in sorted(flips.items())})
    print("the last program of each first exec call that tx refused for an empty first or last, now:")
    for run, task, cs in ALL:
        if cs and "nothing staged" in cs[0][1] and empty_anchor_refusal(*cs[0]):
            code, first = replay(task, cs[0][0][-1])
            print(f"  {run} {task}: exit {code} {first[:90]}")
