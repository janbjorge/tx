#!/usr/bin/env python3
"""Run the recorded programs of the loop baseline again, on the tx of the working tree.
The help text did not change, so the prompts and the replies stay valid. No model call.

  python3 -I rescore.py TAG    write out/scores-TAG.jsonl, print the change against out/scores.jsonl"""
import collections, importlib.util, json, math, sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
_sp = importlib.util.spec_from_file_location("loop", HERE / "loop.py")
loop = importlib.util.module_from_spec(_sp)
_sp.loader.exec_module(loop)
arm_n, shot = loop.arm_n, loop.shot

tag = sys.argv[1]
arm_n.new_help()
shot.fits = arm_n.new_fits
old = loop.rows(loop.SCORES)


def work(s):
    return {k: s[k] for k in ("task", "sample", "prog")} | dict(strict=arm_n.judge(s["task"], s["prog"], False))


with ThreadPoolExecutor(6) as ex:
    new = list(ex.map(work, old))
(loop.OUT / f"scores-{tag}.jsonl").write_text("".join(json.dumps(s) + "\n" for s in new))
n = len(old)
for name, key in (("valid", "valid"), ("accepted", "accepted"), ("correct", "correct")):
    print(f"{name}: before {shot.pct(sum(s['strict'][key] for s in old), n)} after {shot.pct(sum(s['strict'][key] for s in new), n)}")
grp = lambda s: s["strict"]["cls"].split(":")[0]
moves = collections.Counter((grp(a), grp(b)) for a, b in zip(old, new) if a["strict"]["cls"] != b["strict"]["cls"])
print("programs with a different result:", sum(moves.values()))
for (a, b), k in sorted(moves.items(), key=lambda kv: -kv[1]):
    print(f"  {a} -> {b}: {k}")
print("programs that were correct and are not correct now:", sum(a["strict"]["correct"] and not b["strict"]["correct"] for a, b in zip(old, new)))
tasks = sorted({s["task"] for s in old})
ok = lambda S, t: sum(s["strict"]["correct"] for s in S if s["task"] == t)
d = [ok(new, t) - ok(old, t) for t in tasks]
more, fewer = sum(v > 0 for v in d), sum(v < 0 for v in d)
p = min(1.0, 2 * sum(math.comb(more + fewer, k) for k in range(min(more, fewer) + 1)) / 2 ** (more + fewer))
print(f"by task: more correct in {more}, equal in {len(d) - more - fewer}, fewer in {fewer}, sign test p = {p:.2g}")
per = collections.Counter(ok(new, t) for t in tasks)
print("tasks by correct samples after:", {k: per[k] for k in range(4)})
left = collections.Counter(s["strict"]["cls"] for s in new if not s["strict"]["correct"])
print("classes left:")
for cls, k in left.most_common(8):
    print(f"  {k} | {cls} | tasks {len({s['task'] for s in new if s['strict']['cls'] == cls})}")
