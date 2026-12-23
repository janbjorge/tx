"""Gate of part 1 in plans/three-gaps.md: 60 search tasks on Haiku, with the tx
from before the read flags (old) and after them (new).

  python3 gate.py run OLD_TX NEW_TX OUT --pairs N --budget USD
  python3 gate.py report OUT

The tasks are questions in plain words about an export of this repository. A
script computes the right answers. No prompt names a flag.
"""

import argparse
import json
import os
import random
import re
import shutil
import subprocess
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
COMMIT = "ca8b1b3"
DENY = " ".join(f"Bash({c}:*)" for c in "ls cat rg grep find sed awk diff git echo printf python3 cp mv rm head tail wc".split())
PROMPT = """Answer a question about the files in the current directory.
Use only the tx CLI to search and read: run `tx --help` to learn it.
Each shell call may hold only tx commands, also in a pipe: the harness denies any other command.
Do not edit files.

{question}

End your reply with one line: ANSWER: followed by the answer. Separate several items with " ; ".
Write no backticks and no other text on that line."""


def tasks(root):
    texts = {}
    for path in sorted([*root.glob("docs/**/*.md"), *root.glob("crates/**/*.rs")]):
        texts[path.relative_to(root).as_posix()] = path.read_text().split("\n")
    rng = random.Random(5)
    out = []

    words = set()
    for name, lines in texts.items():
        if name.startswith("docs/"):
            words.update(re.findall(r"[A-Za-z]{5,}", " ".join(lines)))
    found = []
    for word in sorted({w.lower() for w in words}):
        docs = [n for n in texts if n.startswith("docs/")]
        any_case = [n for n in docs if any(word in ln.lower() for ln in texts[n])]
        exact = [n for n in docs if any(word in ln for ln in texts[n])]
        if 2 <= len(any_case) <= 6 and any_case != exact:
            found.append((f'Which files under docs/ contain the text "{word}", in any mix of upper and lower case?', any_case))
    out += [("case", *t) for t in rng.sample(found, 15)]

    found = []
    for name, lines in texts.items():
        for i, ln in enumerate(lines):
            m = re.match(r"\s*(?:pub(?:\(crate\))? )?(struct|enum) (\w+) \{$", ln)
            if m and i + 2 < len(lines) and "tests" not in name:
                where = [k for k, v in texts.items() if any(re.search(rf"\b{m[1]} {m[2]} \{{", x) for x in v)]
                if len(where) == 1:
                    found.append((f"Somewhere under crates/, the {m[1]} `{m[2]}` is defined. What is the text of the line directly after its opening line?", [lines[i + 1].strip()]))
    out += [("after", *t) for t in rng.sample(found, 15)]

    found = []
    calls = set()
    for name, lines in texts.items():
        if name.endswith(".rs"):
            calls.update(re.findall(r"\b([a-z]+_[a-z_]+)\(", "\n".join(lines)))
    for call in sorted(calls):
        hits = [n for n in texts if n.endswith(".rs") and any(f"{call}(" in ln for ln in texts[n])]
        kept = [n for n in hits if not n.endswith("tests.rs")]
        if 2 <= len(kept) <= 5 and len(hits) > len(kept):
            found.append((f'Which files under crates/ contain the text "{call}("? Leave out every file whose name ends in tests.rs.', kept))
    out += [("glob", *t) for t in rng.sample(found, 15)]

    found = []
    for name, lines in texts.items():
        for i, ln in enumerate(lines):
            m = re.match(r"(\s*)(?:pub(?:\(crate\))? )?fn (\w+)\(.*\{$", ln)
            if m and name.endswith(".rs") and sum(f"fn {m[2]}(" in x for x in lines) == 1:
                end = next((j for j in range(i + 1, len(lines)) if lines[j] == m[1] + "}"), None)
                if end and 25 <= end - i <= 65:
                    found.append((f"In {name}, on which line number does the function `{m[2]}` end (the line of its closing brace)?", [str(end + 1)]))
    out += [("block", *t) for t in rng.sample(found, 15)]
    return [dict(id=f"{kind}-{i:02}", question=q, want=w) for i, (kind, q, w) in enumerate(out)]


def ask(task, arm, round_no, tx, snapshot, out):
    ws = Path(tempfile.mkdtemp(prefix="txgate-"))
    try:
        shutil.copytree(snapshot, ws / "w")
        (ws / "bin").mkdir()
        shutil.copy2(tx, ws / "bin" / "tx")
        env = {**os.environ, "PATH": f"{ws / 'bin'}:{os.environ['PATH']}", "TX_ROOT": str(ws / "w"), "TX_AGENT": "bench"}
        env.pop("TX_ENFORCE", None)
        subprocess.run(["tx", "init"], cwd=ws / "w", env=env, check=True, capture_output=True)
        run = subprocess.run(
            ["claude", "-p", "--model", "haiku", "--safe-mode", "--strict-mcp-config", "--tools", "Bash",
             "--allowedTools", "Bash(tx:*)", "--permission-prompts", "none", "--permission-mode", "auto",
             "--disallowedTools", DENY, "--disable-slash-commands", "--no-session-persistence",
             "--output-format", "stream-json", "--verbose", "--max-budget-usd", "0.10"],
            cwd=ws / "w", env=env, input=PROMPT.format(question=task["question"]),
            capture_output=True, text=True, timeout=600, check=False)
    finally:
        shutil.rmtree(ws, ignore_errors=True)
    (out / "transcripts").mkdir(parents=True, exist_ok=True)
    (out / "transcripts" / f"{task['id']}-r{round_no}-{arm}.jsonl").write_text(run.stdout)
    return score(task, arm, round_no, run.stdout)


def score(task, arm, round_no, transcript):
    calls, results, final = {}, [], {}
    for line in transcript.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("type") == "result":
            final = event
        message = event.get("message")  # a system event can hold plain text here
        content = message.get("content") if isinstance(message, dict) else []
        for block in content if isinstance(content, list) else []:
            if block.get("type") == "tool_use":
                calls[block["id"]] = (block.get("input") or {}).get("command", "")
            elif block.get("type") == "tool_result":
                body = block.get("content")
                body = body if isinstance(body, str) else "".join(b.get("text", "") for b in body or [])
                results.append((calls.get(block.get("tool_use_id"), ""), body, bool(block.get("is_error"))))
    refused = [c for c, body, _ in results
               if re.search(r"error: (unexpected argument|invalid value|unrecognized)|tx error: invalid (span|end|start)|^invalid (glob|regex)", body, re.M)]
    denied = [c for c, body, err in results if err and re.search(r"permission|denied|requires approval", body, re.I)]
    answers = re.findall(r"ANSWER:\s*(.+)", final.get("result") or "")
    got = [a.strip().strip("`") for a in answers[-1].split(" ; ")] if answers else []
    return dict(task=task["id"], arm=arm, round=round_no, right=sorted(got) == sorted(task["want"]), got=got,
                want=task["want"], calls=len(calls), refused=len(refused), refused_calls=refused, denied=len(denied),
                turns=final.get("num_turns"), cost=final.get("total_cost_usd") or 0.0, ended=final.get("subtype"))


def run(args):
    args.out.mkdir(parents=True, exist_ok=True)
    rows_path = args.out / "rows.jsonl"
    rows = [json.loads(x) for x in rows_path.read_text().splitlines()] if rows_path.exists() else []
    done = {(r["task"], r["round"]) for r in rows}
    lock = threading.Lock()
    with tempfile.TemporaryDirectory(prefix="txgate-src-") as tmp:
        archive = subprocess.run(["git", "archive", COMMIT, "docs", "crates"], cwd=REPO, check=True, capture_output=True)
        subprocess.run(["tar", "-x", "-C", tmp], input=archive.stdout, check=True)
        todo = [(t, r) for r in (1, 2) for t in tasks(Path(tmp)) if (t["id"], r) not in done]
        random.Random(3).shuffle(todo)
        todo.sort(key=lambda item: item[1])

        def pair(item):
            task, round_no = item
            with lock:
                if sum(r["cost"] for r in rows) >= args.budget:
                    return
            # Both arms of a pair run, so a stop at the budget keeps them equal.
            # The first arm of a pair pays for the prompt cache, so the arms take turns.
            arms = [("old", args.old), ("new", args.new)]
            if (int(task["id"][-2:]) + round_no) % 2:
                arms.reverse()
            pair_rows = [ask(task, arm, round_no, tx, tmp, args.out) for arm, tx in arms]
            with lock:
                rows.extend(pair_rows)
                with rows_path.open("a") as file:
                    file.writelines(json.dumps(r) + "\n" for r in pair_rows)

        with ThreadPoolExecutor(args.jobs) as pool:
            list(pool.map(pair, todo[: args.pairs]))
    report(args)


def report(args):
    rows = [json.loads(x) for x in (args.out / "rows.jsonl").read_text().splitlines()]
    for kind in ("case", "after", "glob", "block", ""):
        for arm in ("old", "new"):
            mine = [r for r in rows if r["arm"] == arm and r["task"].startswith(kind)]
            total = {k: sum(r[k] for r in mine) for k in ("right", "refused", "denied", "calls", "cost")}
            hit = sum(r["refused"] > 0 for r in mine)
            print(f"{kind or 'ALL':6} {arm} runs={len(mine)} right={total['right']} runs_with_refusal={hit} "
                  f"refused={total['refused']} denied={total['denied']} calls={total['calls']} "
                  f"calls/run={total['calls'] / max(1, len(mine)):.2f} usd={total['cost']:.3f}")


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(required=True)
    one = sub.add_parser("run")
    one.add_argument("old", type=Path)
    one.add_argument("new", type=Path)
    one.add_argument("out", type=Path)
    one.add_argument("--pairs", type=int, default=120)
    one.add_argument("--budget", type=float, default=0.9)
    one.add_argument("--jobs", type=int, default=6)
    one.set_defaults(go=run)
    two = sub.add_parser("report")
    two.add_argument("out", type=Path)
    two.set_defaults(go=report)
    args = parser.parse_args()
    args.go(args)


main()
