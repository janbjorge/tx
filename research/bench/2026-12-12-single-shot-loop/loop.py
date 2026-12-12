#!/usr/bin/env python3
"""Loop baseline: the first program of the model for every corpus task that adds no file,
on tx with the parser of the working tree. One arm. It ranks the error classes that are left.

  python3 -I loop.py tasks     write tasks.json and prompts/, print the sizes and a cost estimate
  python3 -I loop.py run --budget USD [--limit N] [--workers N]   call the model (paid), write out/runs.jsonl
  python3 -I loop.py score     run each program on tx, write out/scores.jsonl
  python3 -I loop.py report    tables, write out/tables.md

The reference, the task text, the model call and the scorer are those of arm N in
../2026-12-12-single-shot-notation (shot.py, arm_n.py). Needs target/release/tx and bench/corpus/tasks."""
import argparse, collections, importlib.util, json, shutil, statistics, tempfile, threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = HERE.parent / "2026-12-12-single-shot-notation"
_sp = importlib.util.spec_from_file_location("arm_n", SRC / "arm_n.py")
arm_n = importlib.util.module_from_spec(_sp)
_sp.loader.exec_module(arm_n)
shot = arm_n.shot
OUT, SAMPLES = HERE / "out", 3
RUNS, SCORES = OUT / "runs.jsonl", OUT / "scores.jsonl"
shot.prompt = lambda t, arm: (HERE / "prompts" / f"{t}.txt").read_text()
N_USD, N_CHARS, N_CALLS = 1.2066, 456452, 42  # arm N: cost, prompt characters and calls


def rows(path):
    return [json.loads(l) for l in path.read_text().splitlines()]


def cmd_tasks(args):
    spec = arm_n.spec_n(arm_n.new_help())
    assert spec == (SRC / "specs/N.md").read_text(), "the help text is not the help text of arm N"
    (HERE / "prompts").mkdir(exist_ok=True)
    out, skipped, created = [], [], 0
    for mp in sorted(shot.TASKS.glob("*/*/meta.json")):
        meta, t = json.loads(mp.read_text()), f"{mp.parent.parent.name}-{mp.parent.name}"
        if meta.get("created"):
            created += 1
            continue
        try:
            text = spec + shot.task_part(t)
            brace = sum("{" in l or "}" in l for f in meta["files"] for a, b, ops in [shot.changes(mp.parent, f)]
                        for _, i1, i2, j1, j2 in ops for l in a[i1:i2] + b[j1:j2])
        except Exception as e:  # a file that is not text, or a file that the commit removes
            skipped.append((t, repr(e)[:90]))
            continue
        (HERE / "prompts" / f"{t}.txt").write_text(text)
        out.append(dict(task=t, repo=mp.parent.parent.name, edit_shape=meta.get("edit_shape"), changed_lines=meta["changed_lines"],
                        brace_lines=brace, files=len(meta["files"]), prompt_chars=len(text)))
    (HERE / "tasks.json").write_text(json.dumps(out, indent=1) + "\n")
    chars = sorted(r["prompt_chars"] for r in out)
    print("tasks", len(out), "| with a created file, not used", created, "| skipped", len(skipped), skipped)
    print("prompt characters: median", chars[len(chars) // 2], "max", chars[-1], "sum", sum(chars), "| arm N mean", round(N_CHARS / N_CALLS))
    print("largest prompts", [(r["task"], r["prompt_chars"]) for r in sorted(out, key=lambda r: -r["prompt_chars"])[:5]])
    calls = len(out) * SAMPLES
    print(f"calls {calls} | estimate by call {calls * N_USD / N_CALLS:.2f} USD | estimate by prompt characters {sum(chars) * SAMPLES * N_USD / N_CHARS:.2f} USD")


def cmd_run(args):
    OUT.mkdir(exist_ok=True)
    RUNS.touch()
    old = rows(RUNS)
    done = {(r["task"], r["sample"]) for r in old}
    todo = [(r["task"], "L", s) for s in range(1, SAMPLES + 1) for r in rows_tasks() if (r["task"], s) not in done]
    todo = todo[:args.limit] if args.limit else todo
    cwd = tempfile.mkdtemp(prefix="txshot-cwd-")
    lock, state = threading.Lock(), dict(total=sum(r.get("cost") or 0 for r in old), stopped=0, failed=0)

    def work(job):
        with lock:
            if state["total"] >= args.budget:
                state["stopped"] += 1
                return
        try:
            r = shot.call(*job, cwd)
        except Exception as e:
            with lock:
                state["failed"] += 1
                print(*job, "call failed", repr(e)[:120], flush=True)
            return
        with lock:
            state["total"] += r["cost"] or 0
            if r["cost"] is None or r.get("is_error"):  # not kept: the next run makes the call again
                state["failed"] += 1
                print(*job, "no result", r["subtype"], r["rc"], r["stderr"][-120:], flush=True)
                return
            with RUNS.open("a") as fh:
                fh.write(json.dumps(r) + "\n")
            print(*job, round(r["cost"], 4), r["subtype"], r["leaks"] or "", "total", round(state["total"], 4), flush=True)
    with ThreadPoolExecutor(args.workers) as ex:
        list(ex.map(work, todo))
    shutil.rmtree(cwd, ignore_errors=True)
    print("jobs", len(todo), "failed", state["failed"], "not run for the budget", state["stopped"], "total cost", round(state["total"], 4), flush=True)


def rows_tasks():
    return json.loads((HERE / "tasks.json").read_text())


def cmd_score(args):
    arm_n.new_help()
    shot.fits = arm_n.new_fits

    def work(r):
        u = r.get("usage") or {}
        bl = shot.blocks(r.get("result"))
        s = dict(task=r["task"], sample=r["sample"], cost=r["cost"], leaks=r["leaks"], models=r["models"],
                 tokens_in=sum(u.get(k) or 0 for k in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")),
                 tokens_out=u.get("output_tokens") or 0, prompt_chars=r["prompt_chars"], blocks=len(bl))
        if not bl:
            none = dict(valid=False, accepted=False, correct=False, exit=None, cls="no program", by="reply", detail=str(r.get("subtype")))
            return s | dict(strict=none, free=none)
        prog = bl[-1]
        return s | dict(prog=prog, prog_lines=prog.count("\n"), forms=arm_n.forms(prog),
                        strict=arm_n.judge(r["task"], prog, False), free=arm_n.judge(r["task"], prog, True))
    with ThreadPoolExecutor(6) as ex:
        scores = list(ex.map(work, rows(RUNS)))
    SCORES.write_text("".join(json.dumps(s) + "\n" for s in scores))
    print(sorted(collections.Counter(s["strict"]["cls"].split(":")[0] for s in scores).items()))


def cmd_report(args):
    sc, meta, pct = rows(SCORES), {r["task"]: r for r in rows_tasks()}, shot.pct
    n, tasks = len(sc), sorted({s["task"] for s in sc})
    ok = lambda s: s["strict"]["correct"]
    grp = lambda s: s["strict"]["cls"].split(":")[0]
    o = ["## Counts", "", f"- tasks {len(tasks)}, programs {n}, samples for each task {sorted(collections.Counter(collections.Counter(s['task'] for s in sc).values()).items())}"]
    o += [f"- {name}: {pct(sum(s[m][k] for s in sc), n)}" for name, m, k in (
        ("valid (tx reads the program)", "strict", "valid"), ("accepted", "strict", "accepted"), ("correct", "strict", "correct"),
        ("accepted, free reading", "free", "accepted"), ("correct, free reading", "free", "correct"))]
    o += ["", "## Results by group", "", "| group | programs | tasks with one or more |", "|---|---|---|"]
    for g, c in collections.Counter(grp(s) for s in sc).most_common():
        o.append(f"| {g} | {pct(c, n)} | {pct(len({s['task'] for s in sc if grp(s) == g}), len(tasks))} |")
    o += ["", "## Error classes", "", "| found by | exit | class | programs | tasks |", "|---|---|---|---|---|"]
    c = collections.Counter((s["strict"]["by"], s["strict"]["exit"], s["strict"]["cls"]) for s in sc if not ok(s))
    for (who, code, cls), k in sorted(c.items(), key=lambda kv: (-kv[1], kv[0][2])):
        o.append(f"| {who} | {code if code is not None else '-'} | {cls.replace('|', '/')} | {k} | {len({s['task'] for s in sc if s['strict']['cls'] == cls})} |")
    for title, key in (("edit shape", lambda t: meta[t]["edit_shape"]), ("a brace in a changed line", lambda t: "yes" if meta[t]["brace_lines"] else "no"),
                       ("files in the task", lambda t: "1" if meta[t]["files"] == 1 else "2 or more"), ("repo", lambda t: meta[t]["repo"])):
        o += ["", f"## By {title}", "", f"| {title} | tasks | correct | refused, exit 3 | exit 2 | accepted, wrong files |", "|---|---|---|---|---|---|"]
        for v in sorted({key(t) for t in tasks}):
            S = [s for s in sc if key(s["task"]) == v]
            o.append(f"| {v} | {len({s['task'] for s in S})} | {pct(sum(ok(s) for s in S), len(S))} | {pct(sum(s['strict']['exit'] == 3 for s in S), len(S))} | "
                     f"{pct(sum(s['strict']['exit'] == 2 for s in S), len(S))} | {pct(sum(s['strict']['accepted'] and not ok(s) for s in S), len(S))} |")
    per = collections.Counter(sum(ok(s) for s in sc if s["task"] == t) for t in tasks)
    o += ["", "## Tasks by the number of correct samples", ""] + [f"- {k} of {SAMPLES}: {pct(per[k], len(tasks))}" for k in range(SAMPLES + 1)]
    acc = [s for s in sc if s["strict"]["accepted"]]
    o += ["", "## Accepted programs with wrong files", "", f"- {pct(sum(not ok(s) for s in acc), len(acc))}"]
    o += [f"- {cls}: {k}" for cls, k in collections.Counter(s["strict"]["cls"] for s in acc if not ok(s)).most_common()]
    F = [s["forms"] for s in sc if "forms" in s]
    o += ["", "## The form of the text fields", "", f"- one-line text fields: {sum(f['one'] for f in F)}",
          f"- of these, texts that the old rule refuses: {sum(f['one_old_refuses'] for f in F)} in {sum(f['one_old_refuses'] > 0 for f in F)} programs",
          f"- blocks of one line that fit the one-line form (an error): {sum(f['block1_fits'] for f in F)} in {sum(f['block1_fits'] > 0 for f in F)} programs"]
    old = [s for s in rows(SRC / "out/scores-n.jsonl")]
    both = sorted({s["task"] for s in old} & set(tasks))
    o += ["", "## The 21 tasks of arm N, again", "", f"- arm N: {pct(sum(ok(s) for s in old), len(old))} correct",
          f"- this run, the same {len(both)} tasks: {pct(sum(ok(s) for s in sc if s['task'] in both), sum(s['task'] in both for s in sc))} correct",
          f"- this run, the other tasks: {pct(sum(ok(s) for s in sc if s['task'] not in both), sum(s['task'] not in both for s in sc))} correct"]
    cost = sum(s["cost"] or 0 for s in sc)
    o += ["", "## Tokens, cost and checks", "", f"- calls {n}, cost {cost:.4f} USD, {cost / n:.4f} USD for each call",
          f"- input tokens {sum(s['tokens_in'] for s in sc)}, output tokens {sum(s['tokens_out'] for s in sc)}",
          f"- program lines: median {statistics.median(s.get('prog_lines', 0) for s in sc)}",
          f"- models: {sorted({m for s in sc for m in s['models']})}", f"- calls with a leak marker: {sum(bool(s['leaks']) for s in sc)}",
          f"- replies with no fenced block: {sum(s['blocks'] == 0 for s in sc)}", f"- replies with more than one fenced block: {sum(s['blocks'] > 1 for s in sc)}",
          f"- rows {n}, keys {len({(s['task'], s['sample']) for s in sc})}"]
    (OUT / "tables.md").write_text("\n".join(o) + "\n")
    print("\n".join(o))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("tasks", "score", "report"):
        sub.add_parser(name)
    run = sub.add_parser("run")
    run.add_argument("--budget", type=float, required=True)
    run.add_argument("--limit", type=int, default=0)
    run.add_argument("--workers", type=int, default=6)
    args = ap.parse_args()
    {"tasks": cmd_tasks, "run": cmd_run, "score": cmd_score, "report": cmd_report}[args.cmd](args)
