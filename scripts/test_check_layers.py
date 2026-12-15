#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Tests for the hexagonal layer check."""

from __future__ import annotations

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

REPO = Path(__file__).resolve().parent.parent
SCRIPT = REPO / "scripts" / "check_layers.py"


def check(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT)],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )


def fake_tx_lang(source: str, extra_manifest: str = "") -> tempfile.TemporaryDirectory[str]:
    """Make a one-crate workspace named tx-lang with the given lib.rs."""
    folder = tempfile.TemporaryDirectory()
    root = Path(folder.name)
    (root / "src").mkdir()
    (root / "src" / "lib.rs").write_text(source, encoding="utf-8")
    (root / "Cargo.toml").write_text(
        '[package]\nname = "tx-lang"\nversion = "0.0.0"\nedition = "2024"\n'
        + extra_manifest,
        encoding="utf-8",
    )
    return folder


class CheckLayersTest(unittest.TestCase):
    def test_grouped_std_import_is_caught(self) -> None:
        for source in ("use std::{fs, net};\n", "use std::{io, fs::File};\n"):
            with self.subTest(source=source), fake_tx_lang(source) as folder:
                result = check(Path(folder))
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("purity violation", result.stderr)

    def test_plain_std_fs_path_is_still_caught(self) -> None:
        with fake_tx_lang("fn read() { let _ = std::fs::read(\"x\"); }\n") as folder:
            self.assertEqual(check(Path(folder)).returncode, 1)

    def test_comment_and_string_mentions_are_not_caught(self) -> None:
        source = (
            "// no tokio here, and no std::fs\n"
            "/* std::net is banned */\n"
            'const NOTE: &str = "tokio and std::{fs}";\n'
            "use std::{io, path::Path};\n"
        )
        with fake_tx_lang(source) as folder:
            result = check(Path(folder))
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_raw_string_does_not_hide_later_code(self) -> None:
        source = (
            'const PATH: &str = r"C:\\";\n'
            "use std::fs;\n"
            'const OTHER: &str = "x";\n'
        )
        with fake_tx_lang(source) as folder:
            result = check(Path(folder))
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("std::fs", result.stderr)

    def test_raw_string_mention_is_not_caught(self) -> None:
        source = 'const NOTE: &str = r#"tokio says "hi" and std::{fs}"#;\n'
        with fake_tx_lang(source) as folder:
            result = check(Path(folder))
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_tx_lang_dependency_is_caught(self) -> None:
        manifest = '[dependencies]\nserde = "1"\n'
        with fake_tx_lang("", manifest) as folder:
            result = check(Path(folder))
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("serde", result.stderr)

    def test_tx_lang_dev_dependency_is_fine(self) -> None:
        manifest = '[dev-dependencies]\nproptest = "1"\n'
        with fake_tx_lang("", manifest) as folder:
            result = check(Path(folder))
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_real_tree_passes(self) -> None:
        result = check(REPO)
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
