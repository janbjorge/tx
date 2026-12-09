#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""A/B token-savings benchmark harness for tx vs native file editing.

Runs each benchmark task in two isolated temporary workspaces:
  - Control (`native`): TX_ENFORCE=0, no tx hook or skill in the workdir
  - Treatment (`tx`): TX_ENFORCE=1, TX_ROOT=<workdir>, TX_AGENT=bench-tx, plus a
    project-level `tx hook --enforce` hook and the bundled tx skill

The native arm is flagged as contaminated when a tx daemon socket appears for
its workdir, which means the agent used tx anyway (for example through a
user-level skill). Keep `~/.cursor/skills` and `~/.claude/skills` free of tx
for a clean A/B.

Supports four runners:
  - `claude`: invokes Claude Code CLI (`claude -p ... --output-format json`)
  - `agent` / `cursor`: invokes Cursor Agent CLI (`agent -p --output-format json --force --trust ...`)
  - `cmd`: invokes a user-supplied shell command template (`{prompt}`, `{cwd}`)
  - `mock`: deterministic local runner (native direct file edit vs real `tx` CLI)
"""

from __future__ import annotations

import argparse
import dataclasses
from dataclasses import dataclass, field
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from typing import Any

BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parent
DEFAULT_TASKS_PATH = BENCH_DIR / "tasks.json"
SKILL_SRC_DIR = REPO_ROOT / ".agents" / "skills" / "tx"

if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

from fixtures import materialize_fixture  # noqa: E402

FIND_HEADER_RE = re.compile(r"^(.+)@v(\d+)$")
FIND_HIT_RE = re.compile(r"^(\d+):(.*)$")
PEEK_HEADER_RE = re.compile(r"^(.+?)@v(\d+)\s+(\d+)\.\.(\d+)\s+\((\d+)/(\d+)\s+lines\)$")
PEEK_LINE_RE = re.compile(r"^(\d+)\|(.*)$")


@dataclass
class UsageMetrics:
    input_tokens: int = 0
    cache_read_input_tokens: int = 0
    cache_creation_input_tokens: int = 0
    output_tokens: int = 0
    total_cost_usd: float | None = None
    num_turns: int = 0
    duration_ms: int | None = None

    @property
    def total_input_tokens(self) -> int:
        return (
            self.input_tokens
            + self.cache_read_input_tokens
            + self.cache_creation_input_tokens
        )

    @property
    def total_tokens(self) -> int:
        return self.total_input_tokens + self.output_tokens


@dataclass
class ArmResult:
    arm: str
    usage: UsageMetrics
    wall_ms: int
    passed: bool
    verify_exit_code: int
    verify_output: str = ""
    tx_stats: dict[str, Any] | None = None
    workdir: str = ""
    error: str | None = None
    tx_daemon_seen: bool = False

    @property
    def contaminated(self) -> bool:
        """True when the native arm reached the tx daemon."""
        return self.arm == "native" and self.tx_daemon_seen

    @property
    def tx_est_tokens_saved(self) -> int:
        if not self.tx_stats:
            return 0
        return int(self.tx_stats.get("est_total_tokens_saved", 0) or 0)


@dataclass
class TaskComparison:
    task_id: str
    description: str
    native: ArmResult
    tx: ArmResult

    @property
    def tokens_saved(self) -> int:
        return self.native.usage.total_tokens - self.tx.usage.total_tokens

    @property
    def pct_saved(self) -> float:
        return pct_saved(self.native.usage.total_tokens, self.tx.usage.total_tokens)


@dataclass
class BenchmarkReport:
    runner: str
    tx_bin: str | None
    tasks: list[TaskComparison] = field(default_factory=list)

    def to_dict(self) -> dict[str, Any]:
        totals = compute_totals(self.tasks)
        return {
            "runner": self.runner,
            "tx_bin": self.tx_bin,
            "tasks": [
                {
                    "task_id": item.task_id,
                    "description": item.description,
                    "tokens_saved": item.tokens_saved,
                    "pct_saved": round(item.pct_saved, 2),
                    "native": _arm_to_dict(item.native),
                    "tx": _arm_to_dict(item.tx),
                }
                for item in self.tasks
            ],
            "totals": totals,
        }


def _arm_to_dict(arm: ArmResult) -> dict[str, Any]:
    data = dataclasses.asdict(arm)
    data["usage"]["total_input_tokens"] = arm.usage.total_input_tokens
    data["usage"]["total_tokens"] = arm.usage.total_tokens
    data["tx_est_tokens_saved"] = arm.tx_est_tokens_saved
    data["contaminated"] = arm.contaminated
    return data


def tx_socket_path(workdir: Path) -> Path:
    """Mirror tx-daemon's socket_path_for_root for a workspace root."""
    canonical = str(workdir.resolve())
    digest = hashlib.sha256(canonical.encode("utf-8")).hexdigest()[:16]
    home = os.environ.get("HOME")
    base_dir = Path(home) / ".cache" / "tx" if home else Path(tempfile.gettempdir()) / "tx"
    return base_dir / f"{digest}.sock"


def install_tx_arm_config(runner: str, workdir: Path, tx_bin: str) -> None:
    """Write a project-level enforce hook and the tx skill into the tx arm workdir."""
    hook_cmd = f"{shlex.quote(tx_bin)} hook --enforce"
    if runner in ("agent", "cursor"):
        config_dir = workdir / ".cursor"
        hooks = {
            "version": 1,
            "hooks": {
                "preToolUse": [
                    {"matcher": "Write|StrReplace|Edit", "command": hook_cmd}
                ]
            },
        }
        hooks_file = config_dir / "hooks.json"
    elif runner == "claude":
        config_dir = workdir / ".claude"
        hooks = {
            "hooks": {
                "PreToolUse": [
                    {
                        "matcher": "Edit|Write|MultiEdit",
                        "hooks": [{"type": "command", "command": hook_cmd}],
                    }
                ]
            }
        }
        hooks_file = config_dir / "settings.json"
    else:
        return

    config_dir.mkdir(parents=True, exist_ok=True)
    hooks_file.write_text(json.dumps(hooks, indent=2) + "\n", encoding="utf-8")
    shutil.copytree(SKILL_SRC_DIR, config_dir / "skills" / "tx", dirs_exist_ok=True)


def pct_saved(baseline: int, treatment: int) -> float:
    """Return percentage reduction from baseline to treatment."""
    if baseline <= 0:
        return 0.0
    return ((baseline - treatment) / baseline) * 100.0


def _to_int(value: Any, default: int = 0) -> int:
    if value is None or isinstance(value, bool):
        return default
    try:
        return int(value)
    except (TypeError, ValueError):
        return default


def _to_float_or_none(value: Any) -> float | None:
    if value is None or isinstance(value, bool):
        return None
    try:
        return float(value)
    except (TypeError, ValueError):
        return None


def _extract_json_payload(raw: str) -> dict[str, Any] | None:
    """Parse a JSON object from stdout, falling back to the last valid JSON line."""
    text = raw.strip()
    if not text:
        return None
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
        if isinstance(parsed, list):
            for entry in reversed(parsed):
                if isinstance(entry, dict) and (
                    "usage" in entry
                    or "input_tokens" in entry
                    or "inputTokens" in entry
                    or "total_cost_usd" in entry
                ):
                    return entry
            for entry in reversed(parsed):
                if isinstance(entry, dict):
                    return entry
    except json.JSONDecodeError:
        pass

    for line in reversed(text.splitlines()):
        candidate = line.strip()
        if not candidate or not candidate.startswith("{"):
            continue
        try:
            parsed = json.loads(candidate)
            if isinstance(parsed, dict):
                return parsed
        except json.JSONDecodeError:
            continue
    return None


def _first_present(mapping: dict[str, Any], *keys: str) -> Any:
    for key in keys:
        value = mapping.get(key)
        if value is not None:
            return value
    return None


def parse_usage(raw_output: str | dict[str, Any]) -> UsageMetrics:
    """Parse Claude Code, Cursor Agent, or flat JSON usage output."""
    if isinstance(raw_output, dict):
        payload: dict[str, Any] | None = raw_output
    else:
        payload = _extract_json_payload(raw_output)

    if not payload:
        return UsageMetrics()

    usage_block = payload.get("usage")
    source = usage_block if isinstance(usage_block, dict) else payload

    input_tokens = _to_int(_first_present(source, "input_tokens", "inputTokens"))
    cache_read = _to_int(
        _first_present(source, "cache_read_input_tokens", "cacheReadTokens")
    )
    cache_create = _to_int(
        _first_present(source, "cache_creation_input_tokens", "cacheWriteTokens")
    )
    output_tokens = _to_int(_first_present(source, "output_tokens", "outputTokens"))

    total_cost_usd = _to_float_or_none(
        _first_present(payload, "total_cost_usd", "cost_usd")
    )
    num_turns = _to_int(_first_present(payload, "num_turns", "numTurns", "turns"))
    raw_duration = _first_present(payload, "duration_ms", "durationMs")
    duration_ms = _to_int(raw_duration) if raw_duration is not None else None

    return UsageMetrics(
        input_tokens=input_tokens,
        cache_read_input_tokens=cache_read,
        cache_creation_input_tokens=cache_create,
        output_tokens=output_tokens,
        total_cost_usd=total_cost_usd,
        num_turns=num_turns,
        duration_ms=duration_ms,
    )


def resolve_tx_bin(explicit: str | None = None) -> str:
    """Locate the tx binary from explicit flag, Cargo target dirs, or PATH."""
    if explicit:
        path = Path(explicit).expanduser().resolve()
        if not path.is_file():
            raise FileNotFoundError(f"tx binary not found at: {path}")
        return str(path)

    candidates: list[Path] = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        ct_path = Path(cargo_target)
        candidates.extend([ct_path / "debug" / "tx", ct_path / "release" / "tx"])
    candidates.extend(
        [
            REPO_ROOT / "target" / "debug" / "tx",
            REPO_ROOT / "target" / "release" / "tx",
        ]
    )

    for candidate in candidates:
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate.resolve())

    on_path = shutil.which("tx")
    if on_path:
        return on_path

    raise FileNotFoundError(
        "tx binary not found. Build with `cargo build --workspace` or pass --tx-bin."
    )


def load_tasks(
    tasks_path: Path = DEFAULT_TASKS_PATH,
    task_filter: list[str] | None = None,
) -> list[dict[str, Any]]:
    """Load task definitions from tasks.json and optionally filter by ID."""
    tasks: list[dict[str, Any]] = json.loads(tasks_path.read_text(encoding="utf-8"))
    if not task_filter:
        return tasks

    wanted = {t.strip() for t in task_filter if t.strip()}
    known = {t["id"] for t in tasks}
    unknown = sorted(wanted - known)
    if unknown:
        raise ValueError(f"unknown task id(s): {', '.join(unknown)}")
    return [t for t in tasks if t["id"] in wanted]


def run_verify(verify_cmd: str | list[str], workdir: Path) -> tuple[bool, int, str]:
    """Run the deterministic verification command inside workdir."""
    if isinstance(verify_cmd, str):
        argv = shlex.split(verify_cmd)
    else:
        argv = list(verify_cmd)

    if argv and argv[0] in ("python", "python3"):
        argv[0] = sys.executable

    proc = subprocess.run(
        argv,
        cwd=workdir,
        capture_output=True,
        text=True,
        check=False,
    )
    output = (proc.stdout + proc.stderr).strip()
    return proc.returncode == 0, proc.returncode, output


def _build_arm_env(arm: str, workdir: Path, tx_bin: str) -> dict[str, str]:
    env = os.environ.copy()
    if arm == "native":
        env["TX_ENFORCE"] = "0"
        env.pop("TX_ROOT", None)
        env.pop("TX_AGENT", None)
    elif arm == "tx":
        env["TX_ENFORCE"] = "1"
        env["TX_ROOT"] = str(workdir)
        env["TX_AGENT"] = "bench-tx"
        tx_dir = str(Path(tx_bin).resolve().parent)
        existing_path = env.get("PATH", "")
        env["PATH"] = f"{tx_dir}{os.pathsep}{existing_path}" if existing_path else tx_dir
    else:
        raise ValueError(f"unknown arm: {arm}")
    return env


def _run_tx_cli(
    tx_bin: str,
    args: list[str],
    workdir: Path,
    env: dict[str, str],
    stdin_text: str | None = None,
) -> tuple[subprocess.CompletedProcess[str], int, int]:
    """Invoke the real tx binary and return (proc, stdout_bytes, sent_bytes)."""
    proc = subprocess.run(
        [tx_bin, *args],
        cwd=workdir,
        env=env,
        input=stdin_text,
        capture_output=True,
        text=True,
        check=False,
    )
    stdout_bytes = len(proc.stdout.encode("utf-8"))
    args_bytes = len(" ".join(["tx", *args]).encode("utf-8"))
    stdin_bytes = len(stdin_text.encode("utf-8")) if stdin_text else 0
    return proc, stdout_bytes, args_bytes + stdin_bytes


def _capture_tx_stats(
    tx_bin: str, workdir: Path, env: dict[str, str]
) -> dict[str, Any] | None:
    proc = subprocess.run(
        [tx_bin, "stats", "--json"],
        cwd=workdir,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return None
    try:
        parsed = json.loads(proc.stdout)
        return parsed if isinstance(parsed, dict) else None
    except json.JSONDecodeError:
        return None


def _shutdown_tx_daemon(tx_bin: str, workdir: Path, env: dict[str, str]) -> None:
    subprocess.run(
        [tx_bin, "shutdown"],
        cwd=workdir,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def _mock_native_single_fn_edit(workdir: Path) -> UsageMetrics:
    target = workdir / "pricing.py"
    raw = target.read_text(encoding="utf-8")
    bytes_read = len(raw.encode("utf-8"))

    old_fn = "\n".join(
        [
            "def calculate_order_total(items: list[LineItem], tax_rate: float = 0.0, discount_pct: float = 0.0) -> float:",
            '    """Return the final order total for a list of line items."""',
            "    subtotal = sum(item.unit_price * item.quantity for item in items)",
            "    taxed = subtotal * (1.0 + tax_rate)",
            "    discounted = taxed * (1.0 - discount_pct / 100.0)",
            "    return discounted",
        ]
    )
    new_fn = "\n".join(
        [
            "def calculate_order_total(items: list[LineItem], tax_rate: float = 0.0, discount_pct: float = 0.0) -> float:",
            '    """Return the final order total for a list of line items."""',
            "    subtotal = sum(item.unit_price * item.quantity for item in items)",
            "    clamped_discount = min(max(discount_pct, 0.0), 100.0)",
            "    discounted = subtotal * (1.0 - clamped_discount / 100.0)",
            "    total = discounted * (1.0 + tax_rate)",
            "    return round(total, 2)",
        ]
    )
    if old_fn not in raw:
        raise RuntimeError("expected calculate_order_total body not found in pricing.py")
    updated = raw.replace(old_fn, new_fn, 1)
    target.write_text(updated, encoding="utf-8")
    bytes_written = len(old_fn.encode("utf-8")) + len(new_fn.encode("utf-8"))
    return UsageMetrics(
        input_tokens=bytes_read // 4,
        output_tokens=bytes_written // 4,
        num_turns=2,
    )


def _mock_native_multi_file_rename(workdir: Path) -> UsageMetrics:
    bytes_read = 0
    bytes_written = 0
    turns = 0
    for name in ("normalize.py", "catalog.py", "routes.py"):
        path = workdir / name
        raw = path.read_text(encoding="utf-8")
        bytes_read += len(raw.encode("utf-8"))
        turns += 1
        updated = raw.replace("normalize_slug", "canonicalize_slug")
        path.write_text(updated, encoding="utf-8")
        bytes_written += len(updated.encode("utf-8"))
        turns += 1
    return UsageMetrics(
        input_tokens=bytes_read // 4,
        output_tokens=bytes_written // 4,
        num_turns=turns,
    )


def _mock_native_block_move(workdir: Path) -> UsageMetrics:
    pipeline_path = workdir / "pipeline.py"
    parsers_path = workdir / "parsers.py"

    pipeline_raw = pipeline_path.read_text(encoding="utf-8")
    parsers_raw = parsers_path.read_text(encoding="utf-8")
    bytes_read = len(pipeline_raw.encode("utf-8")) + len(parsers_raw.encode("utf-8"))

    fn_block = "\n".join(
        [
            "def parse_kv_pairs(raw: str) -> dict[str, str]:",
            '    """Parse semicolon-delimited key=value pairs into a dictionary."""',
            "    result: dict[str, str] = {}",
            "    for chunk in raw.split(';'):",
            "        part = chunk.strip()",
            "        if not part or '=' not in part:",
            "            continue",
            "        key, value = part.split('=', 1)",
            "        result[key.strip()] = value.strip()",
            "    return result",
            "",
            "",
        ]
    )
    if fn_block not in pipeline_raw:
        raise RuntimeError("expected parse_kv_pairs block not found in pipeline.py")

    updated_pipeline = pipeline_raw.replace(fn_block, "", 1).replace(
        "from parsers import parse_bool, parse_csv_line",
        "from parsers import parse_bool, parse_csv_line, parse_kv_pairs",
        1,
    )
    updated_parsers = parsers_raw.rstrip("\n") + "\n\n\n" + fn_block.rstrip("\n") + "\n"

    pipeline_path.write_text(updated_pipeline, encoding="utf-8")
    parsers_path.write_text(updated_parsers, encoding="utf-8")

    bytes_written = len(updated_pipeline.encode("utf-8")) + len(
        updated_parsers.encode("utf-8")
    )
    return UsageMetrics(
        input_tokens=bytes_read // 4,
        output_tokens=bytes_written // 4,
        num_turns=4,
    )


def _parse_find_hits(stdout: str) -> list[tuple[str, int, int, str]]:
    """Parse grouped `tx find` output into (path, version, line, text) hits."""
    hits: list[tuple[str, int, int, str]] = []
    path: str | None = None
    version = 0
    for line in stdout.splitlines():
        hit = FIND_HIT_RE.match(line)
        if hit:
            if path is not None:
                hits.append((path, version, int(hit.group(1)), hit.group(2)))
            continue
        header = FIND_HEADER_RE.match(line)
        if header:
            path = header.group(1)
            version = int(header.group(2))
    return hits


def _parse_peek_output(stdout: str) -> tuple[str, int, int, int, int, list[tuple[int, str]]]:
    lines = stdout.splitlines()
    if not lines:
        raise RuntimeError("empty tx peek output")
    header = PEEK_HEADER_RE.match(lines[0].strip())
    if not header:
        raise RuntimeError(f"unexpected tx peek header: {lines[0]!r}")
    path = header.group(1)
    version = int(header.group(2))
    start_line = int(header.group(3))
    end_line = int(header.group(4))
    total_lines = int(header.group(6))
    content_lines: list[tuple[int, str]] = []
    for raw_line in lines[1:]:
        line_match = PEEK_LINE_RE.match(raw_line)
        if line_match:
            content_lines.append((int(line_match.group(1)), line_match.group(2)))
    return path, version, start_line, end_line, total_lines, content_lines


def _must_tx(
    tx_bin: str,
    args: list[str],
    workdir: Path,
    env: dict[str, str],
    counters: list[int],
    stdin_text: str | None = None,
) -> str:
    proc, out_b, in_b = _run_tx_cli(tx_bin, args, workdir, env, stdin_text=stdin_text)
    counters[0] += out_b
    counters[1] += in_b
    counters[2] += 1
    if proc.returncode != 0:
        raise RuntimeError(
            f"tx {' '.join(args)} failed (exit {proc.returncode}): "
            f"{proc.stdout}{proc.stderr}"
        )
    return proc.stdout


def _mock_tx_single_fn_edit(
    tx_bin: str, workdir: Path, env: dict[str, str]
) -> UsageMetrics:
    # counters = [stdout_bytes, sent_bytes, turns]
    counters = [0, 0, 0]
    find_out = _must_tx(
        tx_bin, ["find", "def calculate_order_total"], workdir, env, counters
    )
    hits = [h for h in _parse_find_hits(find_out) if h[0] == "pricing.py"]
    if not hits:
        raise RuntimeError(f"could not locate calculate_order_total in: {find_out}")
    path, _, line_no, _ = hits[0]

    peek_out = _must_tx(
        tx_bin, ["peek", path, "--block", f"indent:{line_no}"], workdir, env, counters
    )
    _, version, _, _, _, _ = _parse_peek_output(peek_out)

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
    _must_tx(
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
    _must_tx(tx_bin, ["commit"], workdir, env, counters)
    return UsageMetrics(
        input_tokens=counters[0] // 4,
        output_tokens=counters[1] // 4,
        num_turns=counters[2],
    )


def _mock_tx_multi_file_rename(
    tx_bin: str, workdir: Path, env: dict[str, str]
) -> UsageMetrics:
    counters = [0, 0, 0]
    find_out = _must_tx(tx_bin, ["find", "normalize_slug"], workdir, env, counters)
    by_file: dict[str, list[int]] = {}
    for path, _, line_no, _ in _parse_find_hits(find_out):
        if path.startswith("tests/"):
            continue
        by_file.setdefault(path, []).append(line_no)

    for path in sorted(by_file):
        hit_lines = sorted(set(by_file[path]))
        span_start = hit_lines[0]
        span_end = hit_lines[-1]
        peek_out = _must_tx(
            tx_bin, ["peek", path, f"{span_start}..{span_end}"], workdir, env, counters
        )
        _, version, start_l, end_l, _, content_lines = _parse_peek_output(peek_out)
        new_body = (
            "\n".join(
                text.replace("normalize_slug", "canonicalize_slug")
                for _, text in content_lines
            )
            + "\n"
        )
        _must_tx(
            tx_bin,
            ["replace", f"{path}@v{version}", f"{start_l}..{end_l}"],
            workdir,
            env,
            counters,
            stdin_text=new_body,
        )

    _must_tx(tx_bin, ["commit"], workdir, env, counters)
    return UsageMetrics(
        input_tokens=counters[0] // 4,
        output_tokens=counters[1] // 4,
        num_turns=counters[2],
    )


def _mock_tx_block_move(
    tx_bin: str, workdir: Path, env: dict[str, str]
) -> UsageMetrics:
    counters = [0, 0, 0]
    find_fn = _must_tx(tx_bin, ["find", "def parse_kv_pairs"], workdir, env, counters)
    fn_hits = [h for h in _parse_find_hits(find_fn) if h[0] == "pipeline.py"]
    if not fn_hits:
        raise RuntimeError(f"could not locate parse_kv_pairs in: {find_fn}")
    fn_line = fn_hits[0][2]

    peek_fn = _must_tx(
        tx_bin,
        ["peek", "pipeline.py", "--block", f"indent:{fn_line}"],
        workdir,
        env,
        counters,
    )
    _, pipe_ver, _, _, _, _ = _parse_peek_output(peek_fn)

    peek_import = _must_tx(
        tx_bin, ["peek", "pipeline.py", "1..8"], workdir, env, counters
    )
    _, _, _, _, _, import_lines = _parse_peek_output(peek_import)
    import_line = next(
        ln for ln, text in import_lines if text.startswith("from parsers import ")
    )

    peek_parsers = _must_tx(
        tx_bin, ["peek", "parsers.py", "1..5"], workdir, env, counters
    )
    _, parsers_ver, _, _, parsers_total_lines, _ = _parse_peek_output(peek_parsers)

    _must_tx(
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
    peek_import_after = _must_tx(
        tx_bin,
        ["peek", "pipeline.py", f"{import_line}..{import_line}"],
        workdir,
        env,
        counters,
    )
    _, pipe_ver2, _, _, _, _ = _parse_peek_output(peek_import_after)
    _must_tx(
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
    _must_tx(tx_bin, ["commit"], workdir, env, counters)
    return UsageMetrics(
        input_tokens=counters[0] // 4,
        output_tokens=counters[1] // 4,
        num_turns=counters[2],
    )


def _run_mock_arm(
    task_id: str,
    arm: str,
    workdir: Path,
    tx_bin: str,
    env: dict[str, str],
) -> UsageMetrics:
    if arm == "native":
        handlers = {
            "single_fn_edit": _mock_native_single_fn_edit,
            "multi_file_rename": _mock_native_multi_file_rename,
            "block_move": _mock_native_block_move,
        }
        if task_id not in handlers:
            raise ValueError(f"mock native runner does not support task: {task_id}")
        return handlers[task_id](workdir)

    handlers_tx = {
        "single_fn_edit": _mock_tx_single_fn_edit,
        "multi_file_rename": _mock_tx_multi_file_rename,
        "block_move": _mock_tx_block_move,
    }
    if task_id not in handlers_tx:
        raise ValueError(f"mock tx runner does not support task: {task_id}")
    return handlers_tx[task_id](tx_bin, workdir, env)


def _run_claude_arm(
    prompt: str, workdir: Path, env: dict[str, str]
) -> UsageMetrics:
    cmd = [
        "claude",
        "-p",
        prompt,
        "--output-format",
        "json",
        "--permission-mode",
        "bypassPermissions",
    ]
    proc = subprocess.run(
        cmd,
        cwd=workdir,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0 and not proc.stdout.strip():
        raise RuntimeError(
            f"claude runner failed (exit {proc.returncode}): {proc.stderr.strip()}"
        )
    return parse_usage(proc.stdout)


def _resolve_agent_cmd() -> list[str]:
    """Locate the Cursor Agent CLI (`agent`, `cursor-agent`, or `cursor agent`)."""
    for name in ("agent", "cursor-agent"):
        found = shutil.which(name)
        if found:
            return [found]
    cursor_bin = shutil.which("cursor")
    if cursor_bin:
        return [cursor_bin, "agent"]
    raise FileNotFoundError(
        "Cursor agent CLI not found (`agent`, `cursor-agent`, or `cursor` not on PATH)."
    )


def _run_agent_arm(
    prompt: str, workdir: Path, env: dict[str, str]
) -> UsageMetrics:
    cmd = [
        *_resolve_agent_cmd(),
        "-p",
        "--output-format",
        "json",
        "--force",
        "--trust",
        "--workspace",
        str(workdir),
        prompt,
    ]
    proc = subprocess.run(
        cmd,
        cwd=workdir,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0 and not proc.stdout.strip():
        raise RuntimeError(
            f"agent runner failed (exit {proc.returncode}): {proc.stderr.strip()}"
        )
    return parse_usage(proc.stdout)


def _run_cmd_arm(
    template: str, prompt: str, workdir: Path, env: dict[str, str]
) -> UsageMetrics:
    rendered = template.format(
        prompt=shlex.quote(prompt),
        cwd=shlex.quote(str(workdir)),
    )
    proc = subprocess.run(
        rendered,
        shell=True,
        cwd=workdir,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0 and not proc.stdout.strip():
        raise RuntimeError(
            f"cmd runner failed (exit {proc.returncode}): {proc.stderr.strip()}"
        )
    return parse_usage(proc.stdout)


def run_arm(
    task: dict[str, Any],
    arm: str,
    runner: str,
    tx_bin: str,
    runner_cmd: str | None = None,
) -> ArmResult:
    """Execute one arm (native or tx) for a single task inside a fresh tempdir."""
    with tempfile.TemporaryDirectory(prefix=f"tx-bench-{task['id']}-{arm}-") as tmp:
        workdir = Path(tmp).resolve()
        materialize_fixture(task["fixture"], workdir)
        env = _build_arm_env(arm, workdir, tx_bin)
        if arm == "tx":
            install_tx_arm_config(runner, workdir, tx_bin)

        started = time.perf_counter()
        usage = UsageMetrics()
        tx_stats: dict[str, Any] | None = None
        error: str | None = None
        tx_daemon_seen = False

        try:
            if runner == "mock":
                usage = _run_mock_arm(task["id"], arm, workdir, tx_bin, env)
            elif runner == "claude":
                usage = _run_claude_arm(task["prompt"], workdir, env)
            elif runner in ("agent", "cursor"):
                usage = _run_agent_arm(task["prompt"], workdir, env)
            elif runner == "cmd":
                if not runner_cmd:
                    raise ValueError("--runner-cmd is required when --runner cmd")
                usage = _run_cmd_arm(runner_cmd, task["prompt"], workdir, env)
            else:
                raise ValueError(f"unsupported runner: {runner}")

            # Check before `tx stats`, which would spawn a daemon itself.
            tx_daemon_seen = tx_socket_path(workdir).exists()
            if arm == "tx":
                tx_stats = _capture_tx_stats(tx_bin, workdir, env)
        except Exception as exc:  # noqa: BLE001
            error = str(exc)
        finally:
            if arm == "tx" or tx_daemon_seen:
                _shutdown_tx_daemon(tx_bin, workdir, env)

        wall_ms = int((time.perf_counter() - started) * 1000)
        passed, exit_code, verify_output = run_verify(task["verify_cmd"], workdir)
        if error is not None:
            passed = False

        return ArmResult(
            arm=arm,
            usage=usage,
            wall_ms=wall_ms,
            passed=passed,
            verify_exit_code=exit_code,
            verify_output=verify_output,
            tx_stats=tx_stats,
            workdir=str(workdir),
            error=error,
            tx_daemon_seen=tx_daemon_seen,
        )


def compute_totals(comparisons: list[TaskComparison]) -> dict[str, Any]:
    native_in = sum(c.native.usage.total_input_tokens for c in comparisons)
    native_out = sum(c.native.usage.output_tokens for c in comparisons)
    native_total = sum(c.native.usage.total_tokens for c in comparisons)
    native_turns = sum(c.native.usage.num_turns for c in comparisons)
    native_wall_ms = sum(c.native.wall_ms for c in comparisons)
    native_passed = sum(1 for c in comparisons if c.native.passed)

    tx_in = sum(c.tx.usage.total_input_tokens for c in comparisons)
    tx_out = sum(c.tx.usage.output_tokens for c in comparisons)
    tx_total = sum(c.tx.usage.total_tokens for c in comparisons)
    tx_turns = sum(c.tx.usage.num_turns for c in comparisons)
    tx_wall_ms = sum(c.tx.wall_ms for c in comparisons)
    tx_passed = sum(1 for c in comparisons if c.tx.passed)
    tx_stats_est_saved = sum(c.tx.tx_est_tokens_saved for c in comparisons)
    contaminated = sum(1 for c in comparisons if c.native.contaminated)

    return {
        "task_count": len(comparisons),
        "contaminated": contaminated,
        "native_input_tokens": native_in,
        "native_output_tokens": native_out,
        "native_total_tokens": native_total,
        "native_turns": native_turns,
        "native_wall_ms": native_wall_ms,
        "native_passed": native_passed,
        "tx_input_tokens": tx_in,
        "tx_output_tokens": tx_out,
        "tx_total_tokens": tx_total,
        "tx_turns": tx_turns,
        "tx_wall_ms": tx_wall_ms,
        "tx_passed": tx_passed,
        "tokens_saved": native_total - tx_total,
        "pct_saved": round(pct_saved(native_total, tx_total), 2),
        "tx_stats_est_saved": tx_stats_est_saved,
    }


def format_markdown_report(comparisons: list[TaskComparison]) -> str:
    """Format a concise Markdown comparison table across tasks and totals."""
    header = (
        "| Task | Native In / Out / Total | TX In / Out / Total | % Saved "
        "| Turns (N/T) | Wall ms (N/T) | Pass (N/T) | `tx stats` Est. Saved |"
    )
    sep = (
        "| --- | ---: | ---: | ---: | ---: | ---: | :---: | ---: |"
    )
    rows = [header, sep]

    for comp in comparisons:
        n = comp.native
        t = comp.tx
        n_pass = "PASS" if n.passed else "FAIL"
        if n.contaminated:
            n_pass = "CONTAMINATED"
        t_pass = "PASS" if t.passed else "FAIL"
        rows.append(
            f"| `{comp.task_id}` "
            f"| {n.usage.total_input_tokens} / {n.usage.output_tokens} / {n.usage.total_tokens} "
            f"| {t.usage.total_input_tokens} / {t.usage.output_tokens} / {t.usage.total_tokens} "
            f"| {comp.pct_saved:+.1f}% "
            f"| {n.usage.num_turns} / {t.usage.num_turns} "
            f"| {n.wall_ms} / {t.wall_ms} "
            f"| {n_pass} / {t_pass} "
            f"| {t.tx_est_tokens_saved} |"
        )

    tot = compute_totals(comparisons)
    rows.append(
        f"| **TOTAL** "
        f"| {tot['native_input_tokens']} / {tot['native_output_tokens']} / {tot['native_total_tokens']} "
        f"| {tot['tx_input_tokens']} / {tot['tx_output_tokens']} / {tot['tx_total_tokens']} "
        f"| {tot['pct_saved']:+.1f}% "
        f"| {tot['native_turns']} / {tot['tx_turns']} "
        f"| {tot['native_wall_ms']} / {tot['tx_wall_ms']} "
        f"| {tot['native_passed']}/{tot['task_count']} / {tot['tx_passed']}/{tot['task_count']} "
        f"| {tot['tx_stats_est_saved']} |"
    )
    if tot["contaminated"]:
        rows.append("")
        rows.append(
            f"WARNING: {tot['contaminated']} native arm(s) used tx. "
            "Remove tx from user-level skills (~/.cursor/skills, ~/.claude/skills) "
            "and rerun."
        )
    return "\n".join(rows)


def run_benchmark(
    runner: str = "claude",
    runner_cmd: str | None = None,
    tx_bin: str | None = None,
    task_filter: list[str] | None = None,
    tasks_path: Path = DEFAULT_TASKS_PATH,
) -> BenchmarkReport:
    """Run all selected tasks across both native and tx arms."""
    resolved_tx = resolve_tx_bin(tx_bin)
    tasks = load_tasks(tasks_path=tasks_path, task_filter=task_filter)
    comparisons: list[TaskComparison] = []

    for task in tasks:
        native_res = run_arm(
            task=task,
            arm="native",
            runner=runner,
            tx_bin=resolved_tx,
            runner_cmd=runner_cmd,
        )
        tx_res = run_arm(
            task=task,
            arm="tx",
            runner=runner,
            tx_bin=resolved_tx,
            runner_cmd=runner_cmd,
        )
        comparisons.append(
            TaskComparison(
                task_id=task["id"],
                description=task.get("description", ""),
                native=native_res,
                tx=tx_res,
            )
        )

    return BenchmarkReport(runner=runner, tx_bin=resolved_tx, tasks=comparisons)


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Run A/B token-savings benchmarks comparing native edits vs tx."
    )
    parser.add_argument(
        "--runner",
        choices=("claude", "agent", "cursor", "cmd", "mock"),
        default="claude",
        help="Execution runner (default: claude; 'cursor' aliases 'agent')",
    )
    parser.add_argument(
        "--runner-cmd",
        default=None,
        help="Shell command template for --runner cmd (supports {prompt} and {cwd})",
    )
    parser.add_argument(
        "--tx-bin",
        default=None,
        help="Path to tx binary (defaults to Cargo target/debug/tx, target/release/tx, or PATH)",
    )
    parser.add_argument(
        "--tasks",
        default=None,
        help="Comma-separated list of task IDs to run",
    )
    parser.add_argument(
        "--out",
        default=None,
        help="Optional path to write full JSON benchmark report",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if args.runner == "cmd" and not args.runner_cmd:
        parser.error("--runner-cmd is required when --runner cmd")

    task_filter = args.tasks.split(",") if args.tasks else None
    report = run_benchmark(
        runner=args.runner,
        runner_cmd=args.runner_cmd,
        tx_bin=args.tx_bin,
        task_filter=task_filter,
    )

    print(f"runner: {report.runner}")
    print(f"tx_bin: {report.tx_bin}")
    print()
    print(format_markdown_report(report.tasks))

    if args.out:
        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(
            json.dumps(report.to_dict(), indent=2) + "\n", encoding="utf-8"
        )

    clean = all(
        c.native.passed and c.tx.passed and not c.native.contaminated
        for c in report.tasks
    )
    return 0 if clean else 1


if __name__ == "__main__":
    raise SystemExit(main())
