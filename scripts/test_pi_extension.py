#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Test the paths that the pi extension hands to `tx hook`."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

EXTENSION = Path(__file__).resolve().parent.parent / ".pi/extensions/enforce-tx.ts"

DRIVER = """
const { default: load } = await import(process.argv[1]);
load({ on(name, handler) {
  if (name === "tool_call") {
    handler({ toolName: "edit", input: { path: process.argv[2] } }, { cwd: "." });
  }
} });
"""


def node_strips_types() -> bool:
    node = shutil.which("node")
    if node is None:
        return False
    probe = subprocess.run(
        [node, "-p", "process.features.typescript || ''"],
        capture_output=True,
        text=True,
        check=True,
    )
    return probe.stdout.strip() != ""


@unittest.skipUnless(node_strips_types(), "needs a node that runs TypeScript")
class PiExtensionTest(unittest.TestCase):
    def sent_path(self, path: str) -> str:
        with tempfile.TemporaryDirectory() as scratch:
            sent = Path(scratch) / "sent.json"
            fake = Path(scratch) / "tx"
            fake.write_text(f'#!/bin/sh\ncat > "{sent}"\n')
            fake.chmod(0o755)
            environment = dict(os.environ, PATH=f"{scratch}:{os.environ['PATH']}")
            subprocess.run(
                [
                    "node",
                    "--input-type=module",
                    "-e",
                    DRIVER,
                    str(EXTENSION),
                    path,
                ],
                env=environment,
                check=True,
            )
            return json.loads(sent.read_text())["tool_input"]["file_path"]

    def test_a_path_is_checked_as_pi_resolves_it(self) -> None:
        self.assertEqual(self.sent_path("@app.py"), "app.py")
        self.assertEqual(self.sent_path("~/app.py"), f"{Path.home()}/app.py")
        self.assertEqual(self.sent_path("app.py"), "app.py")


if __name__ == "__main__":
    unittest.main()
