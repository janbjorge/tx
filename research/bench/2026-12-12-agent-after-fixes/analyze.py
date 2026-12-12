#!/usr/bin/env python3
"""Compare the agent runs of this folder with the baseline of 2026-12-12 (same 42 tasks, 2 runs each).

  python3 -I analyze.py"""
import collections, json, math, re
from pathlib import Path

HERE = Path(__file__).resolve().parent
BASE = HERE.parent / "2026-12-12-baseline"


def rows(*dirs):
    return [json.loads(l) for d in dirs for l in (d / "results.jsonl").read_text().splitlines() if l.strip()]


def sign(pairs):
    more, fewer = sum(b > a for a, b in pairs), sum(b < a for a, b in pairs)
    n = more + fewer
    p = min(1.0, 2 * sum(math.comb(n, k) for k in range(min(more, fewer) + 1)) / 2**n) if n else 1.0
    return f"higher in {more} tasks, equal in {len(pairs) - n}, lower in {fewer}, sign test p = {p:.3g}"


def cls(text):
    m = re.search(r"^error: (.*)$", text, re.M)
    line = m.group(1) if m else text.strip().splitlines()[0] if text.strip() else "(empty)"
    line = re.sub(r"\x60[^\x60]*\x60", "Q", line)
    line = re.sub(r"\"[^\"]*\"", "Q", line)
    line = re.sub(r"\S+@v\d+|\S+\.\w+\b", "F", line)
    return re.sub(r"\d+", "N", line)[:70]


old, new = rows(BASE / "base-r1", BASE / "base-r2"), rows(HERE / "r1", HERE / "r2")
tasks = sorted({r["task"] for r in old})
assert tasks == sorted({r["task"] for r in new}) and len(old) == len(new) == 84
pct = lambda a, b: f"{a}/{b} ({100 * a / b:.1f}%)"
first = lambda r: bool(r["pass"] and r["first_exec_ok"])
print("| measure | baseline ea1750f | after 1994380 |")
print("| --- | --- | --- |")
for name, f in (("final pass", lambda r: bool(r["pass"])), ("first-try pass", first),
                ("pass with no refusal", lambda r: bool(r["pass"] and r["exec_rejects"] == 0))):
    print(f"| {name} | {pct(sum(map(f, old)), 84)} | {pct(sum(map(f, new)), 84)} |")
tot = lambda R, k: sum(r[k] or 0 for r in R)
print(f"| refused exec calls | {pct(tot(old, 'exec_rejects'), tot(old, 'exec_calls'))} | {pct(tot(new, 'exec_rejects'), tot(new, 'exec_calls'))} |")
for name, k in (("exec calls", "exec_calls"), ("tool calls", "tool_calls"), ("denied calls", "denied_calls"), ("turns", "num_turns")):
    print(f"| {name} | {tot(old, k)} | {tot(new, k)} |")
print(f"| cost, USD | {tot(old, 'cost_usd'):.2f} | {tot(new, 'cost_usd'):.2f} |")
print(f"| cost per task run, USD | {tot(old, 'cost_usd') / 84:.3f} | {tot(new, 'cost_usd') / 84:.3f} |")
print(f"| duration, s | {tot(old, 'duration_s'):.0f} | {tot(new, 'duration_s'):.0f} |")
by = lambda R, f: [sum(f(r) for r in R if r["task"] == t) for t in tasks]
print()
for name, f in (("first-try pass", first), ("refused exec calls", lambda r: r["exec_rejects"]), ("exec calls", lambda r: r["exec_calls"]),
                ("final pass", lambda r: bool(r["pass"])), ("cost", lambda r: r["cost_usd"] or 0)):
    print(f"{name}, after against baseline by task: {sign(list(zip(by(old, f), by(new, f))))}")
print()
print("failures:", "baseline", dict(collections.Counter(str(r["failure"]) for r in old if not r["pass"])), "after", dict(collections.Counter(str(r["failure"]) for r in new if not r["pass"])))
print("failed tasks after:", sorted(collections.Counter(r["task"] for r in new if not r["pass"]).items()))
print("failed tasks baseline:", sorted(collections.Counter(r["task"] for r in old if not r["pass"]).items()))
co, cn = (collections.Counter(cls(t) for r in R for t in r["reject_texts"]) for R in (old, new))
print()
print("| refusal, first error line | baseline | after |")
print("| --- | --- | --- |")
for k in sorted(set(co) | set(cn), key=lambda k: -(co[k] + cn[k])):
    print(f"| {k} | {co[k]} | {cn[k]} |")
print("reject texts recorded:", sum(co.values()), sum(cn.values()))
