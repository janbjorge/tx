#!/usr/bin/env python3
"""Arm N of the single-shot notation test: tx after the brace guard left the parser
(ADR-0011, revised 2026-12-12). The tasks, the task text, the model and the call are those
of arm A. The reference is the new text of tx exec --help, cut as for arm A. tx gets each
program as the model wrote it.

  python3 -I arm_n.py specs             write specs/N.md and prompts/*.N.txt, check the examples
  python3 -I arm_n.py run --budget USD  call the model (paid), write out/runs-n.jsonl
  python3 -I arm_n.py score             run each program on tx, write out/scores-n.jsonl
  python3 -I arm_n.py report            arm N against the recorded arms, write out/tables-n.md

Needs target/release/tx with the new parser. The recorded arms A and C are in out/scores.jsonl."""
import argparse, collections, difflib, importlib.util, json, math, shutil, subprocess, tempfile, threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
_sp = importlib.util.spec_from_file_location("shot", HERE / "shot.py")
shot = importlib.util.module_from_spec(_sp)
_sp.loader.exec_module(shot)
RUNS, SCORES = shot.OUT / "runs-n.jsonl", shot.OUT / "scores-n.jsonl"
OLD_FITS = shot.fits


def new_fits(v):
    """True when the new tx takes the text on one line (print.rs block_reason, no brace check)."""
    t = v.lstrip()
    return not (v == "" or any(t.startswith(f + " {") for f in shot.FIELDS) or v.endswith((" ", "\t")))


def new_help():
    h = shot.tx_help()
    assert "tx does not count braces" in h, "target/release/tx has the old parser"
    return h


def spec_n(h):
    """The reference of arm A, made from the new help. The second example keeps the caption of the help."""
    old_caps = shot.CAP2
    shot.fits, shot.CAP2 = new_fits, dict(old_caps, A=shot.examples(h)[1][0])
    try:
        return shot.spec("A", h)
    finally:
        shot.fits, shot.CAP2 = OLD_FITS, old_caps


def cmd_specs(args):
    h = new_help()
    n, a = spec_n(h), (HERE / "specs/A.md").read_text()
    (HERE / "specs/N.md").write_text(n)
    for t in shot.picked():
        pa = shot.prompt(t, "A")
        assert pa.startswith(a), t
        (HERE / "prompts" / f"{t}.N.txt").write_text(n + pa[len(a):])
    d = [l for l in difflib.unified_diff(a.split("\n"), n.split("\n"), lineterm="", n=0) if l[:1] in "+-" and l[:3] not in ("+++", "---")]
    print("A: chars", len(a), "lines", a.count("\n"), "| N: chars", len(n), "lines", n.count("\n"),
          "| lines removed", sum(l[0] == "-" for l in d), "added", sum(l[0] == "+" for l in d))
    print("\n".join(d))
    ws = Path(tempfile.mkdtemp(prefix="txn-"))
    try:
        subprocess.run([shot.TX, "init"], cwd=ws, env=shot.ENV, capture_output=True, check=True)
        for cap, prog in shot.examples(h):
            ex = subprocess.run([shot.TX, "exec", "--intent", "n"], cwd=ws, env=shot.ENV, input=prog, capture_output=True, text=True)
            print("example:", cap, "| exit", ex.returncode, "|", (ex.stdout + ex.stderr).splitlines()[0])
            first = (ex.stdout + ex.stderr).splitlines()[0]
            assert ex.returncode != 3 or "does not exist" in first, "tx does not read an example of its help"
    finally:
        shutil.rmtree(ws, ignore_errors=True)


def cmd_run(args):
    RUNS.touch()
    old = [json.loads(l) for l in RUNS.read_text().splitlines()]
    done = {(r["task"], r["sample"]) for r in old}
    todo = [(t, "N", s) for s in (1, 2) for t in shot.picked() if (t, s) not in done]
    todo = todo[:args.limit] if args.limit else todo
    cwd = tempfile.mkdtemp(prefix="txshot-cwd-")
    lock, state = threading.Lock(), dict(total=sum(r.get("cost") or 0 for r in old), stopped=0)

    def work(job):
        with lock:
            if state["total"] >= args.budget:
                state["stopped"] += 1
                return
        r = shot.call(*job, cwd)
        with lock:
            state["total"] += r["cost"] or 0
            with RUNS.open("a") as fh:
                fh.write(json.dumps(r) + "\n")
            print(*job, r["cost"], r["subtype"], r["leaks"] or "", "total", round(state["total"], 4), flush=True)
    with ThreadPoolExecutor(6) as ex:
        list(ex.map(work, todo))
    shutil.rmtree(cwd, ignore_errors=True)
    print("calls done", len(todo) - state["stopped"], "not run for the budget", state["stopped"], "total cost", round(state["total"], 4))


def judge(t, prog, free):
    """strict: tx gets the program as written. free: each text field is read in the form
    that the model used, and the program is printed in the canonical form of the new tx."""
    s = dict(valid=False, accepted=False, correct=False, exit=None, detail="")
    today = prog
    if free:
        try:
            today = shot.render(shot.parse(prog, "A", False), "A")
        except shot.Form as e:
            return s | dict(cls=f"{e.group}: {e.msg}", by="checker", detail=f"program line {e.line}")
    code, cls, detail = shot.run_tx(t, today)
    return s | dict(valid=code != 3, accepted=code == 0, correct=cls == "correct", exit=code, cls=cls, by="tx", detail=detail, today=today)


def forms(prog):
    """Counts of the form of the text fields in one program."""
    src = prog.split("\n")
    one = [m.group(3) for l in src if (m := shot.ONE.match(l))]
    f = dict(one=len(one), one_old_refuses=sum(not OLD_FITS(v) for v in one), block1=0, block1_fits=0)
    try:
        items = shot.parse(prog, "A", False)
    except shot.Form:
        return f
    for ind, name, vals in (it for it in items if not isinstance(it, str)):
        if len(vals) == 1 and f"{ind}{name} {{ {vals[0]} }}" not in src:
            f["block1"] += 1
            f["block1_fits"] += new_fits(vals[0])
    return f


def cmd_score(args):
    new_help()
    shot.fits = new_fits
    scores = []
    for r in (json.loads(l) for l in RUNS.read_text().splitlines()):
        u = r.get("usage") or {}
        bl = shot.blocks(r.get("result"))
        s = dict(task=r["task"], arm=r["arm"], sample=r["sample"], cost=r["cost"], leaks=r["leaks"], models=r["models"],
                 tokens_in=sum(u.get(k) or 0 for k in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")),
                 tokens_out=u.get("output_tokens") or 0, prompt_chars=r["prompt_chars"], blocks=len(bl),
                 prose=len((r.get("result") or "").strip()) - len((bl[-1] if bl else "").strip()))
        if not bl:
            none = dict(valid=False, accepted=False, correct=False, exit=None, cls="no program", by="reply", detail=str(r.get("subtype")))
            scores.append(s | dict(strict=none, free=none))
            continue
        prog = bl[-1]
        scores.append(s | dict(prog=prog, prog_lines=prog.count("\n"), prog_chars=len(prog), forms=forms(prog),
                               strict=judge(r["task"], prog, False), free=judge(r["task"], prog, True)))
    SCORES.write_text("".join(json.dumps(s) + "\n" for s in scores))
    print(sorted(collections.Counter(s["strict"]["cls"].split(":")[0] for s in scores).items()))


def cmd_report(args):
    old = [json.loads(l) for l in (shot.OUT / "scores.jsonl").read_text().splitlines()]
    by = {"A": [s for s in old if s["arm"] == "A"], "C": [s for s in old if s["arm"] == "C"],
          "N": [json.loads(l) for l in SCORES.read_text().splitlines()]}
    pct, o = shot.pct, []
    o += ["## Counts", "", "A and C are the recorded arms (old parser). N is the new parser with the new help.", "",
          "| arm | programs | valid | accepted | correct | accepted, free reading | correct, free reading |", "|---|---|---|---|---|---|---|"]
    for a, S in by.items():
        o.append(f"| {a} | {len(S)} | " + " | ".join(pct(sum(s[m][k] for s in S), len(S)) for m, k in
                 (("strict", "valid"), ("strict", "accepted"), ("strict", "correct"), ("free", "accepted"), ("free", "correct"))) + " |")
    o += ["", "## Results by group (strict)", "", "| group | A | C | N |", "|---|---|---|---|"]
    groups = collections.Counter((s["strict"]["cls"].split(":")[0], a) for a, S in by.items() for s in S)
    for g in sorted({g for g, _ in groups}, key=lambda g: (g != "correct", g)):
        o.append(f"| {g} | " + " | ".join(pct(groups[(g, a)], len(by[a])) for a in by) + " |")
    o += ["", "## Error classes of arm N (strict)", "", "| found by | exit | class | programs |", "|---|---|---|---|"]
    c = collections.Counter((s["strict"]["by"], s["strict"]["exit"], s["strict"]["cls"]) for s in by["N"] if not s["strict"]["correct"])
    for (who, code, cls), n in sorted(c.items(), key=lambda kv: (-kv[1], kv[0][2])):
        o.append(f"| {who} | {code if code is not None else '-'} | {cls.replace('|', '/')} | {n} |")
    o += ["", "## The form of the text fields in arm N", ""]
    F = [s["forms"] for s in by["N"] if "forms" in s]
    o += [f"- one-line text fields: {sum(f['one'] for f in F)}",
          f"- of these, texts that the old rule refuses: {sum(f['one_old_refuses'] for f in F)} in {sum(f['one_old_refuses'] > 0 for f in F)} programs",
          f"- blocks of one line: {sum(f['block1'] for f in F)}",
          f"- of these, texts that fit the one-line form (an error): {sum(f['block1_fits'] for f in F)} in {sum(f['block1_fits'] > 0 for f in F)} programs"]
    tasks = sorted({s["task"] for s in by["N"]})
    ok = lambda a, t: sum(s["strict"]["correct"] for s in by[a] if s["task"] == t)
    o += ["", "## Per task: correct programs of the 2 samples (strict)", "", "| task | A | C | N |", "|---|---|---|---|"]
    o += [f"| {t} | " + " | ".join(f"{ok(a, t)}/{sum(s['task'] == t for s in by[a])}" for a in by) + " |" for t in tasks]
    o += ["", "## Tasks with a correct program in each sample (strict)", ""]
    o += [f"- {a}: {pct(sum(ok(a, t) == 2 for t in tasks), len(tasks))}" for a in by]
    o += ["", "## Tasks compared: correct programs of the samples (strict)", "",
          "| arms | tasks where the first arm has more | equal | fewer | sign test, two-sided p |", "|---|---|---|---|---|"]
    for x, y in (("N", "A"), ("N", "C")):
        d = [ok(x, t) - ok(y, t) for t in tasks]
        more, fewer = sum(v > 0 for v in d), sum(v < 0 for v in d)
        p = min(1.0, 2 * sum(math.comb(more + fewer, k) for k in range(min(more, fewer) + 1)) / 2 ** (more + fewer))
        o.append(f"| {x} against {y} | {more} | {len(d) - more - fewer} | {fewer} | {p:.3f} |")
    o += ["", "## Accepted programs with a wrong result (strict)", ""]
    o += [f"- {a}: {pct(sum(s['strict']['accepted'] and not s['strict']['correct'] for s in S), sum(s['strict']['accepted'] for s in S))}" for a, S in by.items()]
    o += ["", "## Tokens and cost", "", "| arm | calls | prompt chars | output tokens | program lines | program chars | cost USD | USD per call |", "|---|---|---|---|---|---|---|---|"]
    for a, S in by.items():
        cost = sum(s["cost"] or 0 for s in S)
        o.append(f"| {a} | {len(S)} | {sum(s['prompt_chars'] for s in S)} | {sum(s['tokens_out'] for s in S)} | {sum(s.get('prog_lines', 0) for s in S)} | "
                 f"{sum(s.get('prog_chars', 0) for s in S)} | {cost:.4f} | {cost / len(S):.4f} |")
    N = by["N"]
    o += ["", "## Checks of arm N", "", f"- rows: {len(N)}, keys: {len({(s['task'], s['sample']) for s in N})}, tasks: {len(tasks)}",
          f"- models: {sorted({m for s in N for m in s['models']})}",
          f"- calls with a leak marker: {sum(bool(s['leaks']) for s in N)}",
          f"- replies with no fenced block: {sum(s['blocks'] == 0 for s in N)}",
          f"- replies with more than one fenced block: {sum(s['blocks'] > 1 for s in N)}",
          f"- prompts with the task text of arm A: {sum(shot.prompt(t, 'N')[len((HERE / 'specs/N.md').read_text()):] == shot.prompt(t, 'A')[len((HERE / 'specs/A.md').read_text()):] for t in tasks)} of {len(tasks)}"]
    (shot.OUT / "tables-n.md").write_text("\n".join(o) + "\n")
    print("\n".join(o))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("specs", "score", "report"):
        sub.add_parser(name)
    run = sub.add_parser("run")
    run.add_argument("--budget", type=float, required=True)
    run.add_argument("--limit", type=int, default=0)
    args = ap.parse_args()
    {"specs": cmd_specs, "run": cmd_run, "score": cmd_score, "report": cmd_report}[args.cmd](args)
