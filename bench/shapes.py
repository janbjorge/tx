#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Count the edit shapes that txn concepts target. Stdlib only.

Shapes, per mined task (a task counts once if any file shows the shape):
scope: a changed line is not unique in its file, but is unique in its block.
copy:  a new block repeats an existing block, and the source stays.
each:  the same block is deleted or inserted at 2 or more places.
inner: an insert at the end of a block (the next line is less indented).
big:   the largest modified file has 500+ or 2000+ lines.

The detectors are heuristics on line diffs. Expect false hits and misses.

corpus:      shape shares and task ids for bench/corpus/tasks.
transcripts: refusal classes and addressing forms in A/B transcripts.
"""

from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from difflib import SequenceMatcher
import glob
import gzip
import json
import os
from pathlib import Path
import re
import sys

from run import Patterns
import strict_yaml

BENCH_DIR = Path(__file__).resolve().parent
CLOSER = re.compile(r"^\s*(?:[\]\)\}]+[,;)\]]*|end\b.*|fi|done|esac)\s*$")
STR = re.compile(r"\"(?:[^\"\\]|\\.)*\"|'(?:[^'\\]|\\.)*'|\x60[^\x60]*\x60")
NUM = re.compile(r"\b\d+(?:\.\d+)?\b")
DENIED = re.compile(r"has been denied|was denied")
# Old brace programs, the pipe notation (a field name alone on its line, then a "| "
# line), and call notation (the forms that start with "call").
FORMS = {
    "target lines": r"target \{ lines |(?m:^ *target\n *\| lines )",
    "target line": r"target \{ line \}|(?m:^ *target\n *\| line *$)",
    "target block": r"target \{ block |(?m:^ *target\n *\| block )",
    "target region": r"target \{ region \}|(?m:^ *target\n *\| region *$)",
    "target all lines": r"target \{ all lines \}|(?m:^ *target\n *\| all lines *$)",
    "place line": r"place \{ (?:before|after) line \}|(?m:^ *place\n *\| (?:before|after) line *$)",
    "place lines": r"place \{ (?:before|after) lines |(?m:^ *place\n *\| (?:before|after) lines )",
    "place block": r"place \{ (?:before|after) block |(?m:^ *place\n *\| (?:before|after) block )",
    "place file edge": r"place \{ (?:before first|after last) line \}|(?m:^ *place\n *\| (?:before first|after last) line *$)",
    "call old lines": r"""(?m:^ *old=r(?:\"\"\"|''')$)""",
    "call span": r"""(?m:^ *start=r(?:\"\"\"|''')$)""",
    "call place lines": r"""(?m:^ *(?:before|after)=r(?:\"\"\"|''')$)""",
    "call file edge": r'(?m:^ *at="(?:top|bottom)",?$)',
    # replace(files, find, new), and the sub call that older logs hold
    "call pattern": r"""(?m:^ *find=r(?:\"\"\"|'''))""",
}


def indent(s: str) -> int:
    return len(s) - len(s.lstrip(" \t"))


def trivial(s: str) -> bool:
    t = s.strip()
    return len(t) < 4 or not re.search(r"[A-Za-z0-9]", t) or CLOSER.match(s) is not None


def skel(s: str) -> str:
    return re.sub(r"\s+", " ", NUM.sub("N", STR.sub("S", s.strip())))


def read(p: Path) -> list[str] | None:
    try:
        text = p.read_text(encoding="utf-8")
    except (UnicodeDecodeError, OSError):
        return None
    rows = text.split("\n")
    if rows and rows[-1] == "":
        rows.pop()
    return rows


def count(rows: list[str], needle: str, lo: int = 0, hi: int | None = None) -> int:
    hi = len(rows) if hi is None else hi
    return sum(1 for row in rows[lo:hi] if needle in row)


def block_from(rows: list[str], start: int, base: int) -> tuple[int, int] | None:
    h = start
    while h >= 0 and (not rows[h].strip() or indent(rows[h]) >= base):
        h -= 1
    if h < 0:
        return None
    head = indent(rows[h])
    e = h + 1
    while e < len(rows) and (not rows[e].strip() or indent(rows[e]) > head):
        e += 1
    closes = e < len(rows) and CLOSER.match(rows[e]) and indent(rows[e]) == head
    return h, (e if closes else e - 1)


def uniq_head(rows: list[str], blk: tuple[int, int] | None) -> bool:
    if not blk:
        return False
    head = rows[blk[0]]
    return (not trivial(head)) and count(rows, head.strip()) == 1


def near(rows: list[str], i: int, step: int) -> int | None:
    k = i
    while 0 <= k < len(rows) and not rows[k].strip():
        k += step
    return k if 0 <= k < len(rows) else None


def unique_line(rows: list[str], k: int) -> bool:
    return (not trivial(rows[k])) and count(rows, rows[k].strip()) == 1


def record_block(store: dict, rows: list[str], rel: str, at: int) -> None:
    key = "\n".join(x.strip() for x in rows if x.strip())
    if key and any(not trivial(x) for x in rows if x.strip()):
        store[key].append((rel, at + 1))


def insert_sites(b: list[str], i1: int, new: list[str], r: dict) -> None:
    first = next((x for x in new if x.strip()), None)
    p, n = near(b, i1 - 1, -1), near(b, i1, 1)
    if first is None or p is None or n is None:
        return
    ni = indent(first)
    ambiguous = not (unique_line(b, p) or unique_line(b, n))
    blk = block_from(b, i1 - 1, ni)
    if indent(b[n]) < ni:
        r["inner_sites"] += 1
        if ambiguous:
            r["inner_hard"] += 1
            r["inner_hard_headok"] += uniq_head(b, blk)
    if ambiguous:
        r["scope_amb"] += 1
        if blk and uniq_head(b, blk):
            lo, hi = blk[0], blk[1] + 1
            one_p = not trivial(b[p]) and count(b, b[p].strip(), lo, hi) == 1
            one_n = not trivial(b[n]) and count(b, b[n].strip(), lo, hi) == 1
            r["scope_helps"] += one_p or one_n


def line_edit_site(b: list[str], i1: int, r: dict) -> None:
    anchor = b[i1].strip()
    if count(b, anchor) < 2:
        return
    r["scope_amb"] += 1
    blk = block_from(b, i1 - 1, indent(b[i1]))
    if blk and uniq_head(b, blk) and count(b, anchor, blk[0], blk[1] + 1) == 1:
        r["scope_helps"] += 1


def copy_site(b: list[str], bsk: list[str | None], new: list[str], dels: list[tuple[int, int]]) -> bool:
    pos = [k for k, x in enumerate(new) if x.strip() and not trivial(x)]
    if len(pos) < 3:
        return False
    nt = [skel(new[k]) for k in pos]
    cands = set()
    for q in range(3):
        for pp, s in enumerate(bsk):
            if s == nt[q]:
                cands.add(pp - pos[q])
    best, window = 0.0, None
    for st in cands:
        lo, hi = max(0, st), min(len(b), st + len(new))
        if hi - lo < len(new) // 2:
            continue
        win = [bsk[k] for k in range(lo, hi) if bsk[k] is not None]
        ratio = SequenceMatcher(None, nt, win, autojunk=False).ratio()
        if ratio > best:
            best, window = ratio, (lo, hi)
    if best < 0.75 or window is None:
        return False
    return not any(not (window[1] <= d1 or window[0] >= d2) for d1, d2 in dels)


def analyze_file(b: list[str], a: list[str], rel: str, r: dict, bdel: dict, bins: dict) -> None:
    ops = SequenceMatcher(None, b, a, autojunk=False).get_opcodes()
    dels = [(i1, i2) for tg, i1, i2, _, _ in ops if tg in ("delete", "replace")]
    bsk: list[str | None] | None = None
    for tg, i1, i2, j1, j2 in ops:
        if tg == "equal":
            continue
        old, new = b[i1:i2], a[j1:j2]
        if tg == "delete":
            record_block(bdel, old, rel, i1)
        if tg == "insert":
            record_block(bins, new, rel, i1)
            if 0 < i1 < len(b):
                insert_sites(b, i1, new, r)
        if tg in ("replace", "delete") and i2 - i1 == 1 and not trivial(b[i1]):
            line_edit_site(b, i1, r)
        if tg in ("insert", "replace"):
            if bsk is None:
                bsk = [skel(x) if (x.strip() and not trivial(x)) else None for x in b]
            if copy_site(b, bsk, new, dels):
                r["copy_sites"] += 1
                r["copy_lines"] += len(new)


def rel_files(root: Path) -> set[str]:
    return {os.path.relpath(os.path.join(dp, fn), root) for dp, _, fns in os.walk(root) for fn in fns}


def analyze_task(td: Path) -> dict:
    r = dict(modified=0, inner_sites=0, inner_hard=0, inner_hard_headok=0, scope_amb=0,
             scope_helps=0, copy_sites=0, copy_lines=0, each=0, maxlen=0)
    bdel, bins = defaultdict(list), defaultdict(list)
    for rel in sorted(rel_files(td / "before") | rel_files(td / "after")):
        b, a = read(td / "before" / rel), read(td / "after" / rel)
        if b is None or a is None:
            continue
        r["modified"] += 1
        r["maxlen"] = max(r["maxlen"], len(b))
        analyze_file(b, a, rel, r, bdel, bins)
    r["each"] = sum(1 for v in bdel.values() if len(v) >= 2) + sum(1 for v in bins.values() if len(v) >= 2)
    return r


def corpus_report(tasks_dir: Path) -> dict:
    tasks = {}
    for meta in sorted(glob.glob(os.path.join(tasks_dir, "*", "*", "meta.yml"))):
        td = Path(meta).parent
        tasks[os.path.relpath(td, tasks_dir)] = analyze_task(td)
    mod = {k: v for k, v in tasks.items() if v["modified"] > 0}

    def share(pred) -> list:
        n = sum(1 for v in mod.values() if pred(v))
        return [n, len(mod), round(100.0 * n / len(mod), 1) if mod else 0.0]

    def total(key: str) -> int:
        return sum(v[key] for v in mod.values())

    def ids(key: str) -> list[str]:
        return sorted(k.replace("/", "-") for k, v in mod.items() if v[key] > 0)

    out = dict(
        tasks=len(tasks), tasks_with_modified_files=len(mod), repos=len({k.split("/")[0] for k in mod}),
        inner_any=share(lambda v: v["inner_sites"] > 0),
        inner_hard=share(lambda v: v["inner_hard"] > 0),
        inner_hard_headok=share(lambda v: v["inner_hard_headok"] > 0),
        scope_amb=share(lambda v: v["scope_amb"] > 0),
        scope_helps=share(lambda v: v["scope_helps"] > 0),
        copy=share(lambda v: v["copy_sites"] > 0),
        each=share(lambda v: v["each"] > 0),
        big500=share(lambda v: v["maxlen"] >= 500),
        big2000=share(lambda v: v["maxlen"] >= 2000),
        sites=dict(inner=total("inner_sites"), inner_hard=total("inner_hard"), scope_amb=total("scope_amb"),
                   scope_helps=total("scope_helps"), copy=total("copy_sites"), copy_lines=total("copy_lines")),
    )
    out["ids"] = dict(scope=ids("scope_helps"), copy=ids("copy_sites"), each=ids("each"))
    out["ids"]["union"] = sorted(set().union(*out["ids"].values()))
    return out


def result_text(content: object) -> str:
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(x.get("text", "") for x in content if isinstance(x, dict))
    return ""


def refusal_class(first: str) -> str:
    if re.search(r"locates \d+ lines", first):
        return "ambiguous where"
    if "needs a version" in first:
        return "version"
    if re.search(r"expected \x60first\x60|\x60last\x60|no \x60first\x60", first):
        return "firstLast"
    if "brace" in first:
        return "braces"
    if "too little indent" in first:
        return "indent"
    if re.search(r"block|has no value|has no closing", first):
        return "blockForm"
    return "other"


def transcript_blocks(path: str):
    with gzip.open(path, "rt", encoding="utf-8") as f:
        for ln in f:
            try:
                ev = json.loads(ln)
            except json.JSONDecodeError:
                continue
            m = ev.get("message") or {}
            content = m.get("content") if isinstance(m, dict) else None
            if isinstance(content, list):
                yield from (bl for bl in content if isinstance(bl, dict))


def scan_transcript(path: str, cls: Counter, others: Counter, forms: Counter) -> int:
    uses: dict = {}
    execs = 0
    for bl in transcript_blocks(path):
        if bl.get("type") == "tool_use":
            uses[bl.get("id")] = (bl.get("input") or {}).get("command", "")
        elif bl.get("type") == "tool_result" and bl.get("tool_use_id") in uses:
            cmd = uses[bl["tool_use_id"]]
            if "tx exec" not in cmd or "<<" not in cmd:
                continue
            text = result_text(bl.get("content"))
            if DENIED.search(text):
                continue
            execs += 1
            for name, pat in FORMS.items():
                forms[name] += len(re.findall(pat, cmd))
            if Patterns().exec_failed(1 if bl.get("is_error") else 0, text):
                mm = re.search(r"^error: (.*)$", text, re.M)
                first = mm.group(1) if mm else text.strip().split("\n")[0]
                k = refusal_class(first)
                cls[k] += 1
                if k == "other":
                    others[re.sub(r"\x60[^\x60]*\x60", "QX", first)[:90]] += 1
    return execs


def transcripts_report(ab_dir: Path) -> dict:
    runs: dict = {}
    others, forms = Counter(), Counter()
    execs = 0
    for rd in sorted(glob.glob(os.path.join(ab_dir, "*-r*"))):
        cls: Counter = Counter()
        for tp in glob.glob(os.path.join(rd, "transcripts", "*.jsonl.gz")):
            execs += scan_transcript(tp, cls, others, forms)
        runs[os.path.basename(rd)] = dict(cls)
    tot: Counter = Counter()
    for v in runs.values():
        tot.update(v)
    return dict(execs_sent=execs, refusals=dict(tot), refusals_total=sum(tot.values()), by_run=runs,
                other_top=others.most_common(12), forms=dict(forms))


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("corpus", help="shape shares and task ids")
    c.add_argument("--tasks-dir", type=Path, default=BENCH_DIR / "corpus" / "tasks")
    t = sub.add_parser("transcripts", help="refusal classes and addressing forms")
    t.add_argument("dir", type=Path)
    args = ap.parse_args(argv)
    rep = corpus_report(args.tasks_dir) if args.cmd == "corpus" else transcripts_report(args.dir)
    print(strict_yaml.dump(rep), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
