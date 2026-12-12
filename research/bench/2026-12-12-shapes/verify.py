#!/usr/bin/env python3
"""Usage: python3 -I research/bench/2026-12-12-shapes/verify.py TX_BINARY [TASK...]

Re-run each today.txn of the paper check on a scratch copy of before/ and compare with after/.
Also count statements, with lines and spans of every .txn mechanically."""
import json, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path

SHAPES = Path(__file__).resolve().parent
REPO = SHAPES.parents[2]
TASKS = REPO / "bench/corpus/tasks"
TX = sys.argv[1] if "/" not in sys.argv[1] else str(Path(sys.argv[1]).resolve())
ONLY = set(sys.argv[2:])
HEADS = re.compile(r"^(replace|delete|insert|move|sub|copy) \{\s*$")
SPAN = re.compile(r"\blines \d+\.\.\d+")


def counts(text):
    lines = text.splitlines()
    st = sum(1 for x in lines if HEADS.match(x))
    spans = len(SPAN.findall(text))
    w, i = 0, 0
    while i < len(lines):
        s = lines[i].strip()
        if s.startswith("with {") and s != "with {" and s.endswith("}"):
            w += 1
        elif s == "with {":
            ind = len(lines[i]) - len(lines[i].lstrip())
            j = i + 1
            while j < len(lines) and not (lines[j].strip() == "}" and len(lines[j]) - len(lines[j].lstrip()) == ind):
                j += 1
            w += j - i - 1
            i = j
        i += 1
    return {"statements": st, "with_lines": w, "spans": spans}


def task_dir(tid):
    repo, sha = tid.rsplit("-", 1)
    hits = sorted((TASKS / repo).glob(sha + "*"))
    assert len(hits) == 1, (tid, hits)
    return hits[0]


def files(root):
    return {p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()}


env = {k: v for k, v in os.environ.items() if k != "TX_ROOT"}
env["TX_AGENT"] = "verify"
for d in sorted(p for p in SHAPES.iterdir() if (p / "today.txn").exists()):
    tid = d.name
    if ONLY and tid not in ONLY:
        continue
    td = task_dir(tid)
    before, after = td / "before", td / "after"
    row = {"task": tid, "progs": {f.stem: counts(f.read_text()) for f in sorted(d.glob("*.txn"))}}
    ws = Path(tempfile.mkdtemp(prefix="txverify-"))
    try:
        shutil.copytree(before, ws, dirs_exist_ok=True)
        subprocess.run([TX, "init"], cwd=ws, env=env, capture_output=True, check=True)
        ex = subprocess.run([TX, "exec", "--intent", "paper check verify"], cwd=ws, env=env,
                            input=(d / "today.txn").read_text(), capture_output=True, text=True)
        row["exec"] = ex.returncode
        if ex.returncode:
            row["exec_out"] = (ex.stdout + ex.stderr)[:600]
        cm = subprocess.run([TX, "commit"], cwd=ws, env=env, capture_output=True, text=True)
        row["commit"] = cm.returncode
        fb, fa = files(before), files(after)
        row["new_files"] = sorted(fa - fb)
        row["deleted_files"] = sorted(fb - fa)
        row["mismatch"] = sorted(f for f in fa & fb if (ws / f).read_bytes() != (after / f).read_bytes())
        row["ok"] = ex.returncode == 0 and cm.returncode == 0 and not row["mismatch"]
    finally:
        shutil.rmtree(ws, ignore_errors=True)
    print(json.dumps(row), flush=True)
