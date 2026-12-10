#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["tiktoken==0.12.0"]
# ///
"""Measure CLI transcript tokens, not model usage, on verified edit tasks.

The study covers workflows built from the single-edit commands that the CLI
removed on 2026-12-10. It needs a binary built from the revision in
STUDY_REVISION, passed with --tx-bin. Its baseline workflows are frozen
copies of the old mock tx arm, so later changes to run_ab.py do not move them.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shlex
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from unittest.mock import patch

import tiktoken

import run_ab
from fixtures import FIXTURE_BUILDERS, materialize_fixture

SCOPES = {
    "single_fn_edit": ["pricing.py"],
    "multi_file_rename": ["normalize.py", "catalog.py", "routes.py"],
    "block_move": ["pipeline.py"],
}
VARIANTS = {
    "single_fn_edit": ["current", "scoped", "narrow_span"],
    "multi_file_rename": ["current", "scoped", "sub"],
    "block_move": ["current", "scoped", "reuse_version", "batch"],
}
ENCODINGS = ("o200k_base", "cl100k_base")
# The measured commands (replace, insert, delete, move, sub) left the CLI on
# 2026-12-10. Only a binary built from this revision runs the study.
STUDY_REVISION = "57aa0c853aa8b3e049f791e9a11001bb70dc2110"


def shell_request(args: list[str], text: str | None) -> str:
    command = shlex.join(["tx", *args])
    if text is None:
        return command
    delimiter = "TX_INPUT"
    while delimiter in text.splitlines():
        delimiter += "_"
    # Keep a shell-replayable request without changing the stdin payload.
    if not text.endswith("\n"):
        return f"printf %s {shlex.quote(text)} | {command}"
    return f"{command} <<'{delimiter}'\n{text}{delimiter}"


class Trace:
    def __init__(self, binary: str, root: Path, task: str, variant: str):
        self.binary = binary
        self.root = root
        self.task = task
        self.variant = variant
        self.env = run_ab._build_arm_env("tx", root, binary)
        self.exchanges: list[dict] = []
        self.original = run_ab._run_tx_cli
        self.before = {
            name: (root / name).read_bytes()
            for name in FIXTURE_BUILDERS[task]()
        }

    def invoke(self, binary, args, workdir, env, stdin_text=None):
        args = list(args)
        if args[0] == "find" and self.variant != "current" and len(args) == 2:
            args.extend(SCOPES[self.task])
        for name, content in self.before.items():
            if (self.root / name).read_bytes() != content:
                raise AssertionError(f"disk changed before commit: {name}")
        result = self.original(binary, args, workdir, env, stdin_text)
        process = result[0]
        self.exchanges.append({
            "args": args,
            "stdin": stdin_text,
            "request": shell_request(args, stdin_text),
            "response": process.stdout + process.stderr,
            "exit_code": process.returncode,
        })
        if process.returncode != 0:
            raise RuntimeError(self.exchanges[-1])
        return result

    def call(self, args: list[str], text: str | None = None) -> str:
        return self.invoke(
            self.binary, args, self.root, self.env, stdin_text=text
        )[0].stdout

    def find(self, pattern: str) -> tuple[str, int, int, str]:
        hits = run_ab._parse_find_hits(self.call(["find", pattern]))
        if len(hits) != 1:
            raise AssertionError(f"expected one definition, got {hits}")
        return hits[0]

    def peek(self, path: str, *selector: str):
        return run_ab._parse_peek_output(self.call(["peek", path, *selector]))


def baseline_single_fn_edit(tx_bin: str, workdir: Path, env: dict[str, str]) -> None:
    """Frozen copy of the old `current` workflow: whole-block `tx replace`."""
    counters = [0, 0, 0]
    find_out = run_ab._must_tx(
        tx_bin, ["find", "def calculate_order_total"], workdir, env, counters
    )
    hits = [h for h in run_ab._parse_find_hits(find_out) if h[0] == "pricing.py"]
    if not hits:
        raise RuntimeError(f"could not locate calculate_order_total in: {find_out}")
    path, _, line_no, _ = hits[0]

    peek_out = run_ab._must_tx(
        tx_bin, ["peek", path, "--block", f"indent:{line_no}"], workdir, env, counters
    )
    _, version, _, _, _, _ = run_ab._parse_peek_output(peek_out)

    new_fn = "\n".join(
        [
            "def calculate_order_total(items: list[LineItem], tax_rate: float = 0.0, discount_pct: float = 0.0) -> float:",
            '    """Return the final order total for a list of line items."""',
            "    subtotal = sum(item.unit_price * item.quantity for item in items)",
            "    clamped_discount = min(max(discount_pct, 0.0), 100.0)",
            "    discounted = subtotal * (1.0 - clamped_discount / 100.0)",
            "    total = discounted * (1.0 + tax_rate)",
            "    return round(total, 2)",
            "",
        ]
    )
    run_ab._must_tx(
        tx_bin,
        [
            "replace",
            f"{path}@v{version}",
            "--block",
            f"indent:{line_no}",
            "--match",
            "def calculate_order_total",
        ],
        workdir,
        env,
        counters,
        stdin_text=new_fn,
    )
    run_ab._must_tx(tx_bin, ["commit"], workdir, env, counters)


def baseline_multi_file_rename(tx_bin: str, workdir: Path, env: dict[str, str]) -> None:
    """Frozen copy of the old `current` workflow: one `tx replace` per file."""
    counters = [0, 0, 0]
    find_out = run_ab._must_tx(
        tx_bin, ["find", "normalize_slug"], workdir, env, counters
    )
    by_file: dict[str, list[int]] = {}
    for path, _, line_no, _ in run_ab._parse_find_hits(find_out):
        if path.startswith("tests/"):
            continue
        by_file.setdefault(path, []).append(line_no)

    for path in sorted(by_file):
        hit_lines = sorted(set(by_file[path]))
        span_start = hit_lines[0]
        span_end = hit_lines[-1]
        peek_out = run_ab._must_tx(
            tx_bin, ["peek", path, f"{span_start}..{span_end}"], workdir, env, counters
        )
        _, version, start_l, end_l, _, content_lines = run_ab._parse_peek_output(peek_out)
        new_body = (
            "\n".join(
                text.replace("normalize_slug", "canonicalize_slug")
                for _, text in content_lines
            )
            + "\n"
        )
        run_ab._must_tx(
            tx_bin,
            ["replace", f"{path}@v{version}", f"{start_l}..{end_l}"],
            workdir,
            env,
            counters,
            stdin_text=new_body,
        )

    run_ab._must_tx(tx_bin, ["commit"], workdir, env, counters)


def baseline_block_move(tx_bin: str, workdir: Path, env: dict[str, str]) -> None:
    """Frozen copy of the old `current` workflow: `tx move`, then `tx replace`."""
    counters = [0, 0, 0]
    find_fn = run_ab._must_tx(
        tx_bin, ["find", "def parse_kv_pairs"], workdir, env, counters
    )
    fn_hits = [h for h in run_ab._parse_find_hits(find_fn) if h[0] == "pipeline.py"]
    if not fn_hits:
        raise RuntimeError(f"could not locate parse_kv_pairs in: {find_fn}")
    fn_line = fn_hits[0][2]

    peek_fn = run_ab._must_tx(
        tx_bin,
        ["peek", "pipeline.py", "--block", f"indent:{fn_line}"],
        workdir,
        env,
        counters,
    )
    _, pipe_ver, _, _, _, _ = run_ab._parse_peek_output(peek_fn)

    peek_import = run_ab._must_tx(
        tx_bin, ["peek", "pipeline.py", "1..8"], workdir, env, counters
    )
    _, _, _, _, _, import_lines = run_ab._parse_peek_output(peek_import)
    import_line = next(
        ln for ln, text in import_lines if text.startswith("from parsers import ")
    )

    peek_parsers = run_ab._must_tx(
        tx_bin, ["peek", "parsers.py", "1..5"], workdir, env, counters
    )
    _, parsers_ver, _, _, parsers_total_lines, _ = run_ab._parse_peek_output(
        peek_parsers
    )

    run_ab._must_tx(
        tx_bin,
        [
            "move",
            f"pipeline.py@v{pipe_ver}",
            "--block",
            f"indent:{fn_line}",
            "--match",
            "def parse_kv_pairs",
            "--to",
            f"parsers.py@v{parsers_ver}",
            "--to-pos",
            f"after:{parsers_total_lines}",
        ],
        workdir,
        env,
        counters,
    )

    # Re-peek the import line to get the updated buffer version after move.
    peek_import_after = run_ab._must_tx(
        tx_bin,
        ["peek", "pipeline.py", f"{import_line}..{import_line}"],
        workdir,
        env,
        counters,
    )
    _, pipe_ver2, _, _, _, _ = run_ab._parse_peek_output(peek_import_after)
    run_ab._must_tx(
        tx_bin,
        [
            "replace",
            f"pipeline.py@v{pipe_ver2}",
            f"{import_line}..{import_line}",
            "--start",
            "from parsers import ",
        ],
        workdir,
        env,
        counters,
        stdin_text="from parsers import parse_bool, parse_csv_line, parse_kv_pairs\n",
    )
    run_ab._must_tx(tx_bin, ["commit"], workdir, env, counters)


BASELINES = {
    "single_fn_edit": baseline_single_fn_edit,
    "multi_file_rename": baseline_multi_file_rename,
    "block_move": baseline_block_move,
}


def require_old_binary(binary: str) -> None:
    """Stop unless the binary still has the removed single-edit commands."""
    probe = subprocess.run(
        [binary, "sub", "--help"], capture_output=True, text=True, check=False
    )
    if probe.returncode != 0:
        raise SystemExit(
            f"{binary} has no `sub` command. This study measures the single-edit "
            f"commands (replace, insert, delete, move, sub) that the CLI removed "
            f"on 2026-12-10. Build revision {STUDY_REVISION} and pass its binary "
            f"with --tx-bin."
        )


def narrow_span(trace: Trace) -> None:
    path, _, line, _ = trace.find("def calculate_order_total")
    _, version, _, _, _, lines = trace.peek(path, "--block", f"indent:{line}")
    start = next(number for number, text in lines if text.strip().startswith("taxed ="))
    end = next(number for number, text in lines if text.strip() == "return discounted")
    trace.call([
        "replace", f"{path}@v{version}", f"{start}..{end}",
        "--start", "taxed =", "--end", "return discounted",
    ], (
        "    clamped_discount = min(max(discount_pct, 0.0), 100.0)\n"
        "    discounted = subtotal * (1.0 - clamped_discount / 100.0)\n"
        "    total = discounted * (1.0 + tax_rate)\n"
        "    return round(total, 2)\n"
    ))
    trace.call(["commit"])


def substitute(trace: Trace) -> None:
    output = trace.call(["find", "normalize_slug"])
    hits = run_ab._parse_find_hits(output)
    count = sum(text.count("normalize_slug") for _, _, _, text in hits)
    if count != 7:
        raise AssertionError(f"fixture changed: expected seven occurrences, got {count}")
    trace.call([
        "sub", r"\bnormalize_slug\b", "canonicalize_slug",
        *SCOPES[trace.task], "--expect", str(count),
    ])
    trace.call(["commit"])


def move_reusing_version(trace: Trace) -> None:
    path, _, line, _ = trace.find("def parse_kv_pairs")
    _, version, _, _, _, _ = trace.peek(path, "--block", f"indent:{line}")
    _, _, _, _, _, imports = trace.peek(path, "1..8")
    import_line = next(
        number for number, text in imports if text.startswith("from parsers import ")
    )
    _, target_version, _, _, total, _ = trace.peek("parsers.py", "1..5")
    text = "from parsers import parse_bool, parse_csv_line, parse_kv_pairs\n"
    if trace.variant == "batch":
        trace.call(["batch"], json.dumps({"ops": [
            {
                "op": "move", "path": path, "version": version,
                "block": f"indent:{line}", "match": "def parse_kv_pairs",
                "to_path": "parsers.py", "to_version": target_version,
                "to_pos": f"after:{total}",
            },
            {
                "op": "replace", "path": path, "version": version,
                "start": import_line, "end": import_line,
                "start_match": "from parsers import ", "text": text,
            },
        ]}, separators=(",", ":")) + "\n")
    else:
        trace.call([
            "move", f"{path}@v{version}", "--block", f"indent:{line}",
            "--match", "def parse_kv_pairs", "--to", f"parsers.py@v{target_version}",
            "--to-pos", f"after:{total}",
        ])
        trace.call([
            "replace", f"{path}@v{version}", f"{import_line}..{import_line}",
            "--start", "from parsers import ",
        ], text)
    trace.call(["commit"])


def execute(binary: str, task: str, variant: str) -> dict:
    with tempfile.TemporaryDirectory(prefix="tx-api-study-") as directory:
        root = Path(directory).resolve()
        files = materialize_fixture(task, root)
        trace = Trace(binary, root, task, variant)
        started = time.perf_counter()
        try:
            with patch.object(run_ab, "_run_tx_cli", side_effect=trace.invoke):
                if variant == "narrow_span":
                    narrow_span(trace)
                elif variant == "sub":
                    substitute(trace)
                elif variant in ("reuse_version", "batch"):
                    move_reusing_version(trace)
                else:
                    BASELINES[task](binary, root, trace.env)
            wall_ms = round((time.perf_counter() - started) * 1000, 2)
            passed, _, output = run_ab.run_verify(
                [sys.executable, "-m", "unittest", "discover", "-s", "tests"], root
            )
            if not passed:
                raise AssertionError(output)
            final = {name: path.read_text() for name, path in files.items()}
            for name in files:
                if name.startswith("tests/"):
                    if files[name].read_bytes() != trace.before[name]:
                        raise AssertionError(f"verification changed: {name}")
            digest = hashlib.sha256(json.dumps(final, sort_keys=True).encode()).hexdigest()
            return {
                "task": task, "variant": variant, "wall_ms": wall_ms,
                "verified": True, "final_sha256": digest, "exchanges": trace.exchanges,
            }
        finally:
            run_ab._shutdown_tx_daemon(binary, root, trace.env)


def token_counts(exchanges: list[dict], encoding: str) -> dict:
    tokenizer = tiktoken.get_encoding(encoding)
    requests = sum(len(tokenizer.encode_ordinary(item["request"])) for item in exchanges)
    responses = sum(len(tokenizer.encode_ordinary(item["response"])) for item in exchanges)
    return {
        "request": requests, "response": responses, "total": requests + responses,
        "calls": len(exchanges),
    }


def projected_exchanges(exchanges: list[dict], projection: str) -> list[dict]:
    result = [dict(item) for item in exchanges]
    if projection == "summary_only":
        for item in result:
            if item["exit_code"] != 0:
                continue
            if item["args"][0] in ("replace", "insert", "delete", "move", "batch"):
                item["response"] = "".join(
                    line for line in item["response"].splitlines(keepends=True)
                    if line.startswith("OK ")
                )
                # Include the hypothetical flag's request cost.
                item["request"] = shell_request(
                    item["args"] + ["--summary"], item["stdin"]
                )
    elif projection == "find_block":
        first, second = result[:2]
        if first["args"][0] != "find" or second["args"][0] != "peek":
            raise AssertionError("projection requires a find followed by a block peek")
        kind = second["args"][-1].split(":")[0]
        second["request"] = shell_request([
            "peek", second["args"][1], "--find", first["args"][1], "--block", kind,
        ], None)
        result.pop(0)
    else:
        raise ValueError(projection)
    return result


def study(binary: str, repeats: int) -> dict:
    rows = []
    for task, variants in VARIANTS.items():
        expected_digest = None
        for variant in variants:
            trials = [execute(binary, task, variant) for _ in range(repeats)]
            first = dict(trials[0])
            expected_digest = expected_digest or first["final_sha256"]
            for trial in trials:
                if trial["final_sha256"] != expected_digest:
                    raise AssertionError(f"output differs: {task}/{variant}")
                trial["counts"] = {
                    name: token_counts(trial["exchanges"], name) for name in ENCODINGS
                }
            first["samples"] = trials
            first["transcripts_identical"] = all(
                trial["exchanges"] == first["exchanges"] for trial in trials
            )
            first["median_wall_ms"] = statistics.median(t["wall_ms"] for t in trials)
            first["counts"] = {
                name: {
                    key: statistics.median(trial["counts"][name][key] for trial in trials)
                    for key in ("request", "response", "total", "calls")
                }
                for name in ENCODINGS
            }
            rows.append(first)
    projections = []
    for row in rows:
        if row["variant"] not in ("narrow_span", "sub", "reuse_version", "batch"):
            continue
        for projection in ("summary_only", "find_block"):
            if row["variant"] == "sub":
                continue
            exchanges = projected_exchanges(row["exchanges"], projection)
            projections.append({
                "task": row["task"], "base": row["variant"], "proposal": projection,
                "implemented": False,
                "counts": {name: token_counts(exchanges, name) for name in ENCODINGS},
            })
    return {
        "measurement": "CLI transcript tokens; not billed model tokens",
        "tokenizer": f"tiktoken {tiktoken.__version__}", "repeats": repeats,
        "git_revision": subprocess.check_output(
            ["git", "--no-pager", "rev-parse", "HEAD"], cwd=run_ab.REPO_ROOT, text=True
        ).strip(),
        "binary_sha256": hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        "rows": rows, "projections": projections,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--tx-bin",
        required=True,
        help=f"tx binary built from revision {STUDY_REVISION}, with the removed commands",
    )
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--out", type=Path, default=Path("target/bench-api/study.json"))
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    binary = run_ab.resolve_tx_bin(args.tx_bin)
    require_old_binary(binary)
    report = study(binary, args.repeats)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n")
    print("Verified CLI transcripts. Counts exclude prompts, reasoning, and history replay.")
    for row in report["rows"]:
        counts = row["counts"]["o200k_base"]
        print(
            f"{row['task']:18} {row['variant']:14} "
            f"calls={counts['calls']} request={counts['request']:4} "
            f"response={counts['response']:4} total={counts['total']:4}"
        )
    for row in report["projections"]:
        print(
            f"PROJECTION {row['task']}/{row['base']}/{row['proposal']}: "
            f"{row['counts']['o200k_base']}"
        )
    print(f"Raw transcripts and both tokenizers: {args.out}")


if __name__ == "__main__":
    main()
