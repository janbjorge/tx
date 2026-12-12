#!/usr/bin/env python3
"""Single-shot test of three notations for tx exec. The tx parser does not change.

  python3 -I shot.py selftest   check the reader, the converter and the examples against tx
  python3 -I shot.py tasks      pick the tasks, write tasks.json
  python3 -I shot.py specs      write specs/ and prompts/
  python3 -I shot.py estimate   cost estimate from the 2026-12-11 single-shot runs
  python3 -I shot.py run --samples N --budget USD    call the model (paid), write out/runs.jsonl
  python3 -I shot.py score      run each program on tx, write out/scores.jsonl
  python3 -I shot.py report     tables from out/scores.jsonl, write out/tables.md

Arms: A today's rules. B a block for every text field. C the one-line form for
any single line. A script reads B and C and writes them in today's form for tx."""
import argparse, collections, difflib, json, math, os, re, shutil, subprocess, tempfile, threading, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
TASKS = ROOT / "bench/corpus/tasks"
BASELINE = ROOT / "research/bench/2026-12-12-baseline/base-r1/results.jsonl"
N1 = ROOT / "research/bench/2026-12-11-guard/single-shot"
OUT = HERE / "out"
ARMS = ("A", "B", "C")
TEXT = ("where", "first", "last", "from", "until", "find", "with")
FIELDS = ("file", "target", "place") + TEXT + ("expect", "to")
BT = chr(96)
FENCE = BT * 3
ENV = {k: v for k, v in os.environ.items() if k not in ("TX_ROOT", "TX_ENFORCE")} | {"TX_AGENT": "shot"}
TX = str(ROOT / "target/release/tx")

# ---------------------------------------------------------------- notation
NAMES = "|".join(TEXT)
ONE = re.compile(rf"^( *)({NAMES}) \{{ (.*) \}}$")
OPEN = re.compile(rf"^( *)({NAMES}) \{{$")
BARE = re.compile(rf"^( *)({NAMES}) \{{ ?\}}$")


class Form(Exception):
    def __init__(self, group, msg, line):
        super().__init__(msg)
        self.group, self.msg, self.line = group, msg, line


def fits(v):
    """True when today's tx takes the text on one line (print.rs block_reason)."""
    t = v.lstrip()
    return not (v == "" or any(t.startswith(f + " {") for f in FIELDS) or v.endswith((" ", "\t"))
                or v.endswith(" }") or v.count("{") != v.count("}"))


def parse(prog, arm, strict=True):
    """The text fields of a program as (indent, name, value lines). Each other line stays a string.
    strict applies the form rule of the arm. Not strict takes a text in the two forms."""
    lines, items, i = prog.split("\n"), [], 0
    while i < len(lines):
        ln = lines[i]
        one, opn = ONE.match(ln), OPEN.match(ln)
        if one:
            if strict and arm == "B":
                raise Form("form", "a text field on one line", i + 1)
            items.append((one[1], one[2], [one[3]]))
            i += 1
        elif opn:
            ind, vals, at = opn[1], [], i + 1
            i += 1
            while i < len(lines) and lines[i] != ind + "}":
                if lines[i] and not lines[i].startswith(ind + "  "):
                    raise Form("layout", "a value line with too little indent", i + 1)
                if lines[i] == ind + "  ":  # tx: "the layout is not canonical", remove the spaces from this empty line
                    raise Form("layout", "an empty value line that holds spaces", i + 1)
                vals.append(lines[i][len(ind) + 2:])
                i += 1
            if i == len(lines):
                raise Form("layout", "a block with no closing brace", at)
            if strict and arm == "C" and len(vals) == 1:
                raise Form("form", "a block of one line", at)
            items.append((ind, opn[2], vals))
            i += 1
        elif strict and arm == "C" and BARE.match(ln):
            raise Form("form", "no text between the braces", i + 1)
        else:
            items.append(ln)
            i += 1
    return items


def render(items, arm):
    out = []
    for it in items:
        if isinstance(it, str):
            out.append(it)
            continue
        ind, name, vals = it
        if len(vals) == 1 and (arm == "C" or (arm == "A" and fits(vals[0]))):
            out.append(f"{ind}{name} {{ {vals[0]} }}")
        else:
            out += [f"{ind}{name} {{"] + [ind + "  " + v if v else "" for v in vals] + [ind + "}"]
    return "\n".join(out)


def to_today(prog, arm, strict=True):
    return render(parse(prog, arm, strict), "A")


# ---------------------------------------------------------------- reference text
HEAD = "You write edit programs for tx, a transactional edit CLI. This is the reference for the notation.\n\n"
EMPTY_LINE = "An empty line of the text is an empty line of the block.\n"
EMPTY_TEXT = "An empty text is a block of one empty line.\n"
FRAME_B = """A word field is §NAME { value }§ on one line: file, target, place, expect.
A text field is a block: where, first, last, from, until, find, with.
The text is raw: no quotes, no escapes. Each line of the text is one line:
  NAME {
    first line
    second line
  }
Use a block for one line of text too. A text field on one line is an error.
tx removes the indent of NAME plus two spaces from each value line: 4 spaces
for a field of a statement, such as §with§. tx keeps the rest as it is.
A §{§ or a §}§ in a block is text. Only a §}§ at the indent of NAME ends it.
""".replace("§", BT) + EMPTY_LINE + EMPTY_TEXT
FRAME_C = """A field is §NAME { value }§ on one line. The value is raw text: no quotes,
no escapes. tx reads the text between §NAME { § and the last § }§ of the line.
Use this form for every text of one line. tx does not count braces: a §{§,
a §}§ or a space in the text is text, also at its start and at its end.
An empty text is §NAME {  }§, with two spaces between the braces. A text of
spaces only goes between §NAME { § and § }§ in the same way.
Use a block only for several lines:
  NAME {
    first line
    second line
  }
A block of one line is an error.
tx removes the indent of NAME plus two spaces from each value line: 4 spaces
for a field of a statement, such as §with§. tx keeps the rest as it is.
A §{§ or a §}§ in a block is text. Only a §}§ at the indent of NAME ends it.
""".replace("§", BT) + EMPTY_LINE
CAP2 = {"A": "Example (replace a line span; block form for an unmatched §}§):",
        "B": "Example (replace a line span; a block for each text):",
        "C": "Example (replace a line span; one-line form for a §}§):"}
TAIL = """Files and versions: every file in this task is at version v1. Only with
§target { lines N..N }§, write the file as PATH@v1, for example
§file { src/app.js@v1 }§. With every other target, write the plain path.
Line numbers are the numbers that tx peek shows, from the files before the
change.
The templates above are indented by two spaces for display. Write the program
itself from column 1.
""".replace("§", BT)
TPL = re.compile(rf"^( *)({NAMES}) \{{ (TEXT|FROM|UNTIL|PATTERN) \}}(.*)$")


def tx_help():
    return subprocess.run([TX, "exec", "--help"], capture_output=True, text=True, cwd=tempfile.gettempdir(), check=True).stdout


def cut(h, a, b):
    return h[h.index(a):h.index(b)]


def examples(h):
    """The example programs of the help, from column 1, without the shell lines."""
    out = []
    for ln in cut(h, "Example (", "Quote the heredoc").rstrip("\n").split("\n"):
        if ln.startswith("Example ("):
            out.append([ln, []])
        elif not ln.startswith("  tx exec ") and ln != "  TX":
            out[-1][1].append(ln[2:])
    return [(cap, "\n".join(body).strip("\n") + "\n") for cap, body in out]


def body_b(body):
    """The templates of the help with each text field as a block."""
    out = []
    for ln in body.split("\n"):
        m = TPL.match(ln)
        if not m:
            out.append(ln)
            continue
        ind, name, word, rest = m.groups()
        head = f"{ind}{name} {{"
        out += [(head.ljust(len(ln) - len(rest.lstrip())) + rest.lstrip()) if rest.strip() else head, f"{ind}  {word}", ind + "}"]
    return "\n".join(out)


def spec(arm, h):
    intro = cut(h, "A program is one or more", "A field is " + BT + "NAME")
    frame_a = cut(h, "A field is " + BT + "NAME", "replace: put").rstrip("\n") + "\n" + EMPTY_LINE + EMPTY_TEXT
    body = cut(h, "replace: put", "An error names").rstrip("\n")
    ex = []
    for n, (cap, prog) in enumerate(examples(h)):
        ex.append((CAP2[arm].replace("§", BT) if n == 1 else cap) + "\n" + render(parse(prog, "A", False), arm))
    return (HEAD + intro + {"A": frame_a, "B": FRAME_B, "C": FRAME_C}[arm] + "\n"
            + (body_b(body) if arm == "B" else body) + "\n\n" + "\n".join(ex) + "\n" + TAIL)


# ---------------------------------------------------------------- tasks and prompts
def task_dir(t):
    repo, sha = t.rsplit("-", 1)
    return TASKS / repo / sha


def read_lines(p):
    t = Path(p).read_text(errors="replace")
    return t.split("\n")[:-1] if t.endswith("\n") else t.split("\n")


def changes(d, rel):
    a = read_lines(d / "before" / rel) if (d / "before" / rel).exists() else []
    b = read_lines(d / "after" / rel) if (d / "after" / rel).exists() else []
    return a, b, [op for op in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes() if op[0] != "equal"]


def pick():
    """The baseline tasks that add no file and change a line with a brace."""
    rows = []
    for t in sorted(json.loads(l)["task"] for l in BASELINE.read_text().splitlines()):
        d = task_dir(t)
        meta = json.loads((d / "meta.json").read_text())
        changed = brace = 0
        for f in meta["files"]:
            a, b, ops = changes(d, f)
            for _, i1, i2, j1, j2 in ops:
                ch = a[i1:i2] + b[j1:j2]
                changed += len(ch)
                brace += sum("{" in l or "}" in l for l in ch)
        rows.append(dict(task=t, created=meta["created"], files=meta["files"], changed_lines=changed, brace_lines=brace,
                         picked=not meta["created"] and brace > 0))
    return rows


def picked():
    return [r["task"] for r in json.loads((HERE / "tasks.json").read_text()) if r["picked"]]


def git_diff(before, after, ctx=3):
    with tempfile.TemporaryDirectory(prefix="txshot-diff-") as tmp:
        shutil.copytree(before, Path(tmp) / "a")
        shutil.copytree(after, Path(tmp) / "b")
        env = {**os.environ, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
        r = subprocess.run(["git", "-c", "core.quotepath=false", "diff", "--no-index", "--no-color", f"-U{ctx}", "a", "b"],
                           cwd=tmp, capture_output=True, env=env)
    out = []
    for ln in r.stdout.decode(errors="replace").split("\n"):
        if ln.startswith(("diff --git ", "--- ", "+++ ")):
            ln = ln.replace("a/a/", "a/").replace("b/b/", "b/")
        out.append(ln)
    return "\n".join(out)


def windows(d, rel, ctx=4):
    """The changed spans of the before file with 4 lines of context, as tx peek prints them."""
    a, _, ops = changes(d, rel)
    merged = []
    for _, i1, i2, _, _ in ops:
        lo, hi = (i1 + 1, i2) if i2 > i1 else (i1, i1 + 1)
        s, e = max(1, lo - ctx), min(len(a), hi + ctx)
        if merged and s <= merged[-1][1] + 1:
            merged[-1][1] = max(e, merged[-1][1])
        else:
            merged.append([s, e])
    out = []
    for s, e in merged:
        out += [f"$ tx peek {rel} {s}..{e}", f"{rel}@v1  {s}..{e} ({e - s + 1}/{len(a)} lines)"]
        out += [f"{n}|{a[n - 1]}" for n in range(s, e + 1)] + [""]
    return "\n".join(out)


def task_part(t):
    d = task_dir(t)
    meta = json.loads((d / "meta.json").read_text())
    msg = (d / "task.md").read_text().strip()
    diff = git_diff(d / "before", d / "after").rstrip("\n")
    wins = "\n".join(windows(d, f) for f in meta["files"])
    return (f"TASK\n\nMake this change with one tx program.\n\nCommit message:\n{msg}\n\nThe change, as a unified diff:\n\n{diff}\n\n"
            f"Before-file windows, as tx peek shows them (every file is at version v1):\n\n{wins}\n"
            "Reply with one tx program in one fenced block (three backticks) and nothing else. "
            "Do not write a tx exec line, a heredoc line, or a commit.\n")


def prompt(t, arm):
    return (HERE / "prompts" / f"{t}.{arm}.txt").read_text()


# ---------------------------------------------------------------- model call
LEAKS = ("rekal", "caveman", "ponytail")


def call(t, arm, sample, cwd):
    text = prompt(t, arm)
    cmd = ["claude", "-p", "--model", "sonnet", "--safe-mode", "--strict-mcp-config", "--tools", "",
           "--permission-prompts", "none", "--permission-mode", "default", "--disable-slash-commands",
           "--no-session-persistence", "--output-format", "stream-json", "--verbose", "--max-budget-usd", "0.25"]
    t0 = time.time()
    p = subprocess.run(cmd, input=text, cwd=cwd, capture_output=True, text=True, timeout=600)
    init, res = {}, {}
    for ln in p.stdout.splitlines():
        try:
            ev = json.loads(ln)
        except ValueError:
            continue
        if ev.get("type") == "system" and ev.get("subtype") == "init":
            init = ev
        elif ev.get("type") == "result":
            res = ev
    blob = "\n".join(l for l in p.stdout.splitlines() if '"subtype":"init"' not in l.replace(" ", "")).lower()
    leaks = [k for k in LEAKS if k in blob and k not in text.lower()]
    leaks += [f"init.{k}" for k in ("tools", "skills", "mcp_servers") if init.get(k)]
    return dict(task=t, arm=arm, sample=sample, cost=res.get("total_cost_usd"), subtype=res.get("subtype"),
                is_error=res.get("is_error"), result=res.get("result"), usage=res.get("usage"),
                models=sorted(res.get("modelUsage") or {}), dur=round(time.time() - t0, 1), rc=p.returncode,
                stderr=p.stderr[-300:], leaks=leaks, prompt_chars=len(text))


def cmd_run(args):
    OUT.mkdir(exist_ok=True)
    f = OUT / "runs.jsonl"
    f.touch()
    old = [json.loads(l) for l in f.read_text().splitlines()]
    done = {(r["task"], r["arm"], r["sample"]) for r in old}
    todo = [(t, arm, s) for s in range(1, args.samples + 1) for t in picked() for arm in ARMS if (t, arm, s) not in done]
    todo = todo[:args.limit] if args.limit else todo
    cwd = tempfile.mkdtemp(prefix="txshot-cwd-")
    lock, state = threading.Lock(), dict(total=sum(r.get("cost") or 0 for r in old), stopped=0)

    def work(job):
        with lock:
            if state["total"] >= args.budget:
                state["stopped"] += 1
                return
        r = call(*job, cwd)
        with lock:
            state["total"] += r["cost"] or 0
            with f.open("a") as fh:
                fh.write(json.dumps(r) + "\n")
            print(*job, r["cost"], r["subtype"], r["leaks"] or "", "total", round(state["total"], 4), flush=True)
    with ThreadPoolExecutor(6) as ex:
        list(ex.map(work, todo))
    shutil.rmtree(cwd, ignore_errors=True)
    print("calls done", len(todo) - state["stopped"], "not run for the budget", state["stopped"], "total cost", round(state["total"], 4))


# ---------------------------------------------------------------- score
CLASSES = [  # by the first error line of tx, as split.py of 2026-12-12-brace-collision
    ("place", r"value of \x60place\x60"),  # a target inside place: a mistake in a word field
    ("form", r"braces that do not match|ends with \" \}\"|ends with a space or a tab|has no block|empty value goes in a block|bad value in braces|starts with a field name"),
    ("layout", r"layout is not canonical|too little indent|closes no statement|has no closing|has no value|text of .* is empty|expected \x60(?!first\x60|last\x60)"),
    ("guards", r"expected \x60(first|last)\x60"),
    ("addressing", r"needs a version|version is valid only|is not in line|locates \d+ lines|locates no line|CONFLICT|no match in"),
    ("other", r"does not exist|pattern has \d+ match|group that the pattern does not define"),
]


def group_of(line):
    return next((n for n, rx in CLASSES if re.search(rx, line)), "unbucketed")


def norm(first):
    s = re.sub(r"\x60([^\x60]{13,})\x60", "Q", first.removeprefix("error: "))
    s = re.sub(r"\S+@v\d+", "F@vN", s)
    return re.sub(r"\d+", "N", s)[:110]


def blocks(res):
    """The fenced blocks of a reply. The scorer takes the last one. A fence is at column 1: a program can hold indented fences."""
    lines, out, start = (res or "").split("\n"), [], None
    for i, l in enumerate(lines):
        if start is None and re.fullmatch(FENCE + r"\w*\s*", l):
            start = i
        elif start is not None and l.rstrip() == FENCE:
            out.append("\n".join(lines[start + 1:i]) + "\n")
            start = None
    return out


def tree(root):
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in Path(root).rglob("*")
            if p.is_file() and p.relative_to(root).parts[0] != ".tx"}


def wrong_kind(got, want):
    """indent: the lines differ only in spaces at the start or end. blank: only blank lines differ."""
    kinds = set(k for k in set(got) ^ set(want) and ["files"])
    for k in sorted(set(got) & set(want)):
        a, b = got[k].decode(errors="replace").split("\n"), want[k].decode(errors="replace").split("\n")
        for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
            x, y = a[i1:i2], b[j1:j2]
            if tag == "equal":
                continue
            if tag == "replace" and len(x) == len(y) and all(p.strip() == q.strip() for p, q in zip(x, y)):
                kinds.add("indent")
            elif all(l.strip() == "" for l in x + y):
                kinds.add("blank")
            else:
                kinds.add("other")
    return "+".join(sorted(kinds))


def run_tx(t, today):
    """Run a program in today's form on a copy of before/. Returns (exit code, class, detail).
    As run_on in 2026-12-12-brace-collision/replay.py, then commit and compare with after/."""
    d = task_dir(t)
    ws = Path(tempfile.mkdtemp(prefix="txshot-"))
    try:
        shutil.copytree(d / "before", ws, dirs_exist_ok=True)
        subprocess.run([TX, "init"], cwd=ws, env=ENV, capture_output=True, check=True)
        ex = subprocess.run([TX, "exec", "--intent", "shot"], cwd=ws, env=ENV, input=today, capture_output=True, text=True, timeout=120)
        out = ex.stdout + ex.stderr
        if ex.returncode != 0:
            errs = [l for l in out.splitlines() if l.startswith("error: ") and not l.startswith("error: program rejected")]
            first = errs[0] if errs else "(no error line)"
            return ex.returncode, f"{group_of(first)}: {norm(first)}", out[:600]
        subprocess.run([TX, "commit"], cwd=ws, env=ENV, capture_output=True, check=True)
        got, want = tree(ws), tree(d / "after")
        if got == want:
            return 0, "correct", ""
        diff = [l for k in sorted(set(got) & set(want)) if got[k] != want[k]
                for l in difflib.unified_diff(got[k].decode(errors="replace").split("\n"), want[k].decode(errors="replace").split("\n"), "got/" + k, "after/" + k, lineterm="", n=1)]
        return 0, "wrong: " + wrong_kind(got, want), "\n".join(diff[:40])
    finally:
        shutil.rmtree(ws, ignore_errors=True)


def judge(t, arm, prog, strict):
    """valid: the form of the arm is right and tx reads the program (exit code not 3).
    accepted: tx exec stages it on before/ (exit code 0). correct: the files then equal after/."""
    s = dict(valid=False, accepted=False, correct=False, exit=None, detail="")
    try:
        today = prog if arm == "A" and strict else to_today(prog, arm, strict)
    except Form as e:
        return s | dict(cls=f"{e.group}: {e.msg}", by="checker", detail=f"program line {e.line}")
    code, cls, detail = run_tx(t, today)
    return s | dict(valid=code != 3, accepted=code == 0, correct=cls == "correct", exit=code, cls=cls, by="tx", detail=detail, today=today)


def cmd_score(args):
    rows = [json.loads(l) for l in (OUT / "runs.jsonl").read_text().splitlines()]

    def work(r):
        u = r.get("usage") or {}
        bl = blocks(r.get("result"))
        s = dict(task=r["task"], arm=r["arm"], sample=r["sample"], cost=r["cost"], leaks=r["leaks"], models=r["models"],
                 tokens_in=sum(u.get(k) or 0 for k in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")),
                 tokens_out=u.get("output_tokens") or 0, prompt_chars=r["prompt_chars"], blocks=len(bl),
                 prose=len((r.get("result") or "").strip()) - len((bl[-1] if bl else "").strip()))
        if not bl:
            none = dict(valid=False, accepted=False, correct=False, exit=None, cls="no program", by="reply", detail=str(r.get("subtype")))
            return s | dict(strict=none, free=none)
        prog = bl[-1]
        return s | dict(prog=prog, prog_lines=prog.count("\n"), prog_chars=len(prog),
                        strict=judge(r["task"], r["arm"], prog, True), free=judge(r["task"], r["arm"], prog, False))
    with ThreadPoolExecutor(6) as ex:
        scores = list(ex.map(work, rows))
    (OUT / "scores.jsonl").write_text("".join(json.dumps(s) + "\n" for s in scores))
    print(sorted(collections.Counter((s["arm"], s["strict"]["cls"].split(":")[0]) for s in scores).items()))


# ---------------------------------------------------------------- report
def pct(a, b):
    return f"{a}/{b} ({100 * a / b:.1f}%)" if b else "0/0"


def cmd_report(args):
    sc = [json.loads(l) for l in (OUT / "scores.jsonl").read_text().splitlines()]
    o = []
    by = {a: [s for s in sc if s["arm"] == a] for a in ARMS}
    o += ["## Counts", "", "| arm | programs | valid | accepted | correct | accepted, free reading | correct, free reading |", "|---|---|---|---|---|---|---|"]
    for a, S in by.items():
        n = len(S)
        o.append(f"| {a} | {n} | " + " | ".join(pct(sum(s[m][k] for s in S), n) for m, k in
                 (("strict", "valid"), ("strict", "accepted"), ("strict", "correct"), ("free", "accepted"), ("free", "correct"))) + " |")
    o += ["", "## Results by group (strict)", "", "| group | A | B | C |", "|---|---|---|---|"]
    groups = collections.Counter()
    for s in sc:
        groups[(s["strict"]["cls"].split(":")[0], s["arm"])] += 1
    order = ["correct", "wrong", "no program", "form", "layout", "guards", "addressing", "other", "unbucketed"]
    for g in order + sorted({g for g, _ in groups} - set(order)):
        if any(groups[(g, a)] for a in ARMS):
            o.append(f"| {g} | " + " | ".join(pct(groups[(g, a)], len(by[a])) for a in ARMS) + " |")
    o += ["", "## Error classes (strict)", "", "| arm | found by | exit | class | programs |", "|---|---|---|---|---|"]
    for a, S in by.items():
        c = collections.Counter((s["strict"]["by"], s["strict"]["exit"], s["strict"]["cls"]) for s in S if not s["strict"]["correct"])
        for (who, code, cls), n in sorted(c.items(), key=lambda kv: (-kv[1], kv[0][2])):
            o.append(f"| {a} | {who} | {code if code is not None else '-'} | {cls.replace('|', '/')} | {n} |")
    o += ["", "## Strict against free reading", "", "| arm | strict result | free result | programs |", "|---|---|---|---|"]
    for a, S in by.items():
        c = collections.Counter((s["strict"]["cls"].split(":")[0], s["free"]["cls"].split(":")[0]) for s in S if s["strict"]["cls"] != s["free"]["cls"])
        for (x, y), n in sorted(c.items()):
            o.append(f"| {a} | {x} | {y} | {n} |")
    o += ["", "## Tokens and cost", "", "| arm | calls | prompt chars | input tokens | output tokens | output tokens per call | program lines | program chars | cost USD | USD per call |", "|---|---|---|---|---|---|---|---|---|---|"]
    for a, S in list(by.items()) + [("all", sc)]:
        n, cost = len(S), sum(s["cost"] or 0 for s in S)
        tout = sum(s["tokens_out"] for s in S)
        o.append(f"| {a} | {n} | {sum(s['prompt_chars'] for s in S)} | {sum(s['tokens_in'] for s in S)} | {tout} | {tout / n:.0f} | "
                 f"{sum(s.get('prog_lines', 0) for s in S)} | {sum(s.get('prog_chars', 0) for s in S)} | {cost:.4f} | {cost / n:.4f} |")
    o += ["", "## Per task: correct programs of the samples (strict)", "", "| task | A | B | C |", "|---|---|---|---|"]
    for t in sorted({s["task"] for s in sc}):
        o.append(f"| {t} | " + " | ".join(f"{sum(s['strict']['correct'] for s in by[a] if s['task'] == t)}/{sum(s['task'] == t for s in by[a])}" for a in ARMS) + " |")
    tasks = sorted({s["task"] for s in sc})
    o += ["", "## Tasks with a correct program in each sample (strict)", ""]
    o += [f"- {a}: {pct(sum(all(s['strict']['correct'] for s in by[a] if s['task'] == t) for t in tasks), len(tasks))}" for a in ARMS]
    o += ["", "## Tasks compared: correct programs of the samples (strict)", "",
          "| arms | tasks where the first arm has more | equal | fewer | sign test, two-sided p |", "|---|---|---|---|---|"]
    for x, y in (("B", "A"), ("C", "A"), ("C", "B")):
        d = [sum(s["strict"]["correct"] for s in by[x] if s["task"] == t) - sum(s["strict"]["correct"] for s in by[y] if s["task"] == t) for t in tasks]
        more, fewer = sum(v > 0 for v in d), sum(v < 0 for v in d)
        p = min(1.0, 2 * sum(math.comb(more + fewer, k) for k in range(min(more, fewer) + 1)) / 2 ** (more + fewer))
        o.append(f"| {x} against {y} | {more} | {len(d) - more - fewer} | {fewer} | {p:.3f} |")
    wrong = {a: sum(s["strict"]["accepted"] and not s["strict"]["correct"] for s in by[a]) for a in ARMS}
    o += ["", "## Accepted programs with a wrong result", ""]
    o += [f"- {a}: strict {pct(wrong[a], sum(s['strict']['accepted'] for s in by[a]))}, free reading "
          f"{pct(sum(s['free']['accepted'] and not s['free']['correct'] for s in by[a]), sum(s['free']['accepted'] for s in by[a]))}" for a in ARMS]
    o += ["", "## Checks", "", f"- models: {sorted({m for s in sc for m in s['models']})}",
          f"- calls with a leak marker: {sum(bool(s['leaks']) for s in sc)}",
          f"- replies with no fenced block: {sum(s['blocks'] == 0 for s in sc)}",
          f"- replies with more than one fenced block: {sum(s['blocks'] > 1 for s in sc)}",
          f"- replies with more than 20 characters outside the block: {sum(s['prose'] > 26 for s in sc)}",
          f"- B or C programs that the checker took and tx then refused for the form of a value: "
          f"{sum(s['arm'] != 'A' and s['strict']['by'] == 'tx' and s['strict']['cls'].startswith('form') for s in sc)}"]
    (OUT / "tables.md").write_text("\n".join(o) + "\n")
    print("\n".join(o))


# ---------------------------------------------------------------- other commands
def cmd_tasks(args):
    rows = pick()
    (HERE / "tasks.json").write_text(json.dumps(rows, indent=1) + "\n")
    print("baseline tasks", len(rows), "with a brace in a changed line", sum(r["brace_lines"] > 0 for r in rows),
          "of these, tasks that add a file", sum(r["brace_lines"] > 0 and bool(r["created"]) for r in rows),
          "picked", sum(r["picked"] for r in rows))
    for r in rows:
        if r["picked"]:
            print(r["task"], "changed", r["changed_lines"], "brace", r["brace_lines"], "files", len(r["files"]))


def cmd_specs(args):
    h = tx_help()
    (HERE / "specs").mkdir(exist_ok=True)
    (HERE / "prompts").mkdir(exist_ok=True)
    for arm in ARMS:
        s = spec(arm, h)
        (HERE / "specs" / f"{arm}.md").write_text(s)
        print(arm, "spec chars", len(s), "words", len(s.split()), "lines", s.count("\n"))
    sizes = []
    for t in picked():
        part = task_part(t)
        if any(l.strip().startswith(FENCE) for l in part.split("\n")):
            print("warning: a fence line in the task text of", t)
        sizes.append((len(part), t))
        for arm in ARMS:
            (HERE / "prompts" / f"{t}.{arm}.txt").write_text((HERE / "specs" / f"{arm}.md").read_text() + "\n" + part)
    print("tasks", len(sizes), "task part chars: min", min(sizes), "median", sorted(sizes)[len(sizes) // 2], "max", max(sizes))


def cmd_estimate(args):
    old = [json.loads(l) for n in (1, 2) for l in (N1 / f"run{n}.jsonl").read_text().splitlines()]
    chars = {arm: sum(len(prompt(t, arm)) for t in picked()) for arm in ARMS}
    print("prompt chars of one sample per arm", chars, "all arms", sum(chars.values()))
    for label, rows in (("all calls of the 2026-12-11 single-shot runs", old), ("the calls on tasks of this pool", [r for r in old if r["task"] in picked()])):
        cost, size = sum(r["cost"] for r in rows), sum(r["prompt_chars"] for r in rows)
        print(f"{label}: calls {len(rows)}, cost USD {cost:.4f}, USD per call {cost / len(rows):.4f}, USD per 1000 prompt chars {1000 * cost / size:.5f}")
        for n in (2, 3):
            est = cost / size * sum(chars.values()) * n
            print(f"  samples {n}: calls {n * len(picked()) * len(ARMS)}, estimate USD {est:.2f}, with a 50% margin USD {1.5 * est:.2f}")


def cmd_selftest(args):
    # the reader and the converter, with no tx
    def one(arm, line):
        return parse(f"replace {{\n{line}\n}}\n", arm)[1]
    assert one("C", "  last { } }") == ("  ", "last", ["}"])
    assert one("C", "  with {  }") == ("  ", "with", [""])
    assert one("C", "  with {    }") == ("  ", "with", ["  "])
    assert one("C", "  first { if (x) { }") == ("  ", "first", ["if (x) {"])
    assert one("C", "  with { a } }") == ("  ", "with", ["a }"])
    assert to_today("  last { } }\n", "C") == "  last {\n    }\n  }\n"
    assert to_today("  with {  }\n", "C") == "  with {\n\n  }\n"
    assert to_today("  where {\n    x = { y };\n  }\n", "B") == "  where { x = { y }; }\n"
    assert to_today("  where {\n    if (x) {\n  }\n", "B") == "  where {\n    if (x) {\n  }\n"
    assert to_today("  to {\n    file { a }\n    where { b }\n  }\n", "C") == "  to {\n    file { a }\n    where { b }\n  }\n"
    for arm, text, msg in (("B", "  where { x }\n", "a text field on one line"), ("C", "  with {\n    x\n  }\n", "a block of one line"),
                           ("C", "  last { }\n", "no text between the braces"), ("B", "  with {\n   x\n  }\n", "a value line with too little indent"),
                           ("B", "  with {\n    x\n", "a block with no closing brace")):
        try:
            parse(text, arm)
            raise AssertionError(msg)
        except Form as e:
            assert e.msg == msg, (e.msg, msg)
    for strict in (True, False):
        try:
            parse("  with {\n    x\n    \n    y\n  }\n", "C", strict)
            raise AssertionError("spaces")
        except Form as e:
            assert e.msg == "an empty value line that holds spaces"
    assert parse("  where { x }\n", "B", False) and parse("  with {\n    x\n  }\n", "C", False)
    assert not any(fits(v) for v in ("", "with { x", "x ", "x\t", "a }", "{", "}")) and all(fits(v) for v in ("x", "{ }x", "a = {}", "  x", "a {}b"))
    # the examples of each reference: the same programs, and tx stages each one
    h = tx_help()
    exs = examples(h)
    assert len(exs) == 2, len(exs)
    for arm in ARMS:
        s = spec(arm, h)
        for cap, prog in exs:
            shown = render(parse(prog, "A", False), arm)
            assert shown in s and to_today(shown, arm) == prog, (arm, cap)
    ws = Path(tempfile.mkdtemp(prefix="txshot-self-"))
    try:
        (ws / "pipeline.py").write_text("from parsers import x\n\ndef parse_kv_pairs(a):\n    return a\n")
        (ws / "parsers.py").write_text("x = 1\n")
        (ws / "client.rs").write_text("\n".join(["//"] * 11 + ["fn timeout(secs: u64) -> u64 {", "    a", "    b", "}", "tail"]) + "\n")
        values = ["}", "{", "if (x) {", "} else {", "a }", "x = { y }", "with { z", "trail ", "", " ", "fn f() { }", "$" + "{cmd% }", "a\tb\t", "{ }",]
        (ws / "t.txt").write_text("".join(f"line{n} MARK{n}.\n" for n in range(len(values))))
        subprocess.run([TX, "init"], cwd=ws, env=ENV, capture_output=True, check=True)
        for cap, prog in exs:
            r = subprocess.run([TX, "exec", "--intent", "self"], cwd=ws, env=ENV, input=prog, capture_output=True, text=True)
            assert r.returncode == 0, (cap, r.stdout + r.stderr)
        # tx refuses the value line of spaces that parse refuses
        r = subprocess.run([TX, "exec", "--intent", "self"], cwd=ws, env=ENV, capture_output=True, text=True,
                           input="replace {\n  file { t.txt }\n  target { line }\n  where { MARK0. }\n  with {\n    x\n    \n    y\n  }\n}\n")
        assert r.returncode == 3 and "not canonical" in r.stdout + r.stderr, r.stdout + r.stderr
        # each hard text, written in B and in C, reaches the file as written
        for arm in ("B", "C"):
            stmts = [render(["replace {", "  file { t.txt }", "  target { line }", ("  ", "where", [f"MARK{n}."]), ("  ", "with", [v]), "}"], arm)
                     for n, v in enumerate(values)]
            today = to_today("\n\n".join(stmts) + "\n", arm)
            r = subprocess.run([TX, "exec", "--intent", "self"], cwd=ws, env=ENV, input=today, capture_output=True, text=True)
            assert r.returncode == 0, (arm, r.stdout + r.stderr)
            subprocess.run([TX, "commit"], cwd=ws, env=ENV, capture_output=True, check=True)
            got = (ws / "t.txt").read_text().split("\n")[:-1]
            assert got == values, (arm, got)
            (ws / "t.txt").write_text("".join(f"line{n} MARK{n}.\n" for n in range(len(values))))
            shutil.rmtree(ws / ".tx")
            subprocess.run([TX, "init"], cwd=ws, env=ENV, capture_output=True, check=True)
    finally:
        shutil.rmtree(ws, ignore_errors=True)
    print("selftest ok: values", len(values), "examples", len(exs))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=("selftest", "tasks", "specs", "estimate", "run", "score", "report"))
    ap.add_argument("--tx", default=TX, help="the tx binary (default: target/release/tx of this repository)")
    ap.add_argument("--samples", type=int, default=2)
    ap.add_argument("--budget", type=float, default=0.0, help="stop new calls when the total cost reaches this, USD")
    ap.add_argument("--limit", type=int, default=0, help="run at most this number of new calls")
    args = ap.parse_args()
    TX = args.tx
    globals()["cmd_" + args.cmd](args)
