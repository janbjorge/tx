"""Gate of the batch notation: tx before it (old) and after it (new) on Haiku.

  python3 gate.py run OLD_TX NEW_TX OUT --budget USD
  python3 gate.py probe OUT --budget USD
  python3 gate.py report OUT

Adapted from ../2026-12-23-read-flags/gate.py. The tasks are questions in plain
words about an export of this repository without tx-cli and the docs, which
teach the old form. A script computes the right answers. No prompt names a
notation. The probe asks for a command with no help text at all.

The rule, fixed before the first paid run: on the tasks with several places,
calls per run fall by 10% or more, at most 2 fewer runs are right, and no more
calls are refused.
"""

import argparse
import collections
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
COMMIT = "d2ea2d7"
CRATES = [f"crates/{name}" for name in ("tx-app", "tx-domain", "tx-lang", "tx-sandbox", "tx-store-sqlite", "tx-tui")]
DENY = " ".join(f"Bash({c}:*)" for c in "ls cat rg grep find sed awk diff git echo printf python3 cp mv rm head tail wc".split())
PROMPT = """Answer a question about the files in the current directory.
Use only the tx CLI to search and read: run `tx --help` to learn it.
Each shell call may hold only tx commands, also in a pipe: the harness denies any other command.
Do not edit files.

{question}

End your reply with one line: ANSWER: followed by the answer. Separate several items with " ; ", in the order of the question.
Write no backticks and no other text on that line."""
REFUSED = re.compile(r"^(error: (unexpected|invalid|unrecognized|the following)|tx error: |cannot read )", re.M)
SEVERAL = ("lines", "files", "same")

PROBES = {
    "write": """A command line tool named `{tool}` prints lines of text files. You have no help text for it.
Write the one shell command that you would try first to print all of this in a single call of {tool}:
lines {a} to {b} and lines {c} to {d} of src/{f}, and lines {e} to {g} of src/{h}.
Reply with the command only.""",
    "comma": """A command line tool named `{tool}` prints lines of text files. You have no help text for it.
Which lines of the file does `{tool} src/{f}:{a},{c}` print? Choose what you find most likely.
Reply with one word: TWO if it prints only the lines {a} and {c}, or RANGE if it prints all lines from {a} to {c}.""",
}


def functions(lines):
    """Yield (name, first line, last line) of each function whose name is unique in the file."""
    for i, line in enumerate(lines):
        match = re.match(r"(\s*)(?:pub(?:\(crate\))? )?fn (\w+)\(.*\{$", line)
        if match and sum(f"fn {match[2]}(" in other for other in lines) == 1:
            end = next((j for j in range(i + 1, len(lines)) if lines[j] == match[1] + "}"), None)
            if end and 15 <= end - i <= 65:
                yield match[2], i + 1, end + 1


def tasks(root):
    texts = {p.relative_to(root).as_posix(): p.read_text().split("\n") for p in sorted(root.glob("crates/**/*.rs"))}
    bodies = {name: list(functions(lines)) for name, lines in texts.items()}
    rng = random.Random(11)
    out = []
    for _ in range(15):
        wanted = []
        for name in rng.sample([n for n in texts if len(texts[n]) > 300], 2):
            plain = [i + 1 for i, ln in enumerate(texts[name]) if re.fullmatch(r"\s*[\w(].{12,60}", ln) and "`" not in ln and " ; " not in ln]
            wanted += [(name, number) for number in sorted(rng.sample(plain, 2))]
        places = ", ".join(f"line {number} of {name}" for name, number in wanted)
        out.append(("lines", f"What is the text of these lines: {places}?", [texts[name][number - 1].strip() for name, number in wanted]))
    for _ in range(15):
        picked = [(name, *rng.choice(bodies[name])) for name in rng.sample([n for n in bodies if bodies[n]], 3)]
        places = ", ".join(f"`{function}` in {name}" for name, function, _, _ in picked)
        out.append(("files", f"On which line number does each of these functions end (the line of its closing brace): {places}?", [str(end) for *_, end in picked]))
    for _ in range(15):
        name = rng.choice([n for n in bodies if len(bodies[n]) >= 6])
        picked = sorted(rng.sample(bodies[name], 3), key=lambda item: item[1])
        places = ", ".join(f"`{function}`" for function, _, _ in picked)
        out.append(("same", f"In {name}, on which line number does each of these functions end (the line of its closing brace): {places}?", [str(end) for *_, end in picked]))
    for _ in range(15):
        name = rng.choice([n for n in bodies if bodies[n]])
        function, _, end = rng.choice(bodies[name])
        out.append(("one", f"In {name}, on which line number does the function `{function}` end (the line of its closing brace)?", [str(end)]))
    return [dict(id=f"{kind}-{i:02}", question=q, want=w) for i, (kind, q, w) in enumerate(out)]


def claude(prompt, cwd, env, *tools):
    return subprocess.run(
        ["claude", "-p", "--model", "haiku", "--safe-mode", "--strict-mcp-config", *tools, "--disable-slash-commands",
         "--no-session-persistence", "--output-format", "stream-json", "--verbose", "--max-budget-usd", "0.10"],
        cwd=cwd, env=env, input=prompt, capture_output=True, text=True, timeout=600, check=False).stdout


def ask(task, arm, round_no, tx, snapshot, out):
    ws = Path(tempfile.mkdtemp(prefix="txgate-"))
    try:
        shutil.copytree(snapshot, ws / "w")
        (ws / "bin").mkdir()
        shutil.copy2(tx, ws / "bin" / "tx")
        env = {**os.environ, "PATH": f"{ws / 'bin'}:{os.environ['PATH']}", "TX_ROOT": str(ws / "w"), "TX_AGENT": "bench"}
        env.pop("TX_ENFORCE", None)
        subprocess.run(["tx", "init"], cwd=ws / "w", env=env, check=True, capture_output=True)
        transcript = claude(PROMPT.format(question=task["question"]), ws / "w", env, "--tools", "Bash", "--allowedTools", "Bash(tx:*)",
                            "--permission-prompts", "none", "--permission-mode", "auto", "--disallowedTools", DENY)
    finally:
        shutil.rmtree(ws, ignore_errors=True)
    (out / "transcripts").mkdir(parents=True, exist_ok=True)
    (out / "transcripts" / f"{task['id']}-r{round_no}-{arm}.jsonl").write_text(transcript)
    return score(task, arm, round_no, transcript)


def events(transcript):
    for line in transcript.splitlines():
        try:
            yield json.loads(line)
        except ValueError:
            continue


def score(task, arm, round_no, transcript):
    calls, results, final = {}, [], {}
    for event in events(transcript):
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
    refused = [c for c, body, _ in results if REFUSED.search(body)]
    denied = [c for c, body, err in results if err and re.search(r"permission|denied|requires approval", body, re.I)]
    answers = re.findall(r"ANSWER:\s*(.+)", final.get("result") or "")
    got = [a.strip().strip("`") for a in answers[-1].split(" ; ")] if answers else []
    return dict(task=task["id"], arm=arm, round=round_no, right=got == task["want"], got=got, want=task["want"], calls=len(calls),
                commands=list(calls.values()), refused=len(refused), refused_calls=refused, denied=len(denied),
                turns=final.get("num_turns"), cost=final.get("total_cost_usd") or 0.0, ended=final.get("subtype"))


def read_rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def run(args):
    args.out.mkdir(parents=True, exist_ok=True)
    rows_path = args.out / "rows.jsonl"
    rows = read_rows(rows_path)
    done = {(r["task"], r["round"]) for r in rows}
    lock = threading.Lock()
    with tempfile.TemporaryDirectory(prefix="txgate-src-") as tmp:
        archive = subprocess.run(["git", "archive", COMMIT, *CRATES], cwd=REPO, check=True, capture_output=True)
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


def probe(args):
    args.out.mkdir(parents=True, exist_ok=True)
    rng = random.Random(17)
    todo = []
    for index in range(args.count):
        a, b, c, d, e, g = [number + rng.randrange(9) for number in (3, 40, 90, 120, 210, 260)]
        fill = dict(tool=rng.choice(["peek", "view", "lines"]), a=a, b=b, c=c, d=d, e=e, g=g, f=rng.choice(["lexer.rs", "app.py", "store.go"]), h=rng.choice(["parser.rs", "main.py", "types.go"]))
        todo += [(kind, text.format(**fill)) for kind, text in PROBES.items() if kind == "write" or index % 2]
    lock, rows = threading.Lock(), []

    def one(item):
        with lock:
            if sum(r["cost"] for r in rows) >= args.budget:
                return
        with tempfile.TemporaryDirectory(prefix="txprobe-") as empty:
            transcript = claude(item[1], empty, dict(os.environ), "--tools", "")
        final = next((e for e in events(transcript) if e.get("type") == "result"), {})
        with lock:
            rows.append(dict(kind=item[0], prompt=item[1], reply=final.get("result") or "", cost=final.get("total_cost_usd") or 0.0))

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(one, todo))
    (args.out / "probe.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    report(args)


def shape(reply):
    """The reply with each number as N and each file as F, without code marks."""
    line = next((ln for ln in reply.splitlines() if ln.strip() and not ln.startswith("```")), "").strip("` ")
    return re.sub(r"\d+", "N", re.sub(r"src/\w+\.\w+", "F", re.sub(r"^\S+", "TOOL", line)))


def report(args):
    rows = read_rows(args.out / "rows.jsonl")
    for name, kinds in (*((kind, (kind,)) for kind in (*SEVERAL, "one")), ("SEVERAL", SEVERAL), ("ALL", (*SEVERAL, "one"))):
        for arm in ("old", "new"):
            mine = [r for r in rows if r["arm"] == arm and r["task"].split("-")[0] in kinds]
            total = {k: sum(r[k] for r in mine) for k in ("right", "refused", "denied", "calls", "cost")}
            print(f"{name:8} {arm} runs={len(mine)} right={total['right']} refused={total['refused']} denied={total['denied']} "
                  f"calls={total['calls']} calls/run={total['calls'] / max(1, len(mine)):.2f} usd={total['cost']:.3f}")
    probes = read_rows(args.out / "probe.jsonl")
    for kind in PROBES:
        mine = [r for r in probes if r["kind"] == kind]
        print(f"probe {kind}: {len(mine)} runs, usd={sum(r['cost'] for r in mine):.3f}")
        for text, count in collections.Counter(shape(r["reply"]) if kind == "write" else r["reply"].strip() for r in mine).most_common(15):
            print(f"  {count:3} {text}")


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(required=True)
    one = sub.add_parser("run")
    one.add_argument("old", type=Path)
    one.add_argument("new", type=Path)
    one.add_argument("--pairs", type=int, default=120)
    one.set_defaults(go=run)
    two = sub.add_parser("probe")
    two.add_argument("--count", type=int, default=40)
    two.set_defaults(go=probe)
    three = sub.add_parser("report")
    three.set_defaults(go=report)
    for command in (one, two, three):
        command.add_argument("out", type=Path)
        command.add_argument("--budget", type=float, default=0.8)
        command.add_argument("--jobs", type=int, default=6)
    args = parser.parse_args()
    args.go(args)


if __name__ == "__main__":
    main()
