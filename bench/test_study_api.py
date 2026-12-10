#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["tiktoken==0.12.0"]
# ///
"""Check transcript accounting, projections, and real CLI workflow equivalence."""

import contextlib
import copy
import inspect
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import run_ab
import study_api


class TranscriptTests(unittest.TestCase):
    def test_shell_request_quotes_paths_and_preserves_heredoc_content(self):
        request = study_api.shell_request(
            ["replace", "space name.py@v1", "1"], "$HOME\nTX_INPUT\n"
        )
        self.assertEqual(
            request,
            "tx replace 'space name.py@v1' 1 <<'TX_INPUT_'\n$HOME\nTX_INPUT\nTX_INPUT_",
        )

    def test_shell_request_does_not_add_a_payload_newline(self):
        self.assertEqual(
            study_api.shell_request(["batch"], "{}"), "printf %s '{}' | tx batch"
        )
        self.assertEqual(study_api.shell_request(["commit"], None), "tx commit")

    def test_counts_use_tokenizer_and_keep_directions_separate(self):
        exchanges = [{"request": "hello", "response": " world"}]
        for encoding in study_api.ENCODINGS:
            self.assertEqual(
                study_api.token_counts(exchanges, encoding),
                {"request": 1, "response": 1, "total": 2, "calls": 1},
            )
            self.assertEqual(
                study_api.token_counts([], encoding),
                {"request": 0, "response": 0, "total": 0, "calls": 0},
            )
            literal = [{"request": "<|endoftext|>", "response": ""}]
            self.assertGreater(study_api.token_counts(literal, encoding)["total"], 0)

    def test_summary_projection_preserves_snaps_and_does_not_mutate_source(self):
        exchanges = [{
            "args": ["replace", "a.py@v1", "1"], "stdin": "new\n",
            "request": study_api.shell_request(["replace", "a.py@v1", "1"], "new\n"),
            "response": "OK tx#1 a.py@v2 snapped 1->2\n2|new\n", "exit_code": 0,
        }]
        original = copy.deepcopy(exchanges)
        projected = study_api.projected_exchanges(exchanges, "summary_only")
        self.assertEqual(exchanges, original)
        self.assertEqual(projected[0]["response"], "OK tx#1 a.py@v2 snapped 1->2\n")
        self.assertIn("--summary <<'TX_INPUT'", projected[0]["request"])

    def test_summary_projection_never_hides_failure_context(self):
        exchanges = [{
            "args": ["replace"], "stdin": None, "request": "tx replace",
            "response": "CONFLICT\n1|current content\n", "exit_code": 2,
        }]
        self.assertEqual(
            study_api.projected_exchanges(exchanges, "summary_only"), exchanges
        )

    def test_find_projection_keeps_exact_peek_view(self):
        exchanges = [
            {"args": ["find", "def run", "a.py"], "request": "", "response": "hit"},
            {
                "args": ["peek", "a.py", "--block", "indent:4"],
                "request": "", "response": "a.py@v1 4..5\n4|def run():\n5|    pass\n",
            },
        ]
        result = study_api.projected_exchanges(exchanges, "find_block")
        self.assertEqual(len(result), 1)
        self.assertEqual(result[0]["response"], exchanges[1]["response"])
        self.assertEqual(
            result[0]["request"], "tx peek a.py --find 'def run' --block indent"
        )
        with self.assertRaises(ValueError):
            study_api.projected_exchanges(exchanges, "unknown")
        with self.assertRaises(AssertionError):
            study_api.projected_exchanges(list(reversed(exchanges)), "find_block")


class AggregationTests(unittest.TestCase):
    def trial(self, response, digest="same"):
        return {
            "task": "single_fn_edit", "variant": "current",
            "final_sha256": digest, "wall_ms": 1,
            "exchanges": [{"request": "hello", "response": response}],
        }

    def test_retains_varying_transcripts_and_reports_median_counts(self):
        samples = [self.trial(" world"), self.trial(" world again")]
        with (
            patch.object(study_api, "VARIANTS", {"single_fn_edit": ["current"]}),
            patch.object(study_api, "execute", side_effect=samples),
        ):
            report = study_api.study(__file__, repeats=2)
        row = report["rows"][0]
        self.assertFalse(row["transcripts_identical"])
        self.assertEqual(len(row["samples"]), 2)
        self.assertEqual(row["counts"]["o200k_base"]["total"], 2.5)

    def test_rejects_different_final_content(self):
        samples = [self.trial(""), self.trial("", digest="different")]
        with (
            patch.object(study_api, "VARIANTS", {"single_fn_edit": ["current"]}),
            patch.object(study_api, "execute", side_effect=samples),
        ):
            with self.assertRaisesRegex(AssertionError, "output differs"):
                study_api.study(__file__, repeats=2)


class OldBinaryGuardTests(unittest.TestCase):
    def fake_binary(self, directory, sub_exit_code):
        path = Path(directory) / "tx"
        path.write_text(f"#!/bin/sh\nexit {sub_exit_code}\n")
        path.chmod(0o755)
        return str(path)

    def test_stops_with_revision_when_removed_commands_are_missing(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = self.fake_binary(directory, 2)
            with self.assertRaises(SystemExit) as caught:
                study_api.require_old_binary(binary)
        message = str(caught.exception)
        self.assertIn(study_api.STUDY_REVISION, message)
        self.assertIn("57aa0c853aa8b3e049f791e9a11001bb70dc2110", message)
        self.assertIn("--tx-bin", message)
        self.assertIn("2026-12-10", message)

    def test_accepts_a_binary_that_still_has_the_removed_commands(self):
        with tempfile.TemporaryDirectory() as directory:
            study_api.require_old_binary(self.fake_binary(directory, 0))

    def test_tx_bin_is_required(self):
        with (
            patch.object(sys, "argv", ["study_api.py"]),
            patch.object(study_api, "study") as study,
            contextlib.redirect_stderr(io.StringIO()),
        ):
            with self.assertRaises(SystemExit) as caught:
                study_api.main()
        self.assertEqual(caught.exception.code, 2)
        study.assert_not_called()

    def test_main_checks_the_binary_before_the_study_runs(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = self.fake_binary(directory, 2)
            with (
                patch.object(sys, "argv", ["study_api.py", "--tx-bin", binary]),
                patch.object(study_api, "study") as study,
            ):
                with self.assertRaises(SystemExit):
                    study_api.main()
        study.assert_not_called()

    def test_baselines_are_frozen_copies_not_the_current_mock_workflows(self):
        self.assertEqual(set(study_api.BASELINES), set(study_api.VARIANTS))
        for task, workflow in study_api.BASELINES.items():
            source = inspect.getsource(workflow)
            self.assertNotIn("_mock_tx", source, task)
            self.assertIn('"replace"', source, task)


OLD_BINARY = os.environ.get("TX_STUDY_BIN")


@unittest.skipUnless(
    OLD_BINARY,
    "set TX_STUDY_BIN to a tx binary built from revision "
    f"{study_api.STUDY_REVISION} (it has the removed commands)",
)
class WorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binary = run_ab.resolve_tx_bin(OLD_BINARY)
        study_api.require_old_binary(cls.binary)

    def test_all_variants_match_complete_baseline_files_and_pass_tests(self):
        report = study_api.study(self.binary, repeats=1)
        self.assertEqual(len(report["rows"]), 10)
        self.assertEqual(len(report["projections"]), 6)
        for task in study_api.VARIANTS:
            rows = [row for row in report["rows"] if row["task"] == task]
            self.assertEqual(len({row["final_sha256"] for row in rows}), 1)
            self.assertTrue(all(row["verified"] for row in rows))
        self.assertTrue(all(not row["implemented"] for row in report["projections"]))

    def test_precommit_disk_change_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            study_api.materialize_fixture("single_fn_edit", root)
            trace = study_api.Trace(self.binary, root, "single_fn_edit", "current")
            (root / "pricing.py").write_text("unexpected edit\n")
            with self.assertRaisesRegex(AssertionError, "disk changed before commit"):
                trace.call(["commit"])

    def test_verification_failure_stops_study_and_cleans_up_daemon(self):
        shutdown = run_ab._shutdown_tx_daemon
        with (
            patch.object(run_ab, "run_verify", return_value=(False, 1, "broken")),
            patch.object(run_ab, "_shutdown_tx_daemon", wraps=shutdown) as cleanup,
        ):
            with self.assertRaisesRegex(AssertionError, "broken"):
                study_api.execute(self.binary, "single_fn_edit", "current")
            cleanup.assert_called_once()


if __name__ == "__main__":
    unittest.main()
