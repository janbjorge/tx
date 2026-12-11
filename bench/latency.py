#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Latency baseline for tx commands (plans/drop-daemon.md, task 1).

Times peek, exec, commit, status and log through one tx binary in a temp
copy of the largest corpus task, first with a fresh store, then with a
large store (about 50 dirty buffers and 1000 log rows). Prints p50 and
p95 in ms per command, plus 8 parallel peek calls.

  uv run --script bench/latency.py
  uv run --script bench/latency.py --tx target/debug/tx --calls 50
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
TASKS = REPO / "bench" / "corpus" / "tasks"
EXTRA_FILES = 49
EXTRA_LINES = 1000
LOG_ROWS = 1000
PARALLEL = 8
PARALLEL_ROUNDS = 10


def largest_task() -> Path:
    def size(task: Path) -> int:
        return sum(item.stat().st_size for item in (task / "before").rglob("*") if item.is_file())

    tasks = [task for task in TASKS.glob("*/*") if (task / "before").is_dir()]
    if not tasks:
        sys.exit(f"no tasks under {TASKS}")
    return max(tasks, key=size)


class Tx:
    def __init__(self, binary: Path, root: Path) -> None:
        self.binary = binary
        self.root = root
        self.env = {**os.environ, "TX_AGENT": "latency"}
        self.env.pop("TX_ROOT", None)
        self.subcommands = subprocess.run(
            [binary, "--help"], capture_output=True, text=True, check=True
        ).stdout

    def has(self, name: str) -> bool:
        return f"\n  {name} " in self.subcommands

    def run(self, *args: str, stdin: str | None = None, root: bool = True) -> float:
        argv = [str(self.binary), *args] + (["--root", str(self.root)] if root else [])
        start = time.perf_counter()
        done = subprocess.run(argv, input=stdin, capture_output=True, text=True, env=self.env)
        elapsed = (time.perf_counter() - start) * 1000
        if done.returncode != 0:
            sys.exit(f"{' '.join(argv)} exit {done.returncode}: {done.stdout}{done.stderr}")
        return elapsed


def append_program(path: str, mark: str) -> str:
    return f"insert {{\n  file {{ {path} }}\n  place {{ after last line }}\n  with {{ // {mark} }}\n}}\n"


def pct(samples: list[float], q: float) -> float:
    ordered = sorted(samples)
    return ordered[min(len(ordered) - 1, round(q * (len(ordered) - 1)))]


def parallel_peeks(tx: Tx, main: str) -> tuple[list[float], list[float]]:
    calls: list[float] = []
    walls: list[float] = []
    for _ in range(PARALLEL_ROUNDS):
        barrier = threading.Barrier(PARALLEL)
        times: list[float] = []

        def one(offset: int) -> None:
            barrier.wait()
            times.append(tx.run("peek", main, f"{100 + offset * 40}..{139 + offset * 40}"))

        start = time.perf_counter()
        threads = [threading.Thread(target=one, args=(offset,)) for offset in range(PARALLEL)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        walls.append((time.perf_counter() - start) * 1000)
        if len(times) != PARALLEL:
            sys.exit("a parallel peek failed")
        calls.extend(times)
    return calls, walls


def measure(tx: Tx, main: str, calls: int, label: str) -> dict[str, list[float]]:
    rows: dict[str, list[float]] = {}
    rows["peek"] = [tx.run("peek", main, "100..140") for _ in range(calls)]
    rows["status"] = [tx.run("status") for _ in range(calls)]
    rows["log"] = [tx.run("log") for _ in range(calls)]
    rows["exec"] = [
        tx.run("exec", stdin=append_program(main, f"{label} exec {index}")) for index in range(calls)
    ]
    commits = []
    for index in range(calls):
        tx.run("exec", stdin=append_program(main, f"{label} commit {index}"))
        commits.append(tx.run("commit", main))
    rows["commit"] = commits
    rows["peek x8 (per call)"], rows["peek x8 (wall)"] = parallel_peeks(tx, main)
    return rows


def build_large_state(tx: Tx, main: str) -> list[str]:
    """49 extra files plus main; 950 committed txs, then one staged tx per file."""
    lines = (tx.root / main).read_text().splitlines(keepends=True)[:EXTRA_LINES]
    paths = [main]
    for index in range(EXTRA_FILES):
        rel = f"extra/file_{index:02}.rs"
        (tx.root / rel).parent.mkdir(exist_ok=True)
        (tx.root / rel).write_text("".join(lines))
        paths.append(rel)
    for index in range(LOG_ROWS - len(paths)):
        tx.run("exec", stdin=append_program(paths[index % len(paths)], f"seed {index}"))
    tx.run("commit")
    for path in paths:
        tx.run("exec", stdin=append_program(path, "staged"))
    return paths


def state_counts(tx: Tx) -> tuple[int, int]:
    def read(*args: str) -> object:
        argv = [str(tx.binary), *args, "--json", "--root", str(tx.root)]
        done = subprocess.run(argv, capture_output=True, text=True, check=True, env=tx.env)
        return json.loads(done.stdout)

    status = read("status")
    return len(status["dirty_files"]), len(read("log", "--limit", "100000"))



def store_bytes(root: Path) -> int | None:
    """Size of the state database, for the daemon (cache dir) or .tx/ layout."""
    short = hashlib.sha256(str(root.resolve()).encode()).hexdigest()[:16]
    for candidate in (root / ".tx" / "state.db", Path.home() / ".cache" / "tx" / f"{short}.db"):
        if candidate.exists():
            return sum(
                part.stat().st_size
                for part in candidate.parent.glob(candidate.name + "*")
                if part.is_file()
            )
    return None


def cleanup(tx: Tx) -> None:
    if tx.has("shutdown"):
        subprocess.run([tx.binary, "shutdown", "--root", tx.root], capture_output=True, env=tx.env)
    short = hashlib.sha256(str(tx.root.resolve()).encode()).hexdigest()[:16]
    for leftover in (Path.home() / ".cache" / "tx").glob(f"{short}.*"):
        leftover.unlink(missing_ok=True)
    shutil.rmtree(tx.root, ignore_errors=True)


def table(title: str, rows: dict[str, list[float]]) -> None:
    print(f"\n### {title}\n")
    print("| command | n | p50 ms | p95 ms |")
    print("|---|---:|---:|---:|")
    for name, samples in rows.items():
        print(f"| {name} | {len(samples)} | {pct(samples, 0.5):.1f} | {pct(samples, 0.95):.1f} |")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tx", type=Path, default=REPO / "target" / "debug" / "tx")
    parser.add_argument("--calls", type=int, default=50)
    args = parser.parse_args()
    binary = args.tx.resolve()
    task = largest_task()
    root = Path(tempfile.mkdtemp(prefix="tx-latency-")).resolve()
    shutil.copytree(task / "before", root, dirs_exist_ok=True)
    main_path = next(str(p.relative_to(root)) for p in sorted(root.rglob("*")) if p.is_file())
    tx = Tx(binary, root)
    try:
        version = subprocess.run([binary, "--version"], capture_output=True, text=True).stdout
        print(f"binary: {binary} ({version.strip()})")
        print(f"task: {task.relative_to(REPO)} file: {main_path}")
        if tx.has("init"):
            tx.run("init")
        first = tx.run("status")
        floor = {"--version (process start)": [tx.run("--version", root=False) for _ in range(args.calls)]}
        table("Process start floor", floor)
        print(f"\nfirst call (cold, includes any daemon spawn): {first:.1f} ms")
        table("Small state (fresh store, one file)", measure(tx, main_path, args.calls, "small"))
        print(f"\nstore bytes after small run: {store_bytes(root)}")
        start = time.perf_counter()
        paths = build_large_state(tx, main_path)
        built = time.perf_counter() - start
        dirty, rows = state_counts(tx)
        print(f"\nlarge state: {dirty} dirty buffers, {rows} log rows, built in {built:.1f} s")
        if dirty != len(paths):
            sys.exit(f"expected {len(paths)} dirty buffers, got {dirty}")
        print(f"store bytes: {store_bytes(root)}")
        table("Large state (50 dirty buffers, ~1000 log rows)", measure(tx, main_path, args.calls, "large"))
        dirty, rows = state_counts(tx)
        print(f"\nafter large run: {dirty} dirty buffers, {rows} log rows")
        print(f"store bytes: {store_bytes(root)}")
    finally:
        cleanup(tx)


if __name__ == "__main__":
    main()
