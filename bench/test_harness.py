#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Unit and end-to-end tests for the tx A/B benchmark harness."""

from __future__ import annotations

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import fixtures  # noqa: E402
import run_ab  # noqa: E402


def _expected_socket_path(workdir: str) -> Path:
    digest = hashlib.sha256(workdir.encode("utf-8")).hexdigest()[:16]
    home = os.environ.get("HOME")
    base_dir = Path(home) / ".cache" / "tx" if home else Path(tempfile.gettempdir()) / "tx"
    return base_dir / f"{digest}.sock"


class ParseUsageTests(unittest.TestCase):
    def test_parses_claude_code_json_shape(self) -> None:
        raw = json.dumps(
            {
                "type": "result",
                "subtype": "success",
                "duration_ms": 4321,
                "num_turns": 6,
                "total_cost_usd": 0.0425,
                "usage": {
                    "input_tokens": 1200,
                    "cache_read_input_tokens": 3400,
                    "cache_creation_input_tokens": 600,
                    "output_tokens": 450,
                },
            }
        )
        metrics = run_ab.parse_usage(raw)
        self.assertEqual(metrics.input_tokens, 1200)
        self.assertEqual(metrics.cache_read_input_tokens, 3400)
        self.assertEqual(metrics.cache_creation_input_tokens, 600)
        self.assertEqual(metrics.total_input_tokens, 5200)
        self.assertEqual(metrics.output_tokens, 450)
        self.assertEqual(metrics.total_tokens, 5650)
        self.assertAlmostEqual(metrics.total_cost_usd or 0.0, 0.0425)
        self.assertEqual(metrics.num_turns, 6)
        self.assertEqual(metrics.duration_ms, 4321)

    def test_parses_flat_json_fallback(self) -> None:
        raw = json.dumps(
            {
                "input_tokens": 800,
                "output_tokens": 200,
                "turns": 3,
                "cost_usd": 0.01,
                "duration_ms": 950,
            }
        )
        metrics = run_ab.parse_usage(raw)
        self.assertEqual(metrics.input_tokens, 800)
        self.assertEqual(metrics.total_input_tokens, 800)
        self.assertEqual(metrics.output_tokens, 200)
        self.assertEqual(metrics.total_tokens, 1000)
        self.assertEqual(metrics.num_turns, 3)
        self.assertAlmostEqual(metrics.total_cost_usd or 0.0, 0.01)
        self.assertEqual(metrics.duration_ms, 950)

    def test_parses_last_json_line_with_noisy_prefix(self) -> None:
        raw = "starting runner...\n" + json.dumps({"input_tokens": 100, "output_tokens": 50})
        metrics = run_ab.parse_usage(raw)
        self.assertEqual(metrics.total_tokens, 150)

    def test_handles_empty_or_invalid_output(self) -> None:
        self.assertEqual(run_ab.parse_usage(""), run_ab.UsageMetrics())
        self.assertEqual(run_ab.parse_usage("not json"), run_ab.UsageMetrics())


class MathAndFormattingTests(unittest.TestCase):
    def test_pct_saved_math(self) -> None:
        self.assertAlmostEqual(run_ab.pct_saved(1000, 250), 75.0)
        self.assertAlmostEqual(run_ab.pct_saved(1000, 1000), 0.0)
        self.assertAlmostEqual(run_ab.pct_saved(1000, 1200), -20.0)
        self.assertAlmostEqual(run_ab.pct_saved(0, 100), 0.0)

    def test_markdown_report_contains_tasks_and_totals(self) -> None:
        comp = run_ab.TaskComparison(
            task_id="demo_task",
            description="Demo",
            native=run_ab.ArmResult(
                arm="native",
                usage=run_ab.UsageMetrics(input_tokens=2000, output_tokens=500, num_turns=4),
                wall_ms=120,
                passed=True,
                verify_exit_code=0,
            ),
            tx=run_ab.ArmResult(
                arm="tx",
                usage=run_ab.UsageMetrics(input_tokens=400, output_tokens=100, num_turns=3),
                wall_ms=80,
                passed=True,
                verify_exit_code=0,
                tx_stats={"est_total_tokens_saved": 1800},
            ),
        )
        table = run_ab.format_markdown_report([comp])
        self.assertIn("| Task |", table)
        self.assertIn("`demo_task`", table)
        self.assertIn("+80.0%", table)
        self.assertIn("PASS / PASS", table)
        self.assertIn("| **TOTAL** |", table)
        self.assertIn("| 1800 |", table)


class FixtureSizeTests(unittest.TestCase):
    def test_fixtures_have_meaningful_file_sizes(self) -> None:
        for name, expected_large_file in (
            ("single_fn_edit", "pricing.py"),
            ("multi_file_rename", "normalize.py"),
            ("block_move", "pipeline.py"),
        ):
            files = fixtures.FIXTURE_BUILDERS[name]()
            line_count = len(files[expected_large_file].splitlines())
            self.assertGreaterEqual(
                line_count,
                250,
                f"{name}/{expected_large_file} should be >=250 lines, got {line_count}",
            )
            self.assertLessEqual(
                line_count,
                360,
                f"{name}/{expected_large_file} should be <=360 lines, got {line_count}",
            )


class EndToEndMockBenchmarkTests(unittest.TestCase):
    def test_mock_runner_end_to_end_against_real_tx_binary(self) -> None:
        tx_bin = run_ab.resolve_tx_bin()
        report = run_ab.run_benchmark(runner="mock", tx_bin=tx_bin)

        self.assertEqual(len(report.tasks), 3)
        task_ids = [t.task_id for t in report.tasks]
        self.assertEqual(
            task_ids,
            ["single_fn_edit", "multi_file_rename", "block_move"],
        )

        for comp in report.tasks:
            self.assertTrue(
                comp.native.passed,
                f"{comp.task_id} native arm failed: {comp.native.error or comp.native.verify_output}",
            )
            self.assertTrue(
                comp.tx.passed,
                f"{comp.task_id} tx arm failed: {comp.tx.error or comp.tx.verify_output}",
            )
            self.assertIsNotNone(comp.tx.tx_stats, f"{comp.task_id} missing tx stats")
            self.assertGreater(
                comp.tx.tx_est_tokens_saved,
                0,
                f"{comp.task_id} expected > 0 tx stats estimated tokens saved",
            )
            self.assertLess(
                comp.tx.usage.total_tokens,
                comp.native.usage.total_tokens,
                f"{comp.task_id} expected tx arm to use fewer total tokens than native",
            )
            sock_path = _expected_socket_path(comp.tx.workdir)
            self.assertFalse(
                sock_path.exists(),
                f"stray tx daemon socket remained at {sock_path}",
            )

        totals = run_ab.compute_totals(report.tasks)
        self.assertGreater(totals["pct_saved"], 0.0)
        self.assertGreater(totals["tx_stats_est_saved"], 0)

    def test_cli_out_and_task_filter(self) -> None:
        with tempfile.TemporaryDirectory(prefix="tx-bench-out-") as tmp:
            out_file = Path(tmp) / "report.json"
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                exit_code = run_ab.main(
                    ["--runner", "mock", "--tasks", "single_fn_edit", "--out", str(out_file)]
                )
            self.assertEqual(exit_code, 0)
            self.assertIn("| `single_fn_edit` |", buf.getvalue())
            self.assertTrue(out_file.is_file())
            payload = json.loads(out_file.read_text(encoding="utf-8"))
            self.assertEqual(payload["runner"], "mock")
            self.assertEqual(len(payload["tasks"]), 1)
            self.assertEqual(payload["tasks"][0]["task_id"], "single_fn_edit")
            self.assertTrue(payload["tasks"][0]["tx"]["passed"])


if __name__ == "__main__":
    unittest.main()
