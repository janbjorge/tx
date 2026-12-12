#!/usr/bin/env python3
"""Audit of the single-shot notation run. It reads out/runs.jsonl and out/scores.jsonl and
checks the labels, the prompts, the samples, the converter and the scores again.
Usage: python3 -I audit.py   (needs target/release/tx and bench/corpus/tasks)"""
import collections, difflib, importlib.util, json, shutil, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sp = importlib.util.spec_from_file_location("shot", HERE / "shot.py")
shot = importlib.util.module_from_spec(sp)
sp.loader.exec_module(shot)
runs = [json.loads(l) for l in (HERE / "out/runs.jsonl").read_text().splitlines()]
sc = [json.loads(l) for l in (HERE / "out/scores.jsonl").read_text().splitlines()]
key = lambda r: (r["task"], r["arm"], r["sample"])
S = {key(s): s for s in sc}
tasks = shot.picked()


def raw_tx(t, prog):
    """Run a program on before/ with no code of shot.py: exit code, and diff -r against after/."""
    d = shot.task_dir(t)
    ws = Path(tempfile.mkdtemp(prefix="txaudit-"))
    try:
        shutil.copytree(d / "before", ws, dirs_exist_ok=True)
        subprocess.run([shot.TX, "init"], cwd=ws, env=shot.ENV, capture_output=True, check=True)
        ex = subprocess.run([shot.TX, "exec", "--intent", "audit"], cwd=ws, env=shot.ENV, input=prog, capture_output=True, text=True)
        if ex.returncode:
            return ex.returncode, None
        subprocess.run([shot.TX, "commit"], cwd=ws, env=shot.ENV, capture_output=True, check=True)
        same = subprocess.run(["diff", "-r", "-q", "-x", ".tx", str(ws), str(d / "after")], capture_output=True).returncode == 0
        return 0, same
    finally:
        shutil.rmtree(ws, ignore_errors=True)


print("1 labels")
print("  rows", len(runs), "keys", len({key(r) for r in runs}), "expected", len(tasks) * 3 * 2)
print("  rows whose prompt size is the size of the prompt file of their arm:",
      sum(r["prompt_chars"] == len(shot.prompt(r["task"], r["arm"])) for r in runs))
print("  rows whose prompt size also fits a different arm:",
      sum(any(r["prompt_chars"] == len(shot.prompt(r["task"], a)) for a in shot.ARMS if a != r["arm"]) for r in runs))

print("2 prompts")
specs = {a: (HERE / "specs" / f"{a}.md").read_text() for a in shot.ARMS}
parts = {t: {shot.prompt(t, a)[len(specs[a]):] for a in shot.ARMS} for t in tasks}
print("  tasks with the same task text in the 3 arms:", sum(len(v) == 1 for v in parts.values()), "of", len(tasks))
print("  prompts that start with the reference of their arm:", sum(shot.prompt(t, a).startswith(specs[a]) for t in tasks for a in shot.ARMS))
h = shot.tx_help().split("\n")
a_lines = specs["A"].split("\n")
print("  lines of the A reference that are not lines of the help:")
for l in a_lines:
    if l and l not in h and "  " + l not in h:
        print("    |", l)
for x in "BC":
    d = [l for l in difflib.unified_diff(a_lines, specs[x].split("\n"), lineterm="", n=0) if l[:1] in "+-" and l[:3] not in ("+++", "---")]
    print(f"  A against {x}: lines removed {sum(l[0] == '-' for l in d)}, lines added {sum(l[0] == '+' for l in d)}")

print("3 samples")
for a in shot.ARMS:
    same = sum(S[(t, a, 1)]["prog"] == S[(t, a, 2)]["prog"] for t in tasks)
    print(f"  {a}: tasks whose 2 programs are the same text: {same} of {len(tasks)}")

print("4 the form in the programs")
for a in shot.ARMS:
    one = blk = blk1 = bad = 0
    for s in sc:
        if s["arm"] != a:
            continue
        try:
            items = shot.parse(s["prog"], a, False)
        except shot.Form:
            bad += 1
            continue
        src = s["prog"].split("\n")
        one += sum(bool(shot.ONE.match(l)) for l in src)
        fields = [it for it in items if not isinstance(it, str)]
        blk += sum(len(it[2]) != 1 for it in fields)
        blk1 += sum(len(it[2]) == 1 for it in fields) - sum(bool(shot.ONE.match(l)) for l in src)
    print(f"  {a}: one-line text fields {one}, blocks of several lines {blk}, blocks of one line {blk1}, programs not read {bad}")

print("5 the reader against tx, on A programs that tx parsed")
ok = [s for s in sc if s["arm"] == "A" and s["strict"]["valid"]]
print("  programs", len(ok), "that the reader and the converter give back with no change:",
      sum(shot.to_today(s["prog"], "A", False) == s["prog"] for s in ok))

print("6 round trip of B and C programs: the program is the canonical print of what the checker read")
repaired = []
for s in sc:
    if s["arm"] == "A" or s["strict"]["by"] == "checker":
        continue
    back = shot.render(shot.parse(s["prog"], s["arm"]), s["arm"])
    if back != s["prog"]:
        diff = [l for l in difflib.unified_diff(s["prog"].split("\n"), back.split("\n"), lineterm="", n=0) if l[:1] in "+-" and l[:3] not in ("+++", "---")]
        repaired.append((s, diff))
for a in "BC":
    n = sum(s["arm"] == a and s["strict"]["by"] != "checker" for s in sc)
    print(f"  {a}: programs {n}, with a change in the round trip {sum(s['arm'] == a for s, _ in repaired)}")
for s, diff in repaired:
    print("   ", s["task"], s["arm"], s["sample"], "result", s["strict"]["cls"], [repr(l) for l in diff[:6]])

print("7 C programs that are also programs of today (no text that today's rule refuses): raw in tx")
n = agree = 0
for s in sc:
    if s["arm"] != "C" or s["strict"]["by"] == "checker" or s["strict"]["today"] != s["prog"]:
        continue
    n += 1
    code, same = raw_tx(s["task"], s["prog"])
    agree += (code == s["strict"]["exit"]) and (bool(same) == s["strict"]["correct"])
print("  programs", n, "with the same exit code and the same result as the score", agree)

print("8 each program again, with diff -r and no code of the scorer")
bad = []
for s in sc:
    today = s["strict"].get("today")
    if today is None:
        continue
    code, same = raw_tx(s["task"], today)
    if code != s["strict"]["exit"] or bool(same) != s["strict"]["correct"]:
        bad.append(key(s))
print("  programs run", sum("today" in s["strict"] for s in sc), "that differ from the score", len(bad), bad)
print("  A programs: the text sent to tx is the text of the model:", sum(s["strict"].get("today") == s.get("prog") for s in sc if s["arm"] == "A"), "of 42")

print("9 counts again, from out/scores.jsonl")
for a in shot.ARMS:
    A = [s for s in sc if s["arm"] == a]
    print(f"  {a}: n {len(A)} exit3 {sum(s['strict']['exit'] == 3 for s in A)} checker {sum(s['strict']['by'] == 'checker' for s in A)} "
          f"exit2 {sum(s['strict']['exit'] == 2 for s in A)} exit0 {sum(s['strict']['exit'] == 0 for s in A)} correct {sum(s['strict']['correct'] for s in A)}")

print("10 the collision rate of today's notation in older data, on the tasks of this test")
old = [json.loads(l) | {"run": n} for n in (1, 2) for l in (shot.N1 / f"run{n}.jsonl").read_text().splitlines()]
res = collections.Counter()
for r in old:
    if r["task"] not in tasks:
        continue
    bl = shot.blocks(r.get("result"))
    if not bl:
        res["no program"] += 1
        continue
    code, cls, _ = shot.run_tx(r["task"], bl[-1])
    res[cls.split(":")[0]] += 1
print("  single-shot run of 2026-12-11 (other harness, other prompt tail):", sum(res.values()), "programs", dict(res))
base = collections.Counter()
for n in (1, 2):
    for l in (shot.ROOT / f"research/bench/2026-12-12-baseline/base-r{n}/results.jsonl").read_text().splitlines():
        r = json.loads(l)
        if r["task"] not in tasks:
            continue
        if r["first_exec_ok"]:
            base["first program accepted"] += 1
        elif r["reject_lines"]:
            base["first refused: " + shot.group_of(r["reject_lines"][0])] += 1
        else:
            base["first refused: no error line"] += 1
print("  baseline agent runs, first tx exec of each run:", sum(base.values()), "runs", dict(base))
