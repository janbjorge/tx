#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Unit and end-to-end tests for the tx A/B benchmark harness."""

from __future__ import annotations

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

# Point TX_BIN at a tx binary to test against it; default is the newest build.
TX_BIN = os.environ.get("TX_BIN")

import fixtures  # noqa: E402
import run_ab  # noqa: E402
import strict_yaml  # noqa: E402


class TxArmConfigTests(unittest.TestCase):
    def test_cursor_runner_writes_project_hook_and_skill(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            workdir = Path(tmp)
            run_ab.install_tx_arm_config("cursor", workdir, "/opt/bin/tx")
            hooks = json.loads((workdir / ".cursor" / "hooks.json").read_text())
            entry = hooks["hooks"]["preToolUse"][0]
            self.assertEqual(entry["matcher"], "Write|StrReplace|Edit")
            self.assertEqual(entry["command"], "/opt/bin/tx hook --enforce")
            self.assertTrue((workdir / ".cursor" / "skills" / "tx" / "SKILL.md").is_file())
            self.assertFalse((workdir / ".claude").exists())

    def test_claude_runner_writes_settings_hook_and_skill(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            workdir = Path(tmp)
            run_ab.install_tx_arm_config("claude", workdir, "/opt/bin/tx")
            settings = json.loads((workdir / ".claude" / "settings.json").read_text())
            entry = settings["hooks"]["PreToolUse"][0]
            self.assertEqual(entry["matcher"], "Edit|Write|MultiEdit|NotebookEdit")
            self.assertEqual(entry["hooks"][0]["command"], "/opt/bin/tx hook --enforce")
            self.assertTrue((workdir / ".claude" / "skills" / "tx" / "SKILL.md").is_file())
            self.assertFalse((workdir / ".cursor").exists())

    def test_mock_runner_writes_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            workdir = Path(tmp)
            run_ab.install_tx_arm_config("mock", workdir, "/opt/bin/tx")
            self.assertEqual(list(workdir.iterdir()), [])


class ContaminationTests(unittest.TestCase):
    def _arm(self, arm: str, seen: bool) -> run_ab.ArmResult:
        return run_ab.ArmResult(
            arm=arm,
            usage=run_ab.UsageMetrics(input_tokens=100, output_tokens=10),
            wall_ms=1,
            passed=True,
            verify_exit_code=0,
            tx_seen=seen,
        )

    def test_only_native_arm_can_be_contaminated(self) -> None:
        self.assertTrue(self._arm("native", True).contaminated)
        self.assertFalse(self._arm("native", False).contaminated)
        self.assertFalse(self._arm("tx", True).contaminated)

    def test_report_flags_contaminated_native_arm(self) -> None:
        comp = run_ab.TaskComparison(
            task_id="demo",
            description="",
            native=self._arm("native", True),
            tx=self._arm("tx", True),
        )
        table = run_ab.format_markdown_report([comp])
        self.assertIn("CONTAMINATED / PASS", table)
        self.assertIn("WARNING: 1 native arm(s) used tx", table)
        self.assertEqual(run_ab.compute_totals([comp])["contaminated"], 1)

    def test_clean_report_has_no_warning(self) -> None:
        comp = run_ab.TaskComparison(
            task_id="demo",
            description="",
            native=self._arm("native", False),
            tx=self._arm("tx", True),
        )
        table = run_ab.format_markdown_report([comp])
        self.assertNotIn("CONTAMINATED", table)
        self.assertNotIn("WARNING", table)

    def test_run_arm_marks_native_contaminated_when_a_tx_folder_appears(self) -> None:
        task = {
            "id": "single_fn_edit",
            "fixture": "single_fn_edit",
            "prompt": "fix bug",
            "verify_cmd": "python -c 'pass'",
        }
        usage = run_ab.UsageMetrics(input_tokens=1, output_tokens=1)

        def agent_runs_tx_init(_prompt, workdir, _env, _timeout):
            (workdir / ".tx").mkdir()
            return usage

        with mock.patch.object(run_ab, "_run_agent_arm", side_effect=agent_runs_tx_init):
            result = run_ab.run_arm(
                task=task, arm="native", runner="cursor", tx_bin="/usr/bin/true"
            )
        self.assertTrue(result.contaminated)

    def test_main_exit_code_is_1_when_contaminated(self) -> None:
        contaminated = run_ab.TaskComparison(
            task_id="single_fn_edit",
            description="",
            native=self._arm("native", True),
            tx=self._arm("tx", True),
        )
        report = run_ab.BenchmarkReport(runner="mock", tx_bin="/x/tx", tasks=[contaminated])
        buf = io.StringIO()
        with (
            mock.patch.object(run_ab, "run_benchmark", return_value=report),
            contextlib.redirect_stdout(buf),
        ):
            exit_code = run_ab.main(["--runner", "mock"])
        self.assertEqual(exit_code, 1)
        self.assertIn("tx_bin: /x/tx", buf.getvalue())


class CrashedArmTests(unittest.TestCase):
    def _comp(self, task_id: str, native_tokens: int, tx_tokens: int, tx_ok: bool = True):
        def arm(name: str, tokens: int, ok: bool) -> run_ab.ArmResult:
            return run_ab.ArmResult(
                arm=name,
                usage=run_ab.UsageMetrics(input_tokens=tokens),
                wall_ms=1,
                passed=ok,
                verify_exit_code=0 if ok else 1,
                error=None if ok else "crash",
            )

        return run_ab.TaskComparison(
            task_id, "", arm("native", native_tokens, True), arm("tx", tx_tokens, tx_ok)
        )

    def test_crashed_arm_is_left_out_of_savings(self) -> None:
        good = self._comp("good", 1000, 500)
        crashed = self._comp("crashed", 1000, 0, tx_ok=False)
        totals = run_ab.compute_totals([good, crashed])
        self.assertEqual(totals["native_total_tokens"], 1000)
        self.assertEqual(totals["tx_total_tokens"], 500)
        self.assertEqual(totals["pct_saved"], 50.0)
        self.assertEqual(totals["left_out"], 1)
        self.assertEqual(good.pct_saved, 50.0)
        self.assertIsNone(crashed.pct_saved)
        table = run_ab.format_markdown_report([good, crashed])
        self.assertIn("n/a", table)
        self.assertIn("1 task(s) left out", table)


class RunLimitTests(unittest.TestCase):
    TASK = {
        "id": "single_fn_edit",
        "fixture": "single_fn_edit",
        "prompt": "fix bug",
        "verify_cmd": "python -c 'pass'",
    }

    def test_timeout_is_a_failed_arm_not_a_crash(self) -> None:
        result = run_ab.run_arm(
            task=self.TASK,
            arm="native",
            runner="cmd",
            tx_bin="/usr/bin/true",
            runner_cmd="sleep 30",
            timeout_s=1,
        )
        self.assertFalse(result.passed)
        self.assertIn("timed out", result.error or "")

    def test_claude_arm_passes_budget_and_timeout(self) -> None:
        fake_proc = subprocess.CompletedProcess(
            args=["claude"], returncode=0, stdout="{}", stderr=""
        )
        with mock.patch("subprocess.run", return_value=fake_proc) as mock_run:
            run_ab._run_claude_arm("fix bug", Path("/tmp/demo-work"), {}, 5, 0.5)
        cmd = mock_run.call_args.args[0]
        self.assertEqual(cmd[cmd.index("--max-budget-usd") + 1], "0.5")
        self.assertEqual(mock_run.call_args.kwargs["timeout"], 5)

    def test_out_file_holds_finished_tasks_when_the_run_dies(self) -> None:
        def arm(name: str) -> run_ab.ArmResult:
            return run_ab.ArmResult(
                arm=name,
                usage=run_ab.UsageMetrics(input_tokens=1),
                wall_ms=1,
                passed=True,
                verify_exit_code=0,
            )

        results = iter([arm("native"), arm("tx")])

        def run_arm_then_die(**_kwargs):
            for result in results:
                return result
            raise KeyboardInterrupt

        with tempfile.TemporaryDirectory() as tmp:
            out_file = Path(tmp) / "report.yml"
            with (
                mock.patch.object(run_ab, "resolve_tx_bin", return_value="/x/tx"),
                mock.patch.object(run_ab, "run_arm", side_effect=run_arm_then_die),
                contextlib.redirect_stdout(io.StringIO()),
                self.assertRaises(KeyboardInterrupt),
            ):
                run_ab.main(
                    [
                        "--runner", "mock",
                        "--tasks", "single_fn_edit,multi_file_rename",
                        "--out", str(out_file),
                    ]
                )
            text = out_file.read_text()
        self.assertIn("single_fn_edit", text)
        self.assertNotIn("multi_file_rename", text)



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

    def test_parses_cursor_agent_json_shape(self) -> None:
        raw = json.dumps(
            {
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "duration_ms": 7656,
                "duration_api_ms": 7656,
                "result": "Done",
                "session_id": "abc-123",
                "usage": {
                    "inputTokens": 5749,
                    "outputTokens": 250,
                    "cacheReadTokens": 9728,
                    "cacheWriteTokens": 400,
                },
            }
        )
        metrics = run_ab.parse_usage(raw)
        self.assertEqual(metrics.input_tokens, 5749)
        self.assertEqual(metrics.cache_read_input_tokens, 9728)
        self.assertEqual(metrics.cache_creation_input_tokens, 400)
        self.assertEqual(metrics.total_input_tokens, 15877)
        self.assertEqual(metrics.output_tokens, 250)
        self.assertEqual(metrics.total_tokens, 16127)
        self.assertIsNone(metrics.total_cost_usd)
        self.assertEqual(metrics.duration_ms, 7656)

    def test_parses_list_with_camel_case_usage(self) -> None:
        raw = json.dumps(
            [
                {"type": "system", "subtype": "init"},
                {"inputTokens": 300, "outputTokens": 75},
            ]
        )
        metrics = run_ab.parse_usage(raw)
        self.assertEqual(metrics.total_tokens, 375)

    def test_handles_empty_or_invalid_output(self) -> None:
        self.assertEqual(run_ab.parse_usage(""), run_ab.UsageMetrics())
        self.assertEqual(run_ab.parse_usage("not json"), run_ab.UsageMetrics())


class AgentRunnerTests(unittest.TestCase):
    def test_resolve_agent_cmd_resolution_order(self) -> None:
        with mock.patch("shutil.which", side_effect=lambda name: f"/bin/{name}" if name == "agent" else None):
            self.assertEqual(run_ab._resolve_agent_cmd(), ["/bin/agent"])

        with mock.patch("shutil.which", side_effect=lambda name: f"/bin/{name}" if name == "cursor-agent" else None):
            self.assertEqual(run_ab._resolve_agent_cmd(), ["/bin/cursor-agent"])

        with mock.patch("shutil.which", side_effect=lambda name: f"/bin/{name}" if name == "cursor" else None):
            self.assertEqual(run_ab._resolve_agent_cmd(), ["/bin/cursor", "agent"])

        with mock.patch("shutil.which", return_value=None):
            with self.assertRaises(FileNotFoundError):
                run_ab._resolve_agent_cmd()

    def test_run_agent_arm_invokes_cli_and_parses_usage(self) -> None:
        fake_stdout = json.dumps(
            {
                "type": "result",
                "subtype": "success",
                "duration_ms": 1200,
                "usage": {
                    "inputTokens": 1000,
                    "outputTokens": 150,
                    "cacheReadTokens": 500,
                    "cacheWriteTokens": 50,
                },
            }
        )
        fake_proc = subprocess.CompletedProcess(
            args=["/bin/agent"], returncode=0, stdout=fake_stdout, stderr=""
        )
        workdir = Path("/tmp/demo-work")
        env = {"TX_ENFORCE": "1"}

        with (
            mock.patch.object(run_ab, "_resolve_agent_cmd", return_value=["/bin/agent"]),
            mock.patch("subprocess.run", return_value=fake_proc) as mock_run,
        ):
            metrics = run_ab._run_agent_arm("fix bug", workdir, env)

        mock_run.assert_called_once_with(
            [
                "/bin/agent",
                "-p",
                "--output-format",
                "json",
                "--force",
                "--trust",
                "--workspace",
                str(workdir),
                "fix bug",
            ],
            cwd=workdir,
            env=env,
            capture_output=True,
            text=True,
            check=False,
            timeout=run_ab.DEFAULT_TIMEOUT_S,
        )
        self.assertEqual(metrics.total_input_tokens, 1550)
        self.assertEqual(metrics.output_tokens, 150)
        self.assertEqual(metrics.total_tokens, 1700)
        self.assertEqual(metrics.duration_ms, 1200)

    def test_run_agent_arm_raises_on_nonzero_without_stdout(self) -> None:
        fake_proc = subprocess.CompletedProcess(
            args=["/bin/agent"], returncode=1, stdout="", stderr="auth failed"
        )
        with (
            mock.patch.object(run_ab, "_resolve_agent_cmd", return_value=["/bin/agent"]),
            mock.patch("subprocess.run", return_value=fake_proc),
        ):
            with self.assertRaisesRegex(RuntimeError, "agent runner failed.*auth failed"):
                run_ab._run_agent_arm("fix bug", Path("/tmp/demo-work"), {})

    def test_arg_parser_accepts_agent_and_cursor_runners(self) -> None:
        parser = run_ab.build_arg_parser()
        self.assertEqual(parser.parse_args(["--runner", "agent"]).runner, "agent")
        self.assertEqual(parser.parse_args(["--runner", "cursor"]).runner, "cursor")

    def test_run_arm_routes_agent_and_cursor(self) -> None:
        task = {
            "id": "single_fn_edit",
            "fixture": "single_fn_edit",
            "prompt": "fix bug",
            "verify_cmd": "python -c 'pass'",
        }
        expected = run_ab.UsageMetrics(input_tokens=100, output_tokens=20)
        for runner in ("agent", "cursor"):
            with mock.patch.object(run_ab, "_run_agent_arm", return_value=expected) as mock_agent:
                result = run_ab.run_arm(
                    task=task, arm="native", runner=runner, tx_bin="/usr/bin/true"
                )
            mock_agent.assert_called_once()
            self.assertTrue(result.passed)
            self.assertEqual(result.usage.total_tokens, 120)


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
            ),
        )
        table = run_ab.format_markdown_report([comp])
        self.assertIn("| Task |", table)
        self.assertIn("`demo_task`", table)
        self.assertIn("+80.0%", table)
        self.assertIn("PASS / PASS", table)
        self.assertIn("| **TOTAL** |", table)


class TxOutputParserTests(unittest.TestCase):
    def test_find_hits_take_path_and_version_from_file_header(self) -> None:
        stdout = (
            "pricing.py@v1\n"
            "12:def calculate_order_total(items):\n"
            "40:total = calculate_order_total(items)\n"
            "tests/test_pricing.py@v3\n"
            "7:assert calculate_order_total([]) == 0.0\n"
            "... (more matches truncated; pass --max to see more)\n"
        )
        self.assertEqual(
            run_ab._parse_find_hits(stdout),
            [
                ("pricing.py", 1, 12, "def calculate_order_total(items):"),
                ("pricing.py", 1, 40, "total = calculate_order_total(items)"),
                ("tests/test_pricing.py", 3, 7, "assert calculate_order_total([]) == 0.0"),
            ],
        )

    def test_find_hits_reject_zero_matches_and_old_format(self) -> None:
        self.assertEqual(run_ab._parse_find_hits("0 matches\n"), [])
        self.assertEqual(run_ab._parse_find_hits("a.py@v1:5  def run():\n"), [])
        self.assertEqual(run_ab._parse_find_hits("5:hit without header\n"), [])

    def test_peek_output_keeps_indentation_after_bare_gutter(self) -> None:
        stdout = "a.py@v2  9..10 (2/120 lines)\n9|def run():\n10|    return 1\n"
        self.assertEqual(
            run_ab._parse_peek_output(stdout),
            ("a.py", 2, 9, 10, 120, [(9, "def run():"), (10, "    return 1")]),
        )

    def test_peek_output_rejects_bad_header(self) -> None:
        with self.assertRaises(RuntimeError):
            run_ab._parse_peek_output("9|def run():\n")
        with self.assertRaises(RuntimeError):
            run_ab._parse_peek_output("")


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
        tx_bin = run_ab.resolve_tx_bin(TX_BIN)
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
            self.assertLess(
                comp.tx.usage.total_tokens,
                comp.native.usage.total_tokens,
                f"{comp.task_id} expected tx arm to use fewer total tokens than native",
            )
            self.assertFalse(
                comp.native.contaminated, f"{comp.task_id} native arm used tx"
            )

        totals = run_ab.compute_totals(report.tasks)
        self.assertGreater(totals["pct_saved"], 0.0)

    def test_cli_out_and_task_filter(self) -> None:
        with tempfile.TemporaryDirectory(prefix="tx-bench-out-") as tmp:
            out_file = Path(tmp) / "report.yml"
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                exit_code = run_ab.main(
                    [
                        "--runner", "mock", "--tasks", "single_fn_edit",
                        "--out", str(out_file),
                        *(["--tx-bin", TX_BIN] if TX_BIN else []),
                    ]
                )
            self.assertEqual(exit_code, 0)
            self.assertIn("| `single_fn_edit` |", buf.getvalue())
            self.assertTrue(out_file.is_file())
            payload = strict_yaml.read(out_file)
            self.assertEqual(payload["runner"], "mock")
            self.assertEqual(len(payload["tasks"]), 1)
            self.assertEqual(payload["tasks"][0]["task_id"], "single_fn_edit")
            self.assertTrue(payload["tasks"][0]["tx"]["passed"])


class MockTxWorkflowTests(unittest.TestCase):
    """Check which commands each mock tx workflow sends, and what it stages."""

    EXPECTED_COMMANDS = {
        "single_fn_edit": ["find", "peek", "exec", "commit"],
        "multi_file_rename": ["find", "exec", "commit"],
        "block_move": ["exec", "commit"],
    }
    REMOVED_COMMANDS = {"replace", "insert", "delete", "move", "sub"}

    def _run(self, task_id: str) -> tuple[list[list[str]], list[str | None], bool]:
        tx_bin = run_ab.resolve_tx_bin(TX_BIN)
        original = run_ab._run_tx_cli
        calls: list[list[str]] = []
        stdins: list[str | None] = []

        def recording(tx_bin, args, workdir, env, stdin_text=None):
            calls.append(list(args))
            stdins.append(stdin_text)
            return original(tx_bin, args, workdir, env, stdin_text)

        with tempfile.TemporaryDirectory(prefix="tx-bench-mock-") as tmp:
            workdir = Path(tmp).resolve()
            fixtures.materialize_fixture(task_id, workdir)
            env = run_ab._build_arm_env("tx", workdir, tx_bin)
            with mock.patch.object(run_ab, "_run_tx_cli", side_effect=recording):
                run_ab._run_mock_arm(task_id, "tx", workdir, tx_bin, env)
            task = run_ab.load_tasks(task_filter=[task_id])[0]
            passed, _, output = run_ab.run_verify(task["verify_cmd"], workdir)
        self.assertTrue(passed, output)
        return calls, stdins, passed

    def test_workflows_use_find_peek_exec_commit_only(self) -> None:
        for task_id, expected in self.EXPECTED_COMMANDS.items():
            with self.subTest(task=task_id):
                calls, _, _ = self._run(task_id)
                commands = [args[0] for args in calls]
                self.assertEqual(commands, expected)
                self.assertFalse(self.REMOVED_COMMANDS & set(commands))

    def test_exec_programs_have_the_planned_shape(self) -> None:
        calls, stdins, _ = self._run("single_fn_edit")
        program = stdins[calls.index(["exec"])] or ""
        self.assertTrue(program.startswith("replace\n  file\n    | pricing.py@v"))
        self.assertIn(
            "\n  first\n    | taxed =\n  last\n    | return discounted\n", program
        )
        self.assertEqual(program.count("replace\n"), 1)

        calls, stdins, _ = self._run("multi_file_rename")
        self.assertEqual(
            calls[0],
            ["find", r"\bnormalize_slug\b", "normalize.py", "catalog.py", "routes.py"],
        )
        program = stdins[calls.index(["exec"])] or ""
        self.assertIn(
            "  file\n    | normalize.py\n    | catalog.py\n    | routes.py\n"
            "  target\n    | all lines\n",
            program,
        )
        self.assertIn("  expect\n    | 7\nend\n", program)

        calls, stdins, _ = self._run("block_move")
        program = stdins[calls.index(["exec"])] or ""
        self.assertIn(
            "move\n  file\n    | pipeline.py\n  target\n    | block indent\n", program
        )
        self.assertIn("  where\n    | def parse_kv_pairs(\n", program)
        self.assertIn(
            "  to\n    | parsers.py\n  place\n    | after last line\n\nsub\n",
            program,
        )
        self.assertTrue(program.endswith("  expect\n    | 1\nend\n"))

    def test_bad_program_is_rejected_and_nothing_stages(self) -> None:
        tx_bin = run_ab.resolve_tx_bin(TX_BIN)
        with tempfile.TemporaryDirectory(prefix="tx-bench-mock-") as tmp:
            workdir = Path(tmp).resolve()
            fixtures.materialize_fixture("block_move", workdir)
            env = run_ab._build_arm_env("tx", workdir, tx_bin)
            before = (workdir / "pipeline.py").read_bytes()
            program = (
                "move\n  file\n    | pipeline.py\n  target\n    | block indent\n"
                "  where\n    | def nope(\n"
                "  to\n    | parsers.py\n  place\n    | after last line\n"
                "end\n"
            )
            proc, _, _ = run_ab._run_tx_cli(tx_bin, ["exec"], workdir, env, stdin_text=program)
            self.assertNotEqual(proc.returncode, 0)
            run_ab._run_tx_cli(tx_bin, ["commit"], workdir, env)
            self.assertEqual((workdir / "pipeline.py").read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
